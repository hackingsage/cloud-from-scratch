mod common;

use common::Dice;
use net::host::{Config, Host};
use net::wire::{Mac, arp, ethernet, icmp, ipv4};
use std::net::Ipv4Addr;
use std::time::{Duration, Instant};

const US: Mac = Mac([2, 0, 0, 0, 0, 2]);
const OUR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 2);
const THEIR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 1);

fn good_frames() -> Vec<Vec<u8>> {
    let them = Mac([2, 0, 0, 0, 0, 1]);
    let (mut question, mut echo, mut packet) = (Vec::new(), Vec::new(), Vec::new());
    arp::Packet { op: arp::Op::Ask, sender: (them, THEIR_IP), target: (Mac::UNKNOWN, OUR_IP) }
        .write(&mut question);
    icmp::Echo { reply: false, id: 1, number: 1, data: b"abcdef" }.write(&mut echo);
    ipv4::Packet { from: THEIR_IP, to: OUR_IP, protocol: ipv4::ICMP, ttl: 64, payload: &echo }
        .write(&mut packet);
    [(ethernet::ARP, question), (ethernet::IPV4, packet)]
        .map(|(kind, payload)| {
            let mut out = Vec::new();
            ethernet::Frame { to: US, from: them, kind, payload: &payload }.write(&mut out);
            out
        })
        .into()
}

#[test]
fn random_bytes() {
    let mut host = Host::new(Config { mac: US, address: OUR_IP, prefix: 24, key: [1, 2] });
    let (mut dice, start, good) = (Dice::new(1), Instant::now(), good_frames());
    for i in 0..1_000_000 {
        let now = start + Duration::from_micros(i * 50);
        let mut frame = if dice.chance(0.2) {
            let length = dice.below(120);
            dice.bytes(length)
        } else {
            good[dice.below(good.len())].clone()
        };
        for _ in 0..dice.below(4) {
            let (at, value) = (dice.below(frame.len()), dice.below(256) as u8);
            if let Some(byte) = frame.get_mut(at) {
                *byte = value;
            }
        }
        frame.truncate(if dice.chance(0.2) { dice.below(frame.len()) } else { frame.len() });
        host.frame_in(now, &frame);
        while host.frame_out(now).is_some() {}
        assert!(host.neighbours() <= 256);
    }
}
