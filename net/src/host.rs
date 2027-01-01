//! One machine in the network, without a card and without a clock: frames and the time go in, and frames come out.

use crate::connection::{Connection, Ends, State};
use crate::seq::Seq;
use crate::wire::tcp::Segment;
use crate::wire::{Mac, arp, ethernet, icmp, ipv4};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

pub struct Config {
    pub mac: Mac,
    pub address: Ipv4Addr,
    /// How many bits at the beginning of an address are the network's. The others are neighbours.
    pub prefix: u8,
    /// Two random numbers, so that nobody can guess ours.
    pub key: [u64; 2],
}

/// What was ignored, and why.
#[derive(Default, Debug, Clone)]
pub struct Counts {
    pub malformed: u64,
    pub not_for_us: u64,
    pub unknown: u64,
    /// We wanted to send more than fits
    pub no_space: u64,
}

struct Neighbour {
    mac: Option<Mac>,
    /// When we've last heard from it. If we don't know it yet: when we've asked.
    since: Instant,
    /// These wait for the answer.
    waiting: Vec<Vec<u8>>,
}

const MOST_NEIGHBOURS: usize = 256;
const REMEMBER: Duration = Duration::from_secs(60);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// Answers that the card hasn't taken yet. More are dropped, so that nobody can fill our memory with questions.
const MOST_ANSWERS: usize = 256;
/// Ethernet's and IPv4's, in front of each packet
const HEADERS: usize = 14 + 20;

/// The name of a connection. Never used twice.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Id(u64);

/// Something has changed, so whoever waits for it should look again.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Event {
    Connection(Id),
    /// Somebody can be accepted on this port.
    Listener(u16),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CantConnect {
    /// Not in our network
    Unreachable,
    /// All of our ports are in use for this address, or there are too many connections.
    Full,
}

/// For each listener: hellos without an end, and connections that nobody has accepted yet
const MOST_WAITING: usize = 128;
const MOST_CONNECTIONS: usize = 4096;
/// Ports for our own connections
const OUR_PORTS: std::ops::RangeInclusive<u16> = 49152..=65535;

struct Entry {
    connection: Connection,
    place: Place,
    /// The one that's in `times`
    time: Option<Instant>,
    in_line: bool,
    told: bool,
}

/// Who takes care of a connection?
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// They've said hello, but the third packet is missing.
    HalfOpen,
    /// It waits for `accept`.
    Ready,
    Program,
    /// Nobody. It's gone as soon as it's closed.
    Nobody,
}

#[derive(Default)]
struct Listener {
    half_open: usize,
    ready: VecDeque<Id>,
}

pub struct Host {
    config: Config,
    begin: Option<Instant>,
    neighbours: HashMap<Ipv4Addr, Neighbour>,
    out: VecDeque<Vec<u8>>,
    counts: Counts,
    connections: HashMap<Id, Entry>,
    by_ends: HashMap<Ends, Id>,
    listeners: HashMap<u16, Listener>,
    next_id: u64,
    /// Those that may have something to send. Each sends one segment, and goes to the back.
    line: VecDeque<Id>,
    times: BTreeSet<(Instant, Id)>,
    news: Vec<Event>,
}

impl Host {
    pub fn new(config: Config) -> Host {
        Host {
            config,
            begin: None,
            neighbours: HashMap::new(),
            out: VecDeque::new(),
            counts: Counts::default(),
            connections: HashMap::new(),
            by_ends: HashMap::new(),
            listeners: HashMap::new(),
            next_id: 0,
            line: VecDeque::new(),
            times: BTreeSet::new(),
            news: Vec::new(),
        }
    }

    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    pub fn neighbours(&self) -> usize {
        self.neighbours.len()
    }

    /// All of them, also those that are only waiting for their end.
    pub fn connections(&self) -> usize {
        self.connections.len()
    }

