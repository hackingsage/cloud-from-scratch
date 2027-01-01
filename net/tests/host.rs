mod common;
#[path = "common/world.rs"]
mod world;

use net::connection::State;
use net::host::{CantConnect, Config, Event, Host, Id};
use net::seq::Seq;
use net::wire::tcp::Segment;
use net::wire::{Mac, arp, ethernet, icmp, ipv4};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};
use world::World;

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

// ---- Connections ----

const S: Duration = Duration::from_secs(1);
const SERVER: SocketAddrV4 = SocketAddrV4::new(OUR_IP, 80);

/// Host 0 is "them", with 10.7.0.1, and host 1 is ours, with a listener on port 80.
fn two() -> World<Host> {
    let them = Host::new(Config { mac: THEM, address: THEIR_IP, prefix: 24, key: [9, 9] });
    let mut us = host();
    assert!(us.listen(80) && !us.listen(80));
    World::new(1, them, us, Instant::now())
}

fn open(world: &mut World<Host>) -> (Id, Id) {
    let now = world.now;
    let a = world.sides[0].connect(now, SERVER).unwrap();
    let mut b = None;
    world.run(5 * S, |w| {
        b = b.or_else(|| w.sides[1].accept(80));
        b.is_some()
    });
    (a, b.unwrap())
}

fn state(host: &mut Host, id: Id) -> Option<State> {
    host.with(id, |c| c.state())
}

#[test]
fn a_hundred_at_once() {
    let mut world = two();
    let now = world.now;
    let ids: Vec<_> = (0..100).map(|_| world.sides[0].connect(now, SERVER).unwrap()).collect();
    world.run(S, |w| ids.iter().all(|id| state(&mut w.sides[0], *id) == Some(State::Established)));
    for (i, id) in ids.iter().enumerate() {
        let text = format!("this is number {i}").repeat(1000);
        assert_eq!(world.sides[0].with(*id, |c| c.write(text.as_bytes())).unwrap(), Ok(text.len()));
        world.sides[0].with(*id, |c| c.close());
    }
    let (mut theirs, mut back, mut over) = (Vec::new(), vec![Vec::<u8>::new(); 100], 0);
    let mut space = [0; 5000];
    world.run(100 * S, |w| {
        theirs.extend(std::iter::from_fn(|| w.sides[1].accept(80)));
        for &id in &theirs {
            // An echo
            w.sides[1].with(id, |c| {
                while c.can_write()
                    && let Ok(Some(n)) = c.read(&mut space)
                {
                    if n == 0 {
                        return c.close();
                    }
                    assert_eq!(c.write(&space[..n]), Ok(n));
                }
            });
        }
        for (id, back) in ids.iter().zip(&mut back) {
            while let Some(Ok(Some(n))) = w.sides[0].with(*id, |c| c.read(&mut space)) {
                if n == 0 {
                    w.sides[0].forget(*id);
                    over += 1;
                    break;
                }
                back.extend(&space[..n]);
            }
        }
        over == 100
    });
    for (i, back) in back.iter().enumerate() {
        assert!(*back == format!("this is number {i}").repeat(1000).as_bytes(), "{i}");
    }
    theirs.iter().for_each(|id| world.sides[1].forget(*id));
    world.wait(130 * S);
    assert_eq!([world.sides[0].connections(), world.sides[1].connections()], [0, 0], "nothing is left");
    assert_eq!(world.sides[1].next_time(), None);
}

#[test]
fn closed_port() {
    let mut world = two();
    let now = world.now;
    let id = world.sides[0].connect(now, SocketAddrV4::new(OUR_IP, 81)).unwrap();
    world.run(S, |w| state(&mut w.sides[0], id) == Some(State::Closed));
    let error = world.sides[0].with(id, |c| c.error()).unwrap();
    assert_eq!(error, Some(net::connection::Error::Refused));
    let elsewhere = SocketAddrV4::new([8, 8, 8, 8].into(), 80);
    assert_eq!(world.sides[0].connect(now, elsewhere), Err(CantConnect::Unreachable));
}

