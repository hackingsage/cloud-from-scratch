mod common;
#[path = "common/world.rs"]
mod world;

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

#[test]
fn damaged_conversations() {
    // Two hosts talk, and somebody in between damages, cuts, repeats and mixes up their frames. Then it's quiet again.
    for seed in 0..300 {
        let config = |n: u8| Config {
            mac: Mac([2, 0, 0, 0, 0, n]),
            address: Ipv4Addr::new(10, 7, 0, n),
            prefix: 24,
            key: [seed, n as u64],
        };
        let mut world = world::World::new(seed, Host::new(config(1)), Host::new(config(2)), Instant::now());
        world.sides[1].listen(80);
        let mut dice = Dice::new(seed + 1000);
        let mut old: Vec<Vec<u8>> = Vec::new();
        let (mut ids, mut space) = (Vec::new(), [0; 3000]);
        for _ in 0..200 {
            let now = world.now;
            if dice.chance(0.1) {
                ids.extend(
                    world.sides[0]
                        .connect(now, std::net::SocketAddrV4::new([10, 7, 0, 2].into(), 80))
                        .map(|id| (0, id)),
                );
            }
            ids.extend(world.sides[1].accept(80).map(|id| (1, id)));
            if !ids.is_empty() {
                let at = dice.below(ids.len());
                let (side, id) = ids[at];
                let count = dice.below(3000);
                match dice.below(6) {
                    0..3 => drop(world.sides[side].with(id, |c| c.write(&space[..count]))),
                    3 | 4 => drop(world.sides[side].with(id, |c| c.read(&mut space))),
                    _ => {
                        world.sides[side].forget(id);
                        ids.remove(at);
                    }
                }
            }
            world.wait(Duration::from_millis(dice.below(300) as u64));
            old.extend(world.sent.drain(..).map(|s| s.2));
            for _ in 0..dice.below(5) {
                let Some(mut frame) = old.get(dice.below(old.len())).cloned() else { break };
                for _ in 0..dice.below(3) {
                    let at = dice.below(frame.len());
                    frame[at] = dice.below(256) as u8;
                }
                frame.truncate(if dice.chance(0.2) { dice.below(frame.len()) } else { frame.len() });
                // Mostly with a right checksum, or nearly nothing would come through.
                if dice.chance(0.8) {
                    repair(&mut frame);
                }
                let (side, now) = (dice.below(2), world.now);
                world.sides[side].frame_in(now, &frame);
            }
        }
        ids.iter().for_each(|(side, id)| world.sides[*side].forget(*id));
        world.sides[1].stop_listening(80);
        world.wait(Duration::from_secs(2000));
        assert_eq!([world.sides[0].connections(), world.sides[1].connections()], [0, 0], "seed {seed}");
    }
}

/// Corrects both checksums, if it looks like TCP.
fn repair(frame: &mut [u8]) {
    if frame.len() < 54 {
        return;
    }
    frame[24..26].fill(0);
    let sum = net::wire::checksum(&[&frame[14..34]]);
    frame[24..26].copy_from_slice(&sum.to_be_bytes());
    frame[50..52].fill(0);
    let length = (frame.len() - 34) as u16;
    let pseudo = [&frame[26..34], &[0, 6], &length.to_be_bytes()].concat();
    let sum = net::wire::checksum(&[&pseudo, &frame[34..]]);
    frame[50..52].copy_from_slice(&sum.to_be_bytes());
}