    // ANCHOR: frame_in
    /// A frame has arrived.
    pub fn frame_in(&mut self, now: Instant, frame: &[u8]) {
        let Some(frame) = ethernet::Frame::parse(frame) else { return self.counts.malformed += 1 };
        if frame.to != self.config.mac && frame.to != Mac::ALL || !frame.from.is_single() {
            return self.counts.not_for_us += 1;
        }
        match frame.kind {
            ethernet::ARP => match arp::Packet::parse(frame.payload) {
                Some(packet) => self.arp_in(now, &packet),
                None => self.counts.malformed += 1,
            },
            ethernet::IPV4 => match ipv4::Packet::parse(frame.payload) {
                Some(packet) if packet.to == self.config.address && self.is_neighbour(packet.from) => {
                    self.still_there(now, packet.from, frame.from);
                    self.packet_in(now, &packet);
                }
                Some(_) => self.counts.not_for_us += 1,
                None => self.counts.malformed += 1,
            },
            _ => self.counts.unknown += 1,
        }
    }
    // ANCHOR_END: frame_in

    // ANCHOR: frame_out
    /// The next frame for the card. Call it until there's none.
    pub fn frame_out(&mut self, now: Instant) -> Option<Vec<u8>> {
        while let Some(&(at, id)) = self.times.first()
            && at <= now
        {
            self.times.pop_first();
            if let Some(entry) = self.connections.get_mut(&id) {
                entry.time = None;
            }
            self.get_in_line(id);
        }
        loop {
            if let Some(frame) = self.out.pop_front() {
                return Some(frame);
            }
            let id = self.line.pop_front()?;
            let Some(entry) = self.connections.get_mut(&id) else { continue };
            entry.in_line = false;
            let to = *entry.connection.ends().remote.ip();
            let before = entry.connection.state();
            // Everybody has a turn: one segment, and then the next connection.
            let mut frame = vec![0; HEADERS];
            let sent = entry
                .connection
                .next_segment(now)
                .map(|s| s.write(self.config.address, to, &mut frame))
                .is_some();
            // That we've had a look is no news. Whoever waits for space would look again, forever.
            let news = self.connections.get(&id).is_some_and(|e| e.connection.state() != before);
            self.settle(id, news);
            if sent {
                self.get_in_line(id);
                self.send_frame(now, to, ipv4::TCP, frame);
            }
        }
    }
    // ANCHOR_END: frame_out

    /// Is there a connection that hasn't said everything? Waiting for late segments doesn't count.
    pub fn busy(&self) -> bool {
        self.wants_to_send() || self.connections.values().any(|e| e.connection.state() != State::TimeWait)
    }

    /// Ask again at this time, even if nothing has arrived.
    pub fn next_time(&self) -> Option<Instant> {
        self.times.first().map(|(at, _)| *at)
    }

    /// What has changed since the last time.
    pub fn news(&mut self) -> Vec<Event> {
        for event in &self.news {
            if let Event::Connection(id) = event
                && let Some(entry) = self.connections.get_mut(id)
            {
                entry.told = false;
            }
        }
        std::mem::take(&mut self.news)
    }

    // ---- Connections ----

    /// From now on, others can connect to this port. `false` if somebody listens there already.
    pub fn listen(&mut self, port: u16) -> bool {
        if port == 0 || self.listeners.contains_key(&port) {
            return false;
        }
        self.listeners.insert(port, Listener::default());
        true
    }

    /// Whoever hasn't been accepted yet is sent away.
    pub fn stop_listening(&mut self, port: u16) {
        self.listeners.remove(&port);
        let waiting = |e: &Entry| [Place::HalfOpen, Place::Ready].contains(&e.place);
        let ours =
            self.connections.iter().filter(|(_, e)| waiting(e) && e.connection.ends().local.port() == port);
        for id in ours.map(|(id, _)| *id).collect::<Vec<_>>() {
            if let Some(entry) = self.connections.get_mut(&id) {
                entry.place = Place::Nobody;
                entry.connection.abort();
            }
            self.get_in_line(id); // the reset has to go out
        }
    }

    pub fn accept(&mut self, port: u16) -> Option<Id> {
        let id = self.listeners.get_mut(&port)?.ready.pop_front()?;
        self.connections.get_mut(&id)?.place = Place::Program;
        Some(id)
    }