fn segment_from(ip: Ipv4Addr, mac: Mac, segment: &Segment) -> Vec<u8> {
    let (mut tcp, mut packet) = (Vec::new(), Vec::new());
    segment.write(ip, OUR_IP, &mut tcp);
    ipv4::Packet { from: ip, to: OUR_IP, protocol: ipv4::TCP, ttl: 64, payload: &tcp }.write(&mut packet);
    frame(US, mac, ethernet::IPV4, &packet)
}

/// The segments among these frames.
fn segments(frames: &[Vec<u8>]) -> Vec<(Ipv4Addr, Segment<'_>)> {
    let ip = |f| ipv4::Packet::parse(ethernet::Frame::parse(f)?.payload);
    let packets = frames.iter().filter_map(|f| ip(f));
    packets.filter_map(|p| Some((p.to, Segment::parse(p.from, p.to, p.payload)?))).collect()
}

#[test]
fn no_reset_for_a_reset() {
    let (mut host, now) = (host(), Instant::now());
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    all(&mut host, now);
    let answer = |host: &mut Host, segment: &Segment| {
        host.frame_in(now, &segment_from(THEIR_IP, THEM, segment));
        let out = all(host, now);
        segments(&out).first().map(|(_, s)| (s.rst, s.seq, s.ack))
    };
    let empty = Segment::empty(5, 80, Seq(70));
    assert_eq!(
        answer(&mut host, &Segment { ack: Some(Seq(9)), ..empty.clone() }),
        Some((true, Seq(9), None))
    );
    assert_eq!(
        answer(&mut host, &Segment { syn: true, ..empty.clone() }),
        Some((true, Seq(0), Some(Seq(71))))
    );
    assert_eq!(answer(&mut host, &Segment { rst: true, ..empty.clone() }), None);
    assert_eq!(answer(&mut host, &Segment { rst: true, ack: Some(Seq(9)), ..empty }), None);
}

#[test]
fn flood_of_hellos() {
    let mut world = two();
    let (a, b) = open(&mut world);
    let now = world.now;
    for i in 0..100_000u32 {
        let hello = Segment { syn: true, window: 1000, ..Segment::empty(i as u16, 80, Seq(i)) };
        let from = Ipv4Addr::new(10, 7, 0, 3 + (i % 250) as u8);
        world.sides[1].frame_in(now, &segment_from(from, Mac([2, 3, 0, 0, 0, i as u8]), &hello));
        if i % 100 == 0 {
            while world.sides[1].frame_out(now).is_some() {}
        }
        assert!(world.sides[1].connections() <= 129 && world.sides[1].neighbours() <= 256);
    }
    // Those who are connected don't notice.
    world.sides[0].with(a, |c| c.write(b"still there?")).unwrap().unwrap();
    world.run(S, |w| w.sides[1].with(b, |c| c.read(&mut [0; 50])) == Some(Ok(Some(12))));
    // And after a while, there's space again.
    world.wait(200 * S);
    assert_eq!(world.sides[1].connections(), 1);
    open(&mut world);
}

