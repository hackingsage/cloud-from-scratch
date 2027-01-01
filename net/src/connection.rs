//! One connection of TCP (RFC 9293). It has no I/O and no clock: segments and the time go in, and segments come out.

use crate::buffers::{Inbox, Outbox, SPACE};
use crate::congestion::Congestion;
use crate::seq::Seq;
use crate::timing::Timing;
use crate::wire::tcp::{Options, Segment};
use std::net::SocketAddrV4;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Ends {
    pub local: SocketAddrV4,
    pub remote: SocketAddrV4,
}

// ANCHOR: state
/// The names are from the RFC. LISTEN is missing: a listener isn't a connection.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum State {
    /// We've said hello.
    SynSent,
    /// They've said hello, and we've answered.
    SynReceived,
    Established,
    /// We've said goodbye.
    FinWait1,
    /// And they know it. They may still send.
    FinWait2,
    /// They've said goodbye, and we may still send.
    CloseWait,
    /// Both have said goodbye at the same time.
    Closing,
    /// They've said goodbye first, and now we have, too.
    LastAck,
    /// All is said. We only wait in case our last confirmation got lost.
    TimeWait,
    Closed,
}
// ANCHOR_END: state
use State::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Error {
    /// Nobody listens there.
    Refused,
    /// The other side has broken it off.
    Reset,
    /// Nothing came back for a long time.
    TimedOut,
    /// We've said goodbye ourselves.
    Closed,
}

const MSS: u16 = 1460;
/// Windows are announced in steps of 8 bytes. Without that, 64 KiB would be the largest one.
const SCALE: u8 = 3;
/// A confirmation waits this long for company.
const PATIENCE: Duration = Duration::from_millis(40);
/// How long old segments may still be on their way.
const LINGER: Duration = Duration::from_secs(60);
const MOST_HELLOS: u32 = 6;
const MOST_ATTEMPTS: u32 = 10;
/// Strange segments get one answer in this time, so that two confused sides don't answer each other forever.
const CHALLENGE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, PartialEq)]
enum Confirm {
    No,
    Later(Instant),
    Now,
}

pub struct Connection {
    ends: Ends,
    state: State,
    error: Option<Error>,

    // ---- What we send ----
    /// The number of our hello
    first: Seq,
    /// Everything before this is confirmed.
    confirmed: Seq,
    /// The next one to send. Goes back to `confirmed` when we have to begin again.
    next: Seq,
    /// Everything before this was sent at least once.
    sent: Seq,
    outbox: Outbox,
    /// After the outbox comes our goodbye.
    closing: bool,
    /// How much more they can take, and by which segment we know that
    window: usize,
    window_from: (Seq, Seq),
    largest_window: usize,
    their_scale: u8,
    mss: usize,
    nodelay: bool,

    // ---- When something is missing ----
    timing: Timing,
    /// This number was sent at that time, once.
    measuring: Option<(Seq, Instant)>,
    /// Then we send again, or ask whether there's space now.
    timer: Option<Instant>,
    attempts: u32,
    last_sent: Instant,
    congestion: Congestion,
    equal: u32,
    /// We're filling gaps, until this number is confirmed.
    recovering: Option<Seq>,
    recovered_until: Seq,
    /// The first unconfirmed segment has to go out at once.
    send_again: bool,
    /// One byte may go out although there's no space for it.
    ask_for_space: bool,

    // ---- What we receive ----
    /// The next byte that's missing
    expected: Seq,
    inbox: Inbox,
    /// We've promised space up to here.
    edge: Seq,
    our_scale: u8,
    /// Their last byte, and whether we've had everything before it
    their_end: Option<Seq>,
    ended: bool,
    confirm: Confirm,
    unconfirmed: u32,
    /// So many equal confirmations are due: one for each segment out of order, or they won't notice the gap.
    repeat: u32,
    challenged: Option<Instant>,

    // ---- The end ----
    reset: Option<(Seq, Option<Seq>)>,
    /// The program doesn't want it any more.
    deserted: bool,
    until: Option<Instant>,

    space: Vec<u8>,
}

