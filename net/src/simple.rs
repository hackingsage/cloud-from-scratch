//! The first attempt: one connection after the other, and one segment at a time. That's a correct TCP. The book shows why
//! nobody does it like this.

use crate::card::Card;
use crate::host::{Config, Host};
use crate::seq::Seq;
use crate::wire::tcp::{Options, Segment};
use crate::wire::{Mac, ethernet, ipv4};
use std::io;
use std::net::Ipv4Addr;
use std::os::fd::{AsFd, AsRawFd};
use std::time::{Duration, Instant};

const MSS: usize = 1460;
const WINDOW: u16 = 0xffff;
/// Fixed, and that's one of its problems.
const PATIENCE: Duration = Duration::from_millis(200);
const ATTEMPTS: u32 = 50;

/// The one connection.
struct Peer {
    mac: Mac,
    ip: Ipv4Addr,
    port: u16,
    /// The next byte that we expect
    expected: Seq,
    question: Vec<u8>,
    /// The number of the first byte in `rest`
    next: Seq,
    rest: Option<Vec<u8>>,
    under_way: Option<UnderWay>,
    window: usize,
    they_are_done: bool,
    we_are_done: bool,
}

/// The one segment that isn't confirmed yet.
struct UnderWay {
    frame: Vec<u8>,
    end: Seq,
    sent: Instant,
    attempts: u32,
}

/// Collects what somebody sends to this port, until `answer` has an answer. Then it sends that, and says goodbye.
pub fn serve(
    card: &Card,
    address: Ipv4Addr,
    port: u16,
    mut answer: impl FnMut(&[u8]) -> Option<Vec<u8>>,
) -> io::Result<()> {
    let mut host = Host::new(Config { mac: Mac::OURS, address, prefix: 24, key: [0, 0] }); // for ARP and ping
    let mut peer: Option<Peer> = None;
    let mut space = [0; 2000];
    loop {
        // ANCHOR: again
        if let Some(p) = &mut peer
            && let Some(u) = &mut p.under_way
            && u.sent.elapsed() >= PATIENCE
        {
            // Nothing has come back. The segment is lost, or the answer to it. We can't know which, so: again.
            card.send(&u.frame)?;
            (u.sent, u.attempts) = (Instant::now(), u.attempts + 1);
            if u.attempts > ATTEMPTS {
                peer = None;
            }
        }
        // ANCHOR_END: again
        let mut wait = libc::pollfd { fd: card.as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one `pollfd`, which lives until the call returns.
        unsafe { libc::poll(&mut wait, 1, 10) };
        let n = match card.receive(&mut space) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
            Err(e) => return Err(e),
        };
        let Some(frame) = ethernet::Frame::parse(&space[..n]) else { continue };
        let packet = ipv4::Packet::parse(frame.payload).filter(|_| frame.kind == ethernet::IPV4);
        let Some(packet) = packet.filter(|p| p.protocol == ipv4::TCP && p.to == address) else {
            host.frame_in(Instant::now(), &space[..n]);
            while let Some(frame) = host.frame_out(Instant::now()) {
                card.send(&frame)?;
            }
            continue;
        };
        let Some(segment) = Segment::parse(packet.from, packet.to, packet.payload) else { continue };
        if segment.to != port {
            continue;
        }
        if segment.syn && peer.is_none() {
            peer = Some(Peer {
                mac: frame.from,
                ip: packet.from,
                port: segment.from,
                expected: segment.seq + 1,
                question: Vec::new(),
                next: Seq(1000), // easy to guess, so anybody could pretend to be the other side
                rest: None,
                under_way: None,
                window: 1,
                they_are_done: false,
                we_are_done: false,
            });
        }
        let Some(p) = &mut peer else { continue };
        if (p.ip, p.port) != (packet.from, segment.from) {
            continue; // the others have to wait. They'll say hello again
        }
        let over = p.arrived(&segment, &mut answer);
        p.send(card, address, port)?;
        if segment.length() > 0 && p.under_way.is_none() {
            card.send(&p.frame(address, port, Segment::empty(port, p.port, p.next)))?; // only a confirmation
        }
        if over {
            peer = None;
        }
    }
}

impl Peer {
    // ANCHOR: arrived
    /// `true` if that was the end.
    fn arrived(&mut self, segment: &Segment, answer: &mut impl FnMut(&[u8]) -> Option<Vec<u8>>) -> bool {
        if segment.rst {
            return true;
        }
        self.window = segment.window as usize;
        if let (Some(u), Some(ack)) = (&self.under_way, segment.ack)
            && ack == u.end
        {
            self.next = u.end;
            self.under_way = None; // it has arrived, so the next one may go
        }
        // Only what comes next. Everything else is thrown away, and will be sent to us again.
        if !segment.syn && segment.seq == self.expected {
            self.question.extend(segment.data);
            self.expected = self.expected + segment.length() as usize;
            self.they_are_done |= segment.fin;
            if self.rest.is_none() {
                self.rest = answer(&self.question);
            }
        }
        self.we_are_done && self.they_are_done && self.under_way.is_none()
    }
    // ANCHOR_END: arrived

    // ANCHOR: send
    /// The next segment, if none is under way.
    fn send(&mut self, card: &Card, address: Ipv4Addr, port: u16) -> io::Result<()> {
        if self.under_way.is_some() || self.we_are_done {
            return Ok(());
        }
        let mut segment = Segment { push: true, ..Segment::empty(port, self.port, self.next) };
        let data;
        if self.next == Seq(1000) {
            segment.syn = true;
            segment.options = Options { mss: Some(MSS as u16), scale: None };
        } else if let Some(rest) = &mut self.rest {
            data = rest.drain(..rest.len().min(MSS).min(self.window.max(1))).collect::<Vec<u8>>();
            segment.data = &data;
            segment.fin = rest.is_empty();
            self.we_are_done = segment.fin;
        } else if self.they_are_done {
            segment.fin = true; // they left without a question
            self.we_are_done = true;
        } else {
            return Ok(());
        }
        let end = segment.seq + segment.length() as usize;
        let frame = self.frame(address, port, segment);
        card.send(&frame)?;
        self.under_way = Some(UnderWay { frame, end, sent: Instant::now(), attempts: 0 });
        Ok(())
    }
    // ANCHOR_END: send

    fn frame(&self, address: Ipv4Addr, port: u16, segment: Segment) -> Vec<u8> {
        let segment = Segment { from: port, ack: Some(self.expected), window: WINDOW, ..segment };
        let (mut tcp, mut packet, mut frame) = (Vec::new(), Vec::new(), Vec::new());
        segment.write(address, self.ip, &mut tcp);
        ipv4::Packet { from: address, to: self.ip, protocol: ipv4::TCP, ttl: 64, payload: &tcp }
            .write(&mut packet);
        ethernet::Frame { to: self.mac, from: Mac::OURS, kind: ethernet::IPV4, payload: &packet }
            .write(&mut frame);
        frame
    }
}