#[test]
fn same_ports_again() {
    // They close, and connect again from the same port, while we still wait for late segments.
    let mut host = host();
    host.listen(80);
    let mut now = Instant::now();
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    all(&mut host, now);
    let mut last_number = None::<Seq>;
    let mut theirs = Seq(1000);
    for round in 0..3 {
        let send = |host: &mut Host, now, segment: Segment| {
            host.frame_in(now, &segment_from(THEIR_IP, THEM, &segment));
            let out = all(host, now);
            segments(&out).last().map(|(_, s)| (s.seq, s.ack, s.syn, s.fin, s.rst))
        };
        let empty = |seq| Segment { window: 1000, ..Segment::empty(7777, 80, seq) };
        let (ours, ack, syn, ..) = send(&mut host, now, Segment { syn: true, ..empty(theirs) }).unwrap();
        assert!(syn && ack == Some(theirs + 1), "round {round}");
        assert!(last_number.is_none_or(|l| l.before(ours)), "our numbers must go on, too");
        send(&mut host, now, Segment { ack: Some(ours + 1), ..empty(theirs + 1) });
        let id = host.accept(80).unwrap();
        host.with(id, |c| c.close());
        host.forget(id);
        assert!(segments(&all(&mut host, now))[0].1.fin);
        send(&mut host, now, Segment { ack: Some(ours + 2), fin: true, ..empty(theirs + 1) });
        assert_eq!(host.connections(), 1, "it waits for late segments");
        // An old one arrives late: it's told what we know, and nothing else happens.
        let late = send(&mut host, now, Segment { ack: Some(ours + 1), data: b"late", ..empty(theirs + 1) });
        assert_eq!(late.unwrap().1, Some(theirs + 2));
        // An old hello doesn't begin anything.
        send(&mut host, now, Segment { syn: true, ..empty(theirs) });
        assert!(host.accept(80).is_none());
        now += S;
        last_number = Some(ours);
        theirs = theirs + 5000;
    }
}

#[test]
fn first_numbers_differ() {
    let mut numbers = Vec::new();
    for key in 0..20 {
        let mut host = Host::new(Config { mac: US, address: OUR_IP, prefix: 24, key: [key, 0] });
        let now = Instant::now();
        host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
        for port in 1..20 {
            host.connect(now, SocketAddrV4::new(THEIR_IP, port)).unwrap();
        }
        numbers.extend(segments(&all(&mut host, now)).iter().map(|(_, s)| (s.seq.0, s.from)));
    }
    assert_eq!(numbers.len(), 380);
    numbers.sort();
    numbers.dedup();
    assert_eq!(numbers.len(), 380);
}

#[test]
fn runs_out_of_ports() {
    let (mut host, now) = (host(), Instant::now());
    let ids: Vec<_> =
        std::iter::from_fn(|| host.connect(now, SocketAddrV4::new(THEIR_IP, 80)).ok()).collect();
    assert_eq!(ids.len(), 4096);
    assert_eq!(host.connect(now, SocketAddrV4::new(THEIR_IP, 80)), Err(CantConnect::Full));
    host.forget(ids[7]);
    assert!(host.connect(now, SocketAddrV4::new(THEIR_IP, 80)).is_ok());
}

#[test]
fn everybody_gets_a_turn() {
    let mut world = two();
    let pairs: Vec<_> = (0..4).map(|_| open(&mut world)).collect();
    world.wait(S);
    let before = world.sent.len();
    let now = world.now;
    for (_, b) in &pairs {
        world.sides[1].with(*b, |c| c.write(&[1; 14600])).unwrap().unwrap();
    }
    let out = all(&mut world.sides[1], now);
    let order: Vec<_> = segments(&out).iter().map(|(_, s)| s.to).collect();
    assert_eq!((order.len(), before), (40, world.sent.len()));
    for four in order.chunks(4) {
        assert_eq!(four, &order[..4], "one segment each, in turn");
    }
}

#[test]
fn news() {
    let mut world = two();
    let (a, b) = open(&mut world);
    world.wait(S);
    world.sides.iter_mut().for_each(|s| drop(s.news()));
    world.sides[0].with(a, |c| c.write(b"hello")).unwrap().unwrap();
    world.wait(S);
    assert_eq!(world.sides[1].news(), [Event::Connection(b)]);
    // Looking isn't news. Otherwise, somebody who waits would wake himself forever.
    world.sides[1].with(b, |c| c.read(&mut [0; 50])).unwrap().unwrap();
    world.sides[1].with(b, |c| c.read(&mut [0; 50])).unwrap().unwrap();
    assert_eq!(world.sides[1].news(), []);
    world.sides[0].connect(world.now, SERVER).unwrap();
    world.wait(S);
    assert_eq!(world.sides[1].news(), [Event::Listener(80)]);
}

