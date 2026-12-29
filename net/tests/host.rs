mod common;

use net::host::{Config, Host};
use net::wire::{Mac, arp, ethernet, icmp, ipv4};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

const US: Mac = Mac([2, 0, 0, 0, 0, 2]);
const THEM: Mac = Mac([2, 0, 0, 0, 0, 1]);
const OUR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 2);
const THEIR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 1);

fn host() -> Host {
    Host::new(Config { mac: US, address: OUR_IP, prefix: 24, key: [1, 2] })
}

fn frame(to: Mac, from: Mac, kind: u16, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    ethernet::Frame { to, from, kind, payload }.write(&mut out);
    out
}

fn arp_from(op: arp::Op, mac: Mac, ip: Ipv4Addr) -> Vec<u8> {
    let mut out = Vec::new();
    let target = if op == arp::Op::Ask { Mac::UNKNOWN } else { US };
    arp::Packet { op, sender: (mac, ip), target: (target, OUR_IP) }.write(&mut out);
    frame(if op == arp::Op::Ask { Mac::ALL } else { US }, mac, ethernet::ARP, &out)
}

fn ping_from(mac: Mac, from: Ipv4Addr, to: Ipv4Addr, data: &[u8]) -> Vec<u8> {
    let (mut echo, mut packet) = (Vec::new(), Vec::new());
    icmp::Echo { reply: false, id: 1, number: 1, data }.write(&mut echo);
    ipv4::Packet { from, to, protocol: ipv4::ICMP, ttl: 64, payload: &echo }.write(&mut packet);
    frame(US, mac, ethernet::IPV4, &packet)
}

/// Everything that it wants to send now.
fn all(host: &mut Host, now: Instant) -> Vec<Vec<u8>> {
    std::iter::from_fn(|| host.frame_out(now)).collect()
}

#[test]
fn asks_before_it_answers() {
    let (mut host, now) = (host(), Instant::now());
    host.frame_in(now, &ping_from(THEM, THEIR_IP, OUR_IP, b"abc"));
    let out = all(&mut host, now);
    assert_eq!(out.len(), 1);
    let question = ethernet::Frame::parse(&out[0]).unwrap();
    assert_eq!((question.to, question.kind), (Mac::ALL, ethernet::ARP));
    assert_eq!(arp::Packet::parse(question.payload).unwrap().target.1, THEIR_IP);

    host.frame_in(now, &arp_from(arp::Op::Answer, THEM, THEIR_IP));
    let out = all(&mut host, now);
    assert_eq!(out.len(), 1);
    let answer = ethernet::Frame::parse(&out[0]).unwrap();
    assert_eq!((answer.to, answer.from), (THEM, US));
    let packet = ipv4::Packet::parse(answer.payload).unwrap();
    assert_eq!((packet.from, packet.to), (OUR_IP, THEIR_IP));
    assert_eq!(
        icmp::Echo::parse(packet.payload),
        Some(icmp::Echo { reply: true, id: 1, number: 1, data: b"abc" })
    );

    // Now it knows the neighbour, for a while.
    host.frame_in(now, &ping_from(THEM, THEIR_IP, OUR_IP, b"abc"));
    assert_eq!(all(&mut host, now), out);
    let later = now + Duration::from_secs(61);
    host.frame_in(later, &ping_from(Mac([2, 0, 0, 0, 0, 9]), THEIR_IP, OUR_IP, b"abc"));
    assert_eq!(ethernet::Frame::parse(&all(&mut host, later)[0]).unwrap().kind, ethernet::ARP);
}

#[test]
fn wrong_checksum_is_ignored() {
    let (mut host, now) = (host(), Instant::now());
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    assert_eq!(all(&mut host, now).len(), 1, "the answer to the question");
    let good = ping_from(THEM, THEIR_IP, OUR_IP, b"abc");
    for bit in 14 * 8..good.len() * 8 {
        let mut damaged = good.clone();
        damaged[bit / 8] ^= 1 << (bit % 8);
        host.frame_in(now, &damaged);
        assert!(all(&mut host, now).is_empty(), "bit {bit}");
    }
    assert!(host.counts().malformed > 0);
}

#[test]
fn length_lies() {
    let (mut host, now) = (host(), Instant::now());
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    all(&mut host, now);
    // Ethernet frames have at least 60 bytes, so small packets have rubbish at their end. It isn't data.
    let mut padded = ping_from(THEM, THEIR_IP, OUR_IP, b"abc");
    let length = padded.len();
    padded.resize(60, 0xEE);
    host.frame_in(now, &padded);
    assert_eq!(all(&mut host, now)[0].len(), length);
    // More than there is
    let mut lying = ping_from(THEM, THEIR_IP, OUR_IP, b"abc");
    lying[14 + 2..14 + 4].copy_from_slice(&1000u16.to_be_bytes());
    lying[14 + 10..14 + 12].fill(0);
    let sum = net::wire::checksum(&[&lying[14..34]]);
    lying[14 + 10..14 + 12].copy_from_slice(&sum.to_be_bytes());
    host.frame_in(now, &lying);
    assert!(all(&mut host, now).is_empty());
}

#[test]
fn not_for_us() {
    let (mut host, now) = (host(), Instant::now());
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    all(&mut host, now);
    host.frame_in(now, &ping_from(THEM, THEIR_IP, Ipv4Addr::new(10, 7, 0, 3), b"abc"));
    let mut other = ping_from(THEM, THEIR_IP, OUR_IP, b"abc");
    other[5] = 77; // another hardware address
    host.frame_in(now, &other);
    let mut question = arp_from(arp::Op::Ask, THEM, THEIR_IP);
    *question.last_mut().unwrap() = 3; // who has 10.7.0.3?
    host.frame_in(now, &question);
    // Nobody can be reached outside of our own network.
    host.frame_in(now, &ping_from(THEM, Ipv4Addr::new(8, 8, 8, 8), OUR_IP, b"abc"));
    assert!(all(&mut host, now).is_empty());
}

#[test]
fn many_neighbours() {
    let (mut host, now) = (host(), Instant::now());
    let mut host_16 = Host::new(Config { mac: US, address: OUR_IP, prefix: 16, key: [1, 2] });
    for i in 0..10_000u32 {
        let ip = Ipv4Addr::from(u32::from(Ipv4Addr::new(10, 7, 1, 0)) + i);
        let now = now + Duration::from_millis(i as u64);
        host_16.frame_in(now, &arp_from(arp::Op::Ask, Mac([2, 1, 0, 0, (i >> 8) as u8, i as u8]), ip));
        assert_eq!(all(&mut host_16, now).len(), 1);
        assert!(host_16.neighbours() <= 256);
    }
    // Answers that nobody asked for aren't learned at all.
    host.frame_in(now, &arp_from(arp::Op::Answer, THEM, THEIR_IP));
    assert_eq!(host.neighbours(), 0);
}