    pub fn connect(&mut self, now: Instant, to: SocketAddrV4) -> Result<Id, CantConnect> {
        if !self.is_neighbour(*to.ip()) || to.port() == 0 {
            return Err(CantConnect::Unreachable);
        }
        if !self.make_space() {
            return Err(CantConnect::Full);
        }
        // Begin anywhere, so that nobody can guess the next one.
        let count = OUR_PORTS.len();
        let start = self.secret(&(to, self.next_id)) as usize;
        let ends = (0..count)
            .map(|i| OUR_PORTS.start() + ((start + i) % count) as u16)
            .map(|port| Ends { local: SocketAddrV4::new(self.config.address, port), remote: to })
            .find(|ends| !self.by_ends.contains_key(ends) && !self.listeners.contains_key(&ends.local.port()))
            .ok_or(CantConnect::Full)?;
        let connection = Connection::connect(ends, self.first_number(now, &ends), now);
        Ok(self.add(connection, Place::Program))
    }

    /// Does something with a connection. That's not news: whoever does it knows about it already.
    pub fn with<R>(&mut self, id: Id, f: impl FnOnce(&mut Connection) -> R) -> Option<R> {
        let entry = self.connections.get_mut(&id)?;
        let result = f(&mut entry.connection);
        let send = entry.connection.wants_to_send();
        self.settle(id, false);
        if send {
            self.get_in_line(id);
        }
        Some(result)
    }

    /// Is there something for the card, or will there be after a look?
    pub fn wants_to_send(&self) -> bool {
        !self.out.is_empty() || !self.line.is_empty()
    }

    /// The program doesn't want it any more. What was written still arrives.
    pub fn forget(&mut self, id: Id) {
        if let Some(entry) = self.connections.get_mut(&id) {
            entry.place = Place::Nobody;
            entry.connection.desert();
            self.settle(id, false);
            self.get_in_line(id);
        }
    }

    fn add(&mut self, connection: Connection, place: Place) -> Id {
        let id = Id(self.next_id);
        self.next_id += 1;
        self.by_ends.insert(connection.ends(), id);
        self.connections.insert(id, Entry { connection, place, time: None, in_line: false, told: false });
        self.get_in_line(id);
        id
    }

    fn get_in_line(&mut self, id: Id) {
        if let Some(entry) = self.connections.get_mut(&id)
            && !entry.in_line
        {
            entry.in_line = true;
            self.line.push_back(id);
        }
    }

    // ANCHOR: settle
    /// Something has happened to this connection. Who has to know? `news`: also the program
    fn settle(&mut self, id: Id, news: bool) {
        let Some(entry) = self.connections.get_mut(&id) else { return };
        let (state, port) = (entry.connection.state(), entry.connection.ends().local.port());
        match entry.place {
            Place::HalfOpen if state != State::SynReceived => {
                if let Some(listener) = self.listeners.get_mut(&port) {
                    listener.half_open -= 1;
                    if state == State::Closed {
                        entry.place = Place::Nobody;
                    } else {
                        entry.place = Place::Ready;
                        listener.ready.push_back(id);
                        self.news.push(Event::Listener(port));
                    }
                }
            }
            Place::Program if news && !entry.told => {
                entry.told = true;
                self.news.push(Event::Connection(id));
            }
            _ => {}
        }
        let time = entry.connection.next_time();
        if time != entry.time {
            entry.time.map(|at| self.times.remove(&(at, id)));
            time.map(|at| self.times.insert((at, id)));
            entry.time = time;
        }
        if state == State::Closed && !entry.connection.has_last_word() {
            // The program may still hold it, and read what's left. But the ports are free for a new one.
            let ends = entry.connection.ends();
            if entry.place == Place::Nobody {
                self.connections.remove(&id);
            }
            if self.by_ends.get(&ends) == Some(&id) {
                self.by_ends.remove(&ends);
            }
        }
    }
    // ANCHOR_END: settle

    /// If there are too many, the oldest one goes that's only waiting for late segments.
    fn make_space(&mut self) -> bool {
        if self.connections.len() < MOST_CONNECTIONS {
            return true;
        }
        let waiting = |e: &Entry| e.place == Place::Nobody && e.connection.state() == State::TimeWait;
        let oldest = self.connections.iter().filter(|(_, e)| waiting(e)).map(|(id, _)| *id).min();
        oldest.is_some_and(|id| {
            self.remove(id);
            true
        })
    }

    fn remove(&mut self, id: Id) {
        if let Some(entry) = self.connections.remove(&id) {
            self.by_ends.remove(&entry.connection.ends());
            entry.time.map(|at| self.times.remove(&(at, id)));
        }
    }