impl Connection {
    fn new(ends: Ends, first: Seq, state: State, now: Instant) -> Connection {
        Connection {
            ends,
            state,
            error: None,
            first,
            confirmed: first,
            next: first,
            sent: first,
            outbox: Outbox::new(first + 1),
            closing: false,
            window: 0,
            window_from: (Seq(0), Seq(0)),
            largest_window: 0,
            their_scale: 0,
            mss: MSS as usize,
            nodelay: false,
            timing: Timing::new(),
            measuring: None,
            timer: None,
            attempts: 0,
            last_sent: now,
            congestion: Congestion::new(MSS as usize),
            equal: 0,
            recovering: None,
            recovered_until: first,
            send_again: false,
            ask_for_space: false,
            expected: Seq(0),
            inbox: Inbox::default(),
            edge: Seq(0),
            our_scale: SCALE,
            their_end: None,
            ended: false,
            confirm: Confirm::No,
            unconfirmed: 0,
            repeat: 0,
            challenged: None,
            reset: None,
            deserted: false,
            until: None,
            space: Vec::new(),
        }
    }

    /// We say hello.
    pub fn connect(ends: Ends, first: Seq, now: Instant) -> Connection {
        Connection::new(ends, first, SynSent, now)
    }

    /// Somebody has said hello to us.
    pub fn accept(ends: Ends, first: Seq, hello: &Segment, now: Instant) -> Connection {
        let mut c = Connection::new(ends, first, SynReceived, now);
        c.learn(hello);
        c
    }

    /// A new connection between the same ends may take our place: everything is over here, and the hello is a new one.
    pub fn may_be_replaced(&self, hello: &Segment) -> bool {
        self.state == TimeWait
            && hello.syn
            && !hello.rst
            && hello.ack.is_none()
            && self.expected.before(hello.seq)
    }

    /// A new connection takes our place. What nobody has read yet can still be read. Returns the first number that we've
    /// never used.
    pub(crate) fn give_way(&mut self) -> Seq {
        self.end(None);
        self.sent
    }

    /// What's only said in a hello.
    fn learn(&mut self, hello: &Segment) {
        self.expected = hello.seq + 1;
        self.edge = self.expected + self.hello_window() as usize;
        self.mss = (hello.options.mss.unwrap_or(536) as usize).clamp(64, MSS as usize);
        self.congestion = Congestion::new(self.mss);
        // Only if both sides know it
        match hello.options.scale {
            Some(scale) => self.their_scale = scale,
            None => self.our_scale = 0,
        }
        self.window = hello.window as usize; // never shifted in a hello
        self.largest_window = self.window;
        self.window_from = (hello.seq, self.confirmed);
    }

    // ==== For the program ====

    pub fn ends(&self) -> Ends {
        self.ends
    }

    pub fn state(&self) -> State {
        self.state
    }

    /// Is it worth to call `next_segment`? If it's `false`, only the clock or a new segment can change that.
    pub(crate) fn wants_to_send(&self) -> bool {
        self.reset.is_some()
            || self.confirm == Confirm::Now
            || self.next.before(self.outbox.end() + self.closing as usize)
            || self.state == FinWait2 && self.deserted && self.until.is_none()
    }

    /// A reset still has to go out.
    pub(crate) fn has_last_word(&self) -> bool {
        self.reset.is_some()
    }

    pub fn error(&self) -> Option<Error> {
        self.error
    }

    /// Takes as much as there's space for. 0 if there's none.
    pub fn write(&mut self, data: &[u8]) -> Result<usize, Error> {
        match self.error {
            Some(error) => Err(error),
            None if self.closing || self.state == Closed => Err(Error::Closed),
            None => Ok(self.outbox.push(data)),
        }
    }

    pub fn can_write(&self) -> bool {
        self.outbox.has_space() || self.error.is_some() || self.closing
    }

    /// `None`: nothing yet. `Some(0)`: that was everything.
    pub fn read(&mut self, space: &mut [u8]) -> Result<Option<usize>, Error> {
        if !self.inbox.is_empty() {
            let count = self.inbox.read(space);
            self.tell_about_space();
            return Ok(Some(count));
        }
        match self.error {
            _ if self.ended => Ok(Some(0)),
            Some(error) => Err(error),
            None if self.state == Closed => Ok(Some(0)),
            None => Ok(None),
        }
    }