#[test]
fn dropped_with_unread_data() {
    let mut world = two();
    let (a, b) = open(&mut world);
    world.sides[0].with(a, |c| c.write(b"nobody will read this")).unwrap().unwrap();
    world.wait(S);
    world.sides[1].forget(b);
    world.run(S, |w| state(&mut w.sides[0], a) == Some(State::Closed));
    assert_eq!(world.sides[0].with(a, |c| c.error()), Some(Some(net::connection::Error::Reset)));
    assert_eq!(world.sides[1].connections(), 0);
}

/// They say something, and hear the last of our answers.
fn say(host: &mut Host, now: Instant, segment: Segment) -> Option<(Seq, Option<Seq>, bool, usize)> {
    host.frame_in(now, &segment_from(THEIR_IP, THEM, &segment));
    segments(&all(host, now)).last().map(|(_, s)| (s.seq, s.ack, s.syn, s.data.len()))
}

#[test]
fn connects_again_while_the_program_holds_the_old_one() {
    for reset in [true, false] {
        let (mut host, mut now) = (host(), Instant::now());
        host.listen(80);
        host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
        all(&mut host, now);
        let from = |seq| Segment { window: 1000, ..Segment::empty(7777, 80, seq) };
        let hello = |seq| Segment { syn: true, ..from(seq) };
        let ours = say(&mut host, now, hello(Seq(1000))).unwrap().0;
        say(&mut host, now, Segment { ack: Some(ours + 1), data: b"unread", ..from(Seq(1001)) });
        let old = host.accept(80).unwrap();
        if reset {
            say(&mut host, now, Segment { rst: true, ..from(Seq(1007)) });
        } else {
            host.with(old, |c| c.close());
            all(&mut host, now);
            say(&mut host, now, Segment { ack: Some(ours + 2), fin: true, ..from(Seq(1007)) });
            assert_eq!(state(&mut host, old), Some(State::TimeWait));
        }
        now += S;
        let (ours, ack, syn, _) = say(&mut host, now, hello(Seq(9000))).expect("no answer at all");
        assert_eq!((ack, syn), (Some(Seq(9001)), true), "reset: {reset}");
        say(&mut host, now, Segment { ack: Some(ours + 1), ..from(Seq(9001)) });
        let new = host.accept(80).unwrap();
        // The old one still has what nobody has read. If it goes, the new one doesn't notice.
        let mut space = [0; 10];
        assert_eq!(host.with(old, |c| c.read(&mut space)), Some(Ok(Some(6))));
        host.forget(old);
        all(&mut host, now);
        assert_eq!(host.connections(), 1);
        say(&mut host, now, Segment { ack: Some(ours + 1), data: b"new", ..from(Seq(9001)) });
        assert_eq!(host.with(new, |c| c.read(&mut space)), Some(Ok(Some(3))));
    }
}

#[test]
fn numbers_go_on_behind_the_last_byte() {
    // So fast that the clock had no time to go on.
    let (mut host, now) = (host(), Instant::now());
    host.listen(80);
    host.frame_in(now, &arp_from(arp::Op::Ask, THEM, THEIR_IP));
    all(&mut host, now);
    let from = |seq| Segment { window: 1000, ..Segment::empty(7777, 80, seq) };
    let ours = say(&mut host, now, Segment { syn: true, ..from(Seq(1000)) }).unwrap().0;
    say(&mut host, now, Segment { ack: Some(ours + 1), ..from(Seq(1001)) });
    let id = host.accept(80).unwrap();
    host.with(id, |c| c.write(&[7; 500]));
    host.forget(id);
    all(&mut host, now);
    let end = ours + 1 + 500 + 1;
    say(&mut host, now, Segment { ack: Some(end), fin: true, ..from(Seq(1001)) });
    let new = say(&mut host, now, Segment { syn: true, ..from(Seq(5000)) }).unwrap();
    assert!(
        new.2 && !new.0.before(end),
        "{:?} comes before {end:?}, so old bytes could look like new ones",
        new.0
    );
}