    // ANCHOR: first_number
    /// Where the numbers of a new connection begin (RFC 6528). They go on with the clock, so that old segments don't fit
    /// into a new connection. And they depend on a secret, so that nobody else can guess them. The clock makes 250,000 in
    /// a second. A fast connection uses more, so see `tcp_in` for what happens if one takes the place of another.
    fn first_number(&mut self, now: Instant, ends: &Ends) -> Seq {
        let begin = *self.begin.get_or_insert(now);
        let clock = now.saturating_duration_since(begin).as_micros() / 4;
        Seq(self.secret(ends) as u32) + clock as u32 as usize
    }
    // ANCHOR_END: first_number

    fn secret(&self, what: &impl Hash) -> u64 {
        let mut hasher = DefaultHasher::new();
        (self.config.key, what).hash(&mut hasher);
        hasher.finish()
    }

    // ANCHOR: tcp_in
    fn tcp_in(&mut self, now: Instant, from: Ipv4Addr, segment: &Segment) {
        let local = SocketAddrV4::new(self.config.address, segment.to);
        let ends = Ends { local, remote: SocketAddrV4::new(from, segment.from) };
        let mut first = self.first_number(now, &ends);
        if let Some(&id) = self.by_ends.get(&ends)
            && let Some(entry) = self.connections.get_mut(&id)
        {
            if !entry.connection.may_be_replaced(segment) {
                entry.connection.arrived(now, segment);
                self.settle(id, true);
                return self.get_in_line(id);
            }
            first = first.later(entry.connection.give_way());
            self.settle(id, true);
        }
        let hello = segment.syn && segment.ack.is_none() && !segment.rst && !segment.fin;
        match self.listeners.get(&segment.to) {
            Some(listener) if hello => {
                if listener.half_open + listener.ready.len() >= MOST_WAITING || !self.make_space() {
                    return self.counts.no_space += 1; // no answer. They'll try again
                }
                let connection = Connection::accept(ends, first, segment, now);
                self.add(connection, Place::HalfOpen);
                if let Some(listener) = self.listeners.get_mut(&segment.to) {
                    listener.half_open += 1;
                }
            }
            _ if segment.rst => {} // never a reset for a reset, or two confused sides would go on forever
            _ => {
                let reset = Segment::empty(segment.to, segment.from, segment.ack.unwrap_or(Seq(0)));
                let ack = segment.ack.is_none().then(|| segment.seq + segment.length() as usize);
                let mut bytes = Vec::new();
                Segment { rst: true, ack, ..reset }.write(self.config.address, from, &mut bytes);
                self.send(now, from, ipv4::TCP, &bytes);
            }
        }
    }
    // ANCHOR_END: tcp_in

    fn packet_in(&mut self, now: Instant, packet: &ipv4::Packet) {
        match packet.protocol {
            ipv4::ICMP => match icmp::Echo::parse(packet.payload) {
                Some(echo) if !echo.reply => {
                    let mut answer = Vec::new();
                    icmp::Echo { reply: true, ..echo }.write(&mut answer);
                    self.send(now, packet.from, ipv4::ICMP, &answer);
                }
                Some(_) => self.counts.unknown += 1,
                None => self.counts.malformed += 1,
            },
            ipv4::TCP => match Segment::parse(packet.from, packet.to, packet.payload) {
                Some(segment) => self.tcp_in(now, packet.from, &segment),
                None => self.counts.malformed += 1,
            },
            _ => self.counts.unknown += 1,
        }
    }

    // ---- Neighbours ----

    /// Another machine in our own network. shortcut: others would need a gateway
    fn is_neighbour(&self, ip: Ipv4Addr) -> bool {
        let network = u32::MAX.checked_shl(32 - self.config.prefix.min(32) as u32).unwrap_or(0);
        let host = u32::from(ip) & !network;
        let same = (u32::from(ip) ^ u32::from(self.config.address)) & network == 0;
        same && ip != self.config.address && host != 0 && host != !network
    }