    /// Says goodbye, after everything that was written. Reading still works.
    pub fn close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.state = match self.state {
            Established => FinWait1,
            CloseWait => LastAck,
            other => other, // after the hello, see `arrived`
        };
    }

    /// Breaks it off. What's on its way is lost.
    pub fn abort(&mut self) {
        if ![SynSent, TimeWait, Closed].contains(&self.state) {
            self.reset = Some((self.sent, Some(self.expected)));
        }
        self.end(self.error);
        self.inbox.clear();
    }

    /// The program has dropped it. Whatever was written still arrives. But if there's something that nobody will read, the
    /// other side should know.
    pub fn desert(&mut self) {
        if !self.inbox.is_empty() || self.state == SynSent {
            return self.abort();
        }
        self.deserted = true;
        self.close();
    }

    pub fn set_nodelay(&mut self, on: bool) {
        self.nodelay = on;
    }

    /// How many bytes are under way.
    pub fn unconfirmed(&self) -> usize {
        self.sent.since(self.confirmed).max(0) as usize
    }

    /// Counts everything since the hello, but each byte once.
    pub fn sent_so_far(&self) -> usize {
        self.sent.0.wrapping_sub(self.first.0).saturating_sub(1) as usize
    }

    pub fn congestion_window(&self) -> usize {
        self.congestion.window()
    }

    pub fn waiting_time(&self) -> Duration {
        self.timing.wait()
    }

    fn end(&mut self, error: Option<Error>) {
        self.state = Closed;
        self.error = error;
        self.outbox.clear();
        (self.timer, self.until, self.confirm) = (None, None, Confirm::No);
        // What has arrived stays, until the program has read it.
        if self.deserted {
            self.inbox.clear();
        }
    }

    // ==== Something has arrived ====

    pub fn arrived(&mut self, now: Instant, segment: &Segment) {
        match self.state {
            Closed => {}
            SynSent => self.hello_back(now, segment),
            _ => self.next_arrived(now, segment),
        }
    }

    fn hello_back(&mut self, now: Instant, segment: &Segment) {
        let good = |ack: Seq| self.confirmed.before(ack) && !self.sent.before(ack);
        if segment.ack.is_some_and(|ack| !good(ack)) {
            if !segment.rst {
                self.reset = segment.ack.map(|ack| (ack, None)); // somebody else's connection, from before
            }
            return;
        }
        if segment.rst {
            // Without the number of our hello, it could be from anybody.
            if segment.ack.is_some() {
                self.end(Some(Error::Refused));
            }
            return;
        }
        if !segment.syn {
            return;
        }
        self.learn(segment);
        match segment.ack {
            Some(ack) => {
                self.something_confirmed(now, ack);
                self.window_from = (segment.seq, ack);
                self.state = if self.closing { FinWait1 } else { Established };
                self.confirm = Confirm::Now;
            }
            None => {
                // They've said hello at the same moment. So we say it again, together with a confirmation.
                self.state = SynReceived;
                self.next = self.first;
                self.timer = None;
            }
        }
    }

    // ANCHOR: next_arrived
    fn next_arrived(&mut self, now: Instant, segment: &Segment) {
        let mut segment = segment.clone();
        if segment.syn && segment.seq + 1 == self.expected && self.state == SynReceived {
            if segment.ack.is_none() {
                self.next = self.first; // they haven't heard our answer
                self.timer = None;
                return;
            }
            (segment.seq, segment.syn) = (self.expected, false);
        }
        // Is any of it something that we're waiting for?
        let window = self.edge.since(self.expected).max(0) as u32;
        let length = segment.length();
        let fits = match length {
            // Right at the edge is fine: that's their next number if they've used all the space.
            0 => segment.seq.in_window(self.expected, window + 1),
            _ => segment.seq.before(self.edge) && self.expected.before(segment.seq + length as usize),
        };
        if !fits {
            if segment.rst {
                return;
            }
            if self.state == TimeWait && segment.fin {
                self.until = Some(now + LINGER); // our last confirmation got lost
            }
            if length > 0 && !segment.syn {
                self.confirm = Confirm::Now; // we have it already, or no space for it. They should know
            } else {
                self.challenge(now);
            }
            if segment.seq != self.expected {
                return;
            }
            // There's no space for the data, but what it says about ours is still good.
            (segment.data, segment.fin) = (&[], false);
        }
        if segment.rst {
            // Only with exactly the right number. Whoever guesses hits the window much more easily (RFC 5961).
            if segment.seq != self.expected {
                return self.challenge(now);
            }
            let refused = self.state == SynReceived;
            return self.end(Some(if refused { Error::Refused } else { Error::Reset }));
        }
        if segment.syn {
            return self.challenge(now);
        }
        let Some(ack) = segment.ack else { return };
        if self.state == SynReceived {
            if !self.first.before(ack) || self.sent.before(ack) {
                self.reset = Some((ack, None));
                return;
            }
            self.state = if self.closing { FinWait1 } else { Established };
        }
        if self.sent.before(ack) {
            return self.challenge(now); // for something that we've never sent
        }
        self.confirmation(now, ack, &segment);
        self.receive(now, &segment);
    }
    // ANCHOR_END: next_arrived

    fn challenge(&mut self, now: Instant) {
        if self.challenged.is_none_or(|last| now.saturating_duration_since(last) >= CHALLENGE) {
            self.challenged = Some(now);
            self.confirm = Confirm::Now;
        }
    }

    // ANCHOR: confirmation
    /// What the segment says about our own bytes.
    fn confirmation(&mut self, now: Instant, ack: Seq, segment: &Segment) {
        let window = (segment.window as usize) << self.their_scale;
        let new = self.confirmed.before(ack);
        if new {
            self.something_confirmed(now, ack);
        } else if ack == self.confirmed
            && self.unconfirmed() > 0
            && segment.length() == 0
            && window == self.window
        {
            // The same once more: something has arrived over there, but not what comes next.
            self.equal += 1;
            if self.recovering.is_some() {
                self.congestion.another_arrived();
            } else if self.equal == 3 && !self.confirmed.before(self.recovered_until) {
                self.congestion.lost_one(self.unconfirmed());
                self.recovering = Some(self.sent);
                self.recovered_until = self.sent;
                self.send_again = true;
                self.timer = Some(now + self.timing.wait());
            }
        }
        // Not from an old segment that was overtaken by a newer one. But a new confirmation is always news, even if the
        // segment only fills a gap. With the old window behind the new place, we'd send more than they allow.
        let (seq, with) = self.window_from;
        if new || seq.before(segment.seq) || seq == segment.seq && !ack.before(with) {
            self.window_from = (segment.seq, ack);
            if self.window == 0 && window > 0 && self.next != self.first {
                // At last. If something is still under way, they've thrown it away, so begin with that.
                self.next = self.confirmed;
                self.timer = None;
                self.timing.good_news();
            }
            self.window = window;
            self.largest_window = self.largest_window.max(window);
        }
        if self.window == 0 && !self.deserted {
            self.attempts = 0; // they're alive, only full. That may take as long as it takes
        }
    }
    // ANCHOR_END: confirmation

    fn something_confirmed(&mut self, now: Instant, ack: Seq) {
        let bytes = ack.since(self.confirmed).max(0) as usize;
        let hello = self.confirmed == self.first;
        self.confirmed = ack;
        self.next = self.next.later(ack);
        self.outbox.confirmed(ack);
        (self.attempts, self.equal) = (0, 0);
        self.recovered_until = self.recovered_until.later(ack); // or it's "in the future" after 2 GiB
        if let Some((seq, since)) = self.measuring
            && !ack.before(seq)
        {
            self.timing.measured(now.saturating_duration_since(since));
            self.measuring = None;
        }
        match self.recovering {
            Some(until) if ack.before(until) => {
                self.congestion.partly_recovered(bytes);
                self.send_again = true; // there's another gap
            }
            Some(_) => {
                self.congestion.recovered();
                self.recovering = None;
            }
            None if hello => {}
            None => self.congestion.confirmed(bytes),
        }
        self.timer = (self.unconfirmed() > 0).then(|| now + self.timing.wait());
        // Our goodbye has the number right behind the last byte.
        if self.closing && ack == self.outbox.end() + 1 {
            match self.state {
                FinWait1 => {
                    self.state = FinWait2;
                    self.until = self.deserted.then(|| now + LINGER);
                }
                Closing => self.wait_for_late_ones(now),
                LastAck => self.end(None),
                _ => {}
            }
        }
    }

    // ANCHOR: receive
    /// What the segment brings.
    fn receive(&mut self, now: Instant, segment: &Segment) {
        if segment.data.is_empty() && !segment.fin {
            return;
        }
        if ![Established, FinWait1, FinWait2].contains(&self.state) {
            self.confirm = Confirm::Now; // we've had their goodbye already
            return;
        }
        if self.deserted && !segment.data.is_empty() {
            return self.abort(); // nobody will ever read it
        }
        // Cut off what we have already, and what we have no space for.
        let offset = segment.seq.since(self.expected);
        let known = (offset.min(0).unsigned_abs() as usize).min(segment.data.len());
        let offset = offset.max(0) as usize;
        let mut data = &segment.data[known..];
        let room = (self.edge.since(self.expected).max(0) as usize).saturating_sub(offset);
        if data.len() > room {
            data = &data[..room];
        } else if segment.fin {
            self.their_end = Some(segment.seq + segment.data.len());
        }
        let had_gaps = self.inbox.has_gaps();
        let more = self.inbox.arrived(offset, data);
        self.repeat = if more == 0 { self.repeat + 1 } else { 0 };
        self.expected = self.expected + more;
        if self.their_end == Some(self.expected) {
            self.expected = self.expected + 1;
            self.ended = true;
            self.confirm = Confirm::Now;
            match self.state {
                Established => self.state = CloseWait,
                FinWait1 => self.state = Closing,
                _ => self.wait_for_late_ones(now),
            }
        }
        self.edge = self.edge.later(self.expected);
        self.unconfirmed += 1;
        // Out of order: they should know at once that something is missing. Otherwise, it can wait for a second segment.
        if had_gaps || more == 0 || self.unconfirmed >= 2 {
            self.confirm = Confirm::Now;
        } else if self.confirm == Confirm::No {
            self.confirm = Confirm::Later(now + PATIENCE);
        }
    }
    // ANCHOR_END: receive

    fn wait_for_late_ones(&mut self, now: Instant) {
        self.state = TimeWait;
        self.timer = None;
        self.until = Some(now + LINGER);
    }

    // ==== What do we want to send? ====

    /// The next segment. Call it until there's none.
    pub fn next_segment(&mut self, now: Instant) -> Option<Segment<'_>> {
        self.look_at_the_clock(now);
        let (from, to) = (self.ends.local.port(), self.ends.remote.port());
        if let Some((seq, ack)) = self.reset.take() {
            return Some(Segment { rst: true, ack, ..Segment::empty(from, to, seq) });
        }
        if self.state == Closed {
            return None;
        }
        if self.next == self.first && [SynSent, SynReceived].contains(&self.state) {
            return Some(self.hello(now));
        }
        if std::mem::take(&mut self.ask_for_space) {
            // With an old number and without data, so that they have to answer. A new byte would be a mistake: they have no
            // space for it, and from then on, all our numbers would be too high for them.
            self.timer = Some(now + self.timing.wait());
            let (ack, window) = (Some(self.expected), self.announce());
            return Some(Segment {
                ack,
                window,
                ..Segment::empty(from, to, self.confirmed + u32::MAX as usize)
            });
        }
        let mut segment = Segment::empty(from, to, self.sent);
        match self.choose(now) {
            Some((seq, count, fin)) => {
                self.outbox.copy(seq, count, &mut self.space);
                let end = seq + count + fin as usize;
                let again = seq.before(self.sent);
                if again {
                    self.measuring = None; // nobody will know which of the two was confirmed
                } else if self.measuring.is_none() {
                    self.measuring = Some((end, now));
                }
                self.sent = self.sent.later(end);
                self.last_sent = now;
                self.timer.get_or_insert(now + self.timing.wait());
                segment.seq = seq;
                segment.fin = fin;
                segment.push = count > 0 && seq + count == self.outbox.end();
            }
            None if self.confirm == Confirm::Now => {
                self.space.clear();
                self.repeat = self.repeat.saturating_sub(1);
            }
            None => {
                // Is there something to send, and only no space for it? Then we ask, now and then.
                let waiting = self.next.before(self.outbox.end() + self.closing as usize);
                if waiting && self.unconfirmed() == 0 && self.window == 0 && self.may_send() {
                    self.timer.get_or_insert(now + self.timing.wait());
                }
                return None;
            }
        }
        segment.ack = Some(self.expected);
        segment.window = self.announce();
        segment.data = &self.space;
        self.confirm = if self.repeat > 0 { Confirm::Now } else { Confirm::No };
        self.unconfirmed = 0;
        Some(segment)
    }

    fn may_send(&self) -> bool {
        [Established, CloseWait, FinWait1, Closing, LastAck].contains(&self.state)
    }

    fn hello(&mut self, now: Instant) -> Segment<'_> {
        let ack = (self.state == SynReceived).then_some(self.expected);
        self.next = self.first + 1;
        self.measuring = (self.sent == self.first).then_some((self.next, now));
        self.sent = self.sent.later(self.next);
        self.timer = Some(now + self.timing.wait());
        self.confirm = Confirm::No;
        let scale = (self.our_scale > 0).then_some(self.our_scale);
        Segment {
            syn: true,
            ack,
            window: self.hello_window(),
            options: Options { mss: Some(MSS), scale },
            ..Segment::empty(self.ends.local.port(), self.ends.remote.port(), self.first)
        }
    }

    fn hello_window(&self) -> u16 {
        SPACE.min(u16::MAX as usize) as u16
    }

    // ANCHOR: choose
    /// Which bytes go out now, if any: from where, how many, and whether our goodbye comes with them.
    fn choose(&mut self, now: Instant) -> Option<(Seq, usize, bool)> {
        if !self.may_send() {
            return None;
        }
        let end = self.outbox.end();
        // By now, everything may have been confirmed after all.
        if std::mem::take(&mut self.send_again) && self.unconfirmed() > 0 {
            // Only what was sent before. They may have no space for more.
            let last = if end.before(self.sent) { end } else { self.sent };
            let count = (last.since(self.confirmed).max(0) as usize).min(self.mss);
            let fin = end.before(self.sent) && self.confirmed + count == end;
            return Some((self.confirmed, count, fin));
        }
        if !self.next.before(end + self.closing as usize) {
            return None; // there's nothing
        }
        let quiet = now.saturating_duration_since(self.last_sent);
        if self.unconfirmed() == 0 && quiet > self.timing.wait().max(Duration::from_secs(1)) {
            self.congestion.rested();
        }
        let waiting = end.since(self.next).max(0) as usize;
        let allowed = self.window.min(self.congestion.window());
        let space = (self.confirmed + allowed).since(self.next).max(0) as usize;
        let count = waiting.min(self.mss).min(space);
        let last = count == waiting;
        let fin = self.closing && last && count < space;
        let again = self.next.before(self.sent);
        let alone = self.next == self.confirmed;
        // Small segments only for a good reason. If others are under way, more may come together soon (Nagle).
        let worth_it = count == self.mss
            || fin
            || count > 0 && (again || alone || last && self.nodelay || count >= self.largest_window / 2);
        worth_it.then(|| {
            let seq = self.next;
            self.next = seq + count + fin as usize;
            (seq, count, fin)
        })
    }
    // ANCHOR_END: choose

    // ANCHOR: announce
    /// The space that we promise. A promise is never taken back, and a tiny step forward isn't worth mentioning.
    fn announce(&mut self) -> u16 {
        let possible = self.expected + self.inbox.space();
        let step = possible.since(self.edge);
        if step >= (self.mss.min(SPACE / 2)) as i32 {
            self.edge = possible;
        }
        let window = self.edge.since(self.expected).max(0) as usize;
        (window >> self.our_scale).min(u16::MAX as usize) as u16
    }

    /// The program has read something. Do they have to know? Only if they may be waiting for it.
    fn tell_about_space(&mut self) {
        if ![Established, FinWait1, FinWait2].contains(&self.state) {
            return;
        }
        let left = self.edge.since(self.expected).max(0) as usize;
        let more = (self.expected + self.inbox.space()).since(self.edge).max(0) as usize;
        if left < self.mss && more >= self.mss || more >= SPACE / 2 {
            self.confirm = Confirm::Now;
        }
    }
    // ANCHOR_END: announce

    // ==== The clock ====

    /// Ask again at this time, even if nothing has arrived.
    pub fn next_time(&self) -> Option<Instant> {
        let confirm = if let Confirm::Later(at) = self.confirm { Some(at) } else { None };
        [self.timer, self.until, confirm].into_iter().flatten().min()
    }

    // ANCHOR: clock
    fn look_at_the_clock(&mut self, now: Instant) {
        if matches!(self.confirm, Confirm::Later(at) if at <= now) {
            self.confirm = Confirm::Now;
        }
        if self.state == FinWait2 && self.deserted {
            self.until.get_or_insert(now + LINGER); // they may never say goodbye, and nobody listens any more
        }
        if self.until.is_some_and(|at| at <= now) {
            return self.end(None);
        }
        if self.timer.is_none_or(|at| at > now) {
            return;
        }
        self.timer = None;
        self.attempts += 1;
        let hello = [SynSent, SynReceived].contains(&self.state);
        if self.attempts > if hello { MOST_HELLOS } else { MOST_ATTEMPTS } {
            return self.end(Some(Error::TimedOut));
        }
        self.ask_for_space = self.window == 0 && !hello;
        if self.unconfirmed() > 0 && self.attempts == 1 && !self.ask_for_space && !hello {
            self.congestion.expired(self.unconfirmed());
        }
        // Begin again with the first byte that isn't confirmed. Everything behind it may be lost, too.
        self.next = self.confirmed;
        (self.recovering, self.recovered_until, self.equal) = (None, self.sent, 0);
        (self.send_again, self.measuring) = (false, None);
        self.timing.expired();
    }
    // ANCHOR_END: clock
}
