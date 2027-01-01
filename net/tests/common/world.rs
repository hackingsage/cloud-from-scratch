#![allow(dead_code)]

//! Two sides and a bad network between them, with a clock of its own. An hour of waiting takes no time, and a seed always
//! gives the same run again.

use crate::common::Dice;
use net::connection::Connection;
use net::wire::tcp::Segment;
use std::collections::BTreeMap;
use std::ops::Range;
use std::time::{Duration, Instant};

/// Whatever can sit at one end.
pub trait Side {
    fn take(&mut self, now: Instant) -> Option<Vec<u8>>;
    fn give(&mut self, now: Instant, bytes: &[u8]);
    fn next_time(&self) -> Option<Instant>;
}

impl Side for Connection {
    fn take(&mut self, now: Instant) -> Option<Vec<u8>> {
        let ends = self.ends();
        let mut bytes = Vec::new();
        self.next_segment(now)?.write(*ends.local.ip(), *ends.remote.ip(), &mut bytes);
        Some(bytes)
    }

    fn give(&mut self, now: Instant, bytes: &[u8]) {
        let ends = self.ends();
        if let Some(segment) = Segment::parse(*ends.remote.ip(), *ends.local.ip(), bytes) {
            self.arrived(now, &segment);
        }
    }

    fn next_time(&self) -> Option<Instant> {
        Connection::next_time(self)
    }
}

impl Side for net::host::Host {
    fn take(&mut self, now: Instant) -> Option<Vec<u8>> {
        self.frame_out(now)
    }

    fn give(&mut self, now: Instant, bytes: &[u8]) {
        self.frame_in(now, bytes);
    }

    fn next_time(&self) -> Option<Instant> {
        net::host::Host::next_time(self)
    }
}

pub struct World<S> {
    pub start: Instant,
    pub now: Instant,
    pub sides: [S; 2],
    pub dice: Dice,
    pub lose: f64,
    pub double: f64,
    pub damage: f64,
    pub delay: Range<Duration>,
    /// Bytes per second in each direction, and how long the queue in front of the line may get
    pub line: Option<(f64, Duration)>,
    pub cut: bool,
    /// Everything that arrives at the same time is handed over at once, and the answers come afterwards.
    pub batch: bool,
    /// The machines are busy, and look up to so much later than they should.
    pub late: Duration,
    /// The programs look again after this time, even if nothing happens.
    pub every: Option<Duration>,
    /// Loses exactly these: which side sends, and what
    #[allow(clippy::type_complexity)]
    pub drop_if: Option<Box<dyn FnMut(usize, &[u8]) -> bool>>,
    line_free: [Instant; 2],
    flying: BTreeMap<(Instant, u64), (usize, Vec<u8>)>,
    count: u64,
    /// When, by whom, and what
    pub sent: Vec<(Duration, usize, Vec<u8>)>,
}

impl<S: Side> World<S> {
    pub fn new(seed: u64, a: S, b: S, now: Instant) -> World<S> {
        World {
            start: now,
            now,
            sides: [a, b],
            dice: Dice::new(seed),
            lose: 0.0,
            double: 0.0,
            damage: 0.0,
            delay: Duration::from_millis(5)..Duration::from_millis(5),
            line: None,
            cut: false,
            batch: false,
            late: Duration::ZERO,
            every: None,
            drop_if: None,
            line_free: [now; 2],
            flying: BTreeMap::new(),
            count: 0,
            sent: Vec::new(),
        }
    }

    pub fn time(&self) -> Duration {
        self.now - self.start
    }

    fn send_all(&mut self) {
        for from in [0, 1] {
            while let Some(bytes) = self.sides[from].take(self.now) {
                self.sent.push((self.time(), from, bytes.clone()));
                assert!(self.sent.len() < 3_000_000, "it never stops sending");
                if self.cut
                    || self.drop_if.as_mut().is_some_and(|f| f(from, &bytes))
                    || self.dice.chance(self.lose)
                {
                    continue;
                }
                let copies = 1 + self.dice.chance(self.double) as usize;
                for _ in 0..copies {
                    self.fly(1 - from, bytes.clone());
                }
            }
            // A host believes that, and only asks again if something happens.
            assert!(self.sides[from].take(self.now).is_none(), "it said that it had nothing to send");
        }
    }

    fn fly(&mut self, to: usize, mut bytes: Vec<u8>) {
        if self.dice.chance(self.damage) {
            // One bit. With two, TCP's checksum can be wrong and still look right.
            let bit = self.dice.below(bytes.len() * 8);
            bytes[bit / 8] ^= 1 << (bit % 8);
        }
        let mut leaves = self.now;
        if let Some((speed, longest)) = self.line {
            let free = self.line_free[to].max(self.now);
            if free - self.now > longest {
                return; // the queue is full
            }
            leaves = free + Duration::from_secs_f64((bytes.len() + 34) as f64 / speed);
            self.line_free[to] = leaves;
        }
        let spread = (self.delay.end - self.delay.start).as_micros() as usize;
        let arrives = leaves + self.delay.start + Duration::from_micros(self.dice.below(spread) as u64);
        self.count += 1;
        self.flying.insert((arrives, self.count), (to, bytes));
    }

    // ANCHOR: run
    /// Goes on until `step` says that it's done. It's called whenever something may have changed.
    #[track_caller]
    pub fn run(&mut self, limit: Duration, mut step: impl FnMut(&mut World<S>) -> bool) {
        let end = self.now + limit;
        loop {
            let done = step(self);
            self.send_all();
            if done {
                return;
            }
            let again = self.every.map(|time| self.now + time);
            let Some(next) = [self.next_event(), again].into_iter().flatten().min() else {
                // Sending may have changed something as well, for example that a waiting time is over.
                let before = self.sent.len();
                if step(self) {
                    return;
                }
                self.send_all();
                if self.sent.len() == before && self.next_event().is_none() {
                    panic!("after {:?}: nothing will ever happen again", self.time());
                }
                continue;
            };
            assert!(next <= end, "not done after {limit:?}, at {:?}", self.time());
            self.go_to(next);
        }
    }
    // ANCHOR_END: run

    fn next_event(&self) -> Option<Instant> {
        let arrival = self.flying.keys().next().map(|(at, _)| *at);
        [arrival, self.sides[0].next_time(), self.sides[1].next_time()].into_iter().flatten().min()
    }

    fn go_to(&mut self, time: Instant) {
        let late = Duration::from_micros(self.dice.below(self.late.as_micros() as usize) as u64);
        self.now = self.now.max(time + late);
        while let Some(entry) = self.flying.first_entry()
            && entry.key().0 <= self.now
        {
            let (to, bytes) = entry.remove();
            self.sides[to].give(self.now, &bytes);
            if !self.batch {
                self.send_all();
            }
        }
    }

    /// Lets the time pass, whatever happens.
    pub fn wait(&mut self, time: Duration) {
        let end = self.now + time;
        loop {
            self.send_all();
            match self.next_event() {
                Some(next) if next <= end => self.go_to(next),
                _ => {
                    self.now = self.now.max(end);
                    return;
                }
            }
        }
    }
}

pub fn ends(us: u8) -> net::connection::Ends {
    let side = |n: u8| std::net::SocketAddrV4::new([10, 7, 0, n].into(), 1000 + n as u16);
    net::connection::Ends { local: side(us), remote: side(3 - us) }
}

/// What's in a segment that somebody has sent.
pub fn look(from: usize, bytes: &[u8]) -> Segment<'_> {
    let ends = ends(from as u8 + 1);
    Segment::parse(*ends.local.ip(), *ends.remote.ip(), bytes).unwrap()
}