    fn arp_in(&mut self, now: Instant, packet: &arp::Packet) {
        let (mac, ip) = packet.sender;
        if packet.target.1 != self.config.address || !self.is_neighbour(ip) || !mac.is_single() {
            return self.counts.not_for_us += 1;
        }
        // An answer is only believed if we've asked. A question tells us who's asking, and will want an answer soon.
        if packet.op == arp::Op::Answer && self.neighbours.get(&ip).is_none_or(|n| n.mac.is_some()) {
            return self.counts.unknown += 1;
        }
        let new = Neighbour { mac: Some(mac), since: now, waiting: Vec::new() };
        let before = self.neighbours.insert(ip, new);
        self.forget_oldest();
        if packet.op == arp::Op::Ask {
            self.arp_out(arp::Op::Answer, mac, packet.sender);
        }
        for frame in before.map_or(Vec::new(), |n| n.waiting) {
            self.address_and_send(mac, frame);
        }
    }

    fn still_there(&mut self, now: Instant, ip: Ipv4Addr, mac: Mac) {
        if let Some(n) = self.neighbours.get_mut(&ip)
            && n.mac == Some(mac)
            && now.saturating_duration_since(n.since) < REMEMBER
        {
            n.since = now;
        }
    }

    fn forget_oldest(&mut self) {
        while self.neighbours.len() > MOST_NEIGHBOURS {
            let Some(ip) = self.neighbours.iter().min_by_key(|(_, n)| n.since).map(|(ip, _)| *ip) else {
                return;
            };
            self.neighbours.remove(&ip);
        }
    }

    fn send(&mut self, now: Instant, to: Ipv4Addr, protocol: u8, payload: &[u8]) {
        let mut frame = vec![0; HEADERS];
        frame.extend(payload);
        self.send_frame(now, to, protocol, frame);
    }

    // ANCHOR: send
    /// Sends it, or first asks who has this address. In front, there's space for the two headers.
    fn send_frame(&mut self, now: Instant, to: Ipv4Addr, protocol: u8, mut frame: Vec<u8>) {
        if !self.is_neighbour(to) {
            return self.counts.not_for_us += 1;
        }
        let packet = ipv4::Packet { from: self.config.address, to, protocol, ttl: 64, payload: &[] };
        let header = packet.header(frame.len() - HEADERS);
        frame[14..HEADERS].copy_from_slice(&header);
        let known = self.neighbours.get(&to).is_some_and(|n| n.mac.is_some());
        let waiting = if known { 0 } else { self.neighbours.values().map(|n| n.waiting.len()).sum() };
        let ask = match self.neighbours.get_mut(&to) {
            Some(Neighbour { mac: Some(mac), since, .. })
                if now.saturating_duration_since(*since) < REMEMBER =>
            {
                let mac = *mac;
                return self.address_and_send(mac, frame);
            }
            Some(n) if n.mac.is_none() => {
                if waiting < MOST_ANSWERS {
                    n.waiting.push(frame);
                }
                let again = now.saturating_duration_since(n.since) >= ASK_AGAIN;
                if again {
                    n.since = now;
                }
                again
            }
            _ => {
                self.neighbours.insert(to, Neighbour { mac: None, since: now, waiting: vec![frame] });
                self.forget_oldest();
                true
            }
        };
        if ask {
            self.arp_out(arp::Op::Ask, Mac::ALL, (Mac::UNKNOWN, to));
        }
    }
    // ANCHOR_END: send

    /// Now we know which card it's for.
    fn address_and_send(&mut self, to: Mac, mut frame: Vec<u8>) {
        let mut header = Vec::with_capacity(14);
        ethernet::Frame { to, from: self.config.mac, kind: ethernet::IPV4, payload: &[] }.write(&mut header);
        frame[..14].copy_from_slice(&header);
        self.push(frame);
    }

    fn arp_out(&mut self, op: arp::Op, to: Mac, target: (Mac, Ipv4Addr)) {
        let (mut packet, mut frame) = (Vec::new(), Vec::new());
        arp::Packet { op, sender: (self.config.mac, self.config.address), target }.write(&mut packet);
        ethernet::Frame { to, from: self.config.mac, kind: ethernet::ARP, payload: &packet }
            .write(&mut frame);
        self.push(frame);
    }

    fn push(&mut self, frame: Vec<u8>) {
        if self.out.len() >= MOST_ANSWERS {
            return self.counts.no_space += 1;
        }
        self.out.push_back(frame);
    }
}
