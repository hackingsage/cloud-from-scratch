//! One machine in the network, without a card and without a clock: frames and the time go in, and frames come out.

use crate::wire::{Mac, arp, ethernet, icmp, ipv4};
use std::collections::{HashMap, VecDeque};
use std::net::Ipv4Addr;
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
    /// One packet waits for the answer.
    waiting: Option<Vec<u8>>,
}

const MOST_NEIGHBOURS: usize = 256;
const REMEMBER: Duration = Duration::from_secs(60);
const ASK_AGAIN: Duration = Duration::from_secs(1);
/// Answers that the card hasn't taken yet. More are dropped, so that nobody can fill our memory with questions.
const MOST_ANSWERS: usize = 256;

pub struct Host {
    config: Config,
    neighbours: HashMap<Ipv4Addr, Neighbour>,
    out: VecDeque<Vec<u8>>,
    counts: Counts,
}

impl Host {
    pub fn new(config: Config) -> Host {
        Host { config, neighbours: HashMap::new(), out: VecDeque::new(), counts: Counts::default() }
    }

    pub fn counts(&self) -> &Counts {
        &self.counts
    }

    pub fn neighbours(&self) -> usize {
        self.neighbours.len()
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

    /// The next frame for the card. Call it until there's none.
    pub fn frame_out(&mut self, _now: Instant) -> Option<Vec<u8>> {
        self.out.pop_front()
    }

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
        let new = Neighbour { mac: Some(mac), since: now, waiting: None };
        let before = self.neighbours.insert(ip, new);
        self.forget_oldest();
        if packet.op == arp::Op::Ask {
            self.arp_out(arp::Op::Answer, mac, packet.sender);
        }
        if let Some(waiting) = before.and_then(|n| n.waiting) {
            self.frame(mac, ethernet::IPV4, &waiting);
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

    // ANCHOR: send
    /// Sends it, or first asks who has this address.
    fn send(&mut self, now: Instant, to: Ipv4Addr, protocol: u8, payload: &[u8]) {
        if !self.is_neighbour(to) {
            return self.counts.not_for_us += 1;
        }
        let mut packet = Vec::with_capacity(20 + payload.len());
        ipv4::Packet { from: self.config.address, to, protocol, ttl: 64, payload }.write(&mut packet);
        let known = self.neighbours.get_mut(&to);
        let ask = match known {
            Some(Neighbour { mac: Some(mac), since, .. })
                if now.saturating_duration_since(*since) < REMEMBER =>
            {
                let mac = *mac;
                return self.frame(mac, ethernet::IPV4, &packet);
            }
            Some(n) if n.mac.is_none() => {
                n.waiting = Some(packet);
                let again = now.saturating_duration_since(n.since) >= ASK_AGAIN;
                if again {
                    n.since = now;
                }
                again
            }
            _ => {
                self.neighbours.insert(to, Neighbour { mac: None, since: now, waiting: Some(packet) });
                self.forget_oldest();
                true
            }
        };
        if ask {
            self.arp_out(arp::Op::Ask, Mac::ALL, (Mac::UNKNOWN, to));
        }
    }
    // ANCHOR_END: send

    fn arp_out(&mut self, op: arp::Op, to: Mac, target: (Mac, Ipv4Addr)) {
        let mut packet = Vec::new();
        arp::Packet { op, sender: (self.config.mac, self.config.address), target }.write(&mut packet);
        self.frame(to, ethernet::ARP, &packet);
    }

    fn frame(&mut self, to: Mac, kind: u16, payload: &[u8]) {
        if self.out.len() >= MOST_ANSWERS {
            return self.counts.no_space += 1;
        }
        let mut frame = Vec::with_capacity(14 + payload.len());
        ethernet::Frame { to, from: self.config.mac, kind, payload }.write(&mut frame);
        self.out.push_back(frame);
    }
}
