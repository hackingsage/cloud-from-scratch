mod common;
#[path = "common/world.rs"]
mod world;

use net::connection::{Connection, Error, State, State::*};
use net::seq::Seq;
use net::wire::tcp::Segment;
use std::collections::HashSet;
use std::time::{Duration, Instant};
use world::{World, ends, look};

const S: Duration = Duration::from_secs(1);
const LONG: Duration = Duration::from_secs(1000);

/// Side 0 connects, and side 1 becomes a connection with the first hello, as behind a listener.
fn opened(first: [u32; 2]) -> World<Connection> {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(first[0]), now);
    let hello = a.next_segment(now).unwrap();
    assert!(hello.syn && hello.ack.is_none());
    let b = Connection::accept(ends(2), Seq(first[1]), &hello, now);
    World::new(1, a, b, now)
}

fn connected() -> World<Connection> {
    let mut world = opened([100, 5000]);
    world.run(S, |w| states(w) == [Established; 2]);
    world
}

fn states(w: &World<Connection>) -> [State; 2] {
    [w.sides[0].state(), w.sides[1].state()]
}

fn flags(from: usize, bytes: &[u8]) -> String {
    let s = look(from, bytes);
    let names = [
        (s.syn, "SYN "),
        (s.fin, "FIN "),
        (s.rst, "RST "),
        (s.ack.is_some(), "ACK "),
        (!s.data.is_empty(), "data "),
    ];
    names.iter().filter(|n| n.0).map(|n| n.1).collect::<String>().trim().to_string()
}

#[test]
fn hello() {
    let mut world = opened([u32::MAX, 5000]);
    world.run(S, |w| states(w) == [Established; 2]);
    let all: Vec<_> = world.sent.iter().map(|(_, from, b)| (*from, flags(*from, b))).collect();
    assert_eq!(all, [(1, "SYN ACK".into()), (0, "ACK".into())]);
    let back = look(1, &world.sent[0].2);
    assert_eq!((back.ack, back.options.mss, back.options.scale), (Some(Seq(0)), Some(1460), Some(3)));
}

#[test]
fn without_scaling() {
    // An old program that knows no options: 536 bytes for each segment, and windows as they are.
    let now = Instant::now();
    let hello = Segment { syn: true, window: 1000, ..Segment::empty(1001, 1002, Seq(1)) };
    let mut b = Connection::accept(ends(2), Seq(5), &hello, now);
    assert_eq!(b.next_segment(now).unwrap().options.scale, None);
    b.arrived(now, &Segment { ack: Some(Seq(6)), window: 2000, ..Segment::empty(1001, 1002, Seq(2)) });
    b.write(&[7; 5000]).unwrap();
    let lengths: Vec<_> = std::iter::from_fn(|| b.next_segment(now).map(|s| s.data.len())).collect();
    assert_eq!(lengths, [536, 536, 536], "a fourth one would only be partly in the window");
}

#[test]
fn both_say_hello_at_once() {
    let now = Instant::now();
    let (a, b) = (Connection::connect(ends(1), Seq(10), now), Connection::connect(ends(2), Seq(20), now));
    let mut world = World::new(1, a, b, now);
    world.run(S, |w| states(w) == [Established; 2]);
    world.sides[0].write(b"hi").unwrap();
    let mut got = [0; 9];
    world.run(S, |w| w.sides[1].read(&mut got) == Ok(Some(2)));
}

#[test]
fn refused() {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(10), now);
    a.next_segment(now).unwrap();
    // Somebody who can't have seen our hello isn't believed.
    a.arrived(now, &Segment { rst: true, ack: Some(Seq(99)), ..Segment::empty(1002, 1001, Seq(0)) });
    a.arrived(now, &Segment { rst: true, ..Segment::empty(1002, 1001, Seq(0)) });
    assert_eq!(a.state(), SynSent);
    a.arrived(now, &Segment { rst: true, ack: Some(Seq(11)), ..Segment::empty(1002, 1001, Seq(0)) });
    assert_eq!((a.state(), a.error()), (Closed, Some(Error::Refused)));
    assert_eq!(a.read(&mut [0; 5]), Err(Error::Refused));
    assert!(a.next_segment(now).is_none() && a.next_time().is_none());
}

#[test]
fn lost_hello() {
    for lost in 0..3 {
        let now = Instant::now();
        let mut a = Connection::connect(ends(1), Seq(100), now);
        if lost > 0 {
            a = opened([100, 5000]).sides.into_iter().next().unwrap();
        }
        if lost == 0 {
            // The first one: nobody has heard of us yet.
            a.next_segment(now).unwrap();
            assert!(a.next_segment(now).is_none());
            let later = a.next_time().unwrap();
            assert_eq!(later - now, S, "nothing was measured yet");
            assert!(a.next_segment(later).unwrap().syn);
            continue;
        }
        let mut world = opened([100, 5000]);
        let mut left = 1;
        let from = 2 - lost; // the second one comes from side 1, the third from side 0
        world.drop_if = Some(Box::new(move |f, _| f == from && std::mem::take(&mut left) == 1));
        world.run(5 * S, |w| states(w) == [Established; 2]);
        assert!(world.time() >= S);
    }
}

#[test]
fn nobody_there() {
    let now = Instant::now();
    let a = Connection::connect(ends(1), Seq(100), now);
    let b = Connection::connect(ends(2), Seq(100), now);
    let mut world = World::new(1, a, b, now);
    world.cut = true;
    world.run(LONG, |w| states(w) == [Closed; 2]);
    assert_eq!(world.sides[0].error(), Some(Error::TimedOut));
    assert_eq!(
        world.time(),
        123 * S,
        "1 + 2 + 4 + 8 + 16 + 32, and 60 at the end, because nothing waits longer"
    );
}

/// All states that both sides go through until both are closed.
fn until_closed(world: &mut World<Connection>, seen: &mut HashSet<State>) {
    world.run(LONG, |w| {
        seen.extend(states(w));
        states(w) == [Closed; 2]
    });
    assert_eq!([world.sides[0].error(), world.sides[1].error()], [None; 2]);
}

#[test]
fn every_state_is_reached() {
    let mut seen = HashSet::new();
    let mut world = opened([1, 2]);
    seen.extend(states(&world));
    world.run(S, |w| states(w) == [Established; 2]);
    // One after the other
    for first in [0, 1] {
        let mut world = connected();
        world.sides[first].close();
        world.run(S, |w| {
            seen.extend(states(w));
            w.sides[1 - first].state() == CloseWait && w.sides[first].state() == FinWait2
        });
        assert_eq!(world.sides[1 - first].read(&mut [0; 5]), Ok(Some(0)));
        world.sides[1 - first].close();
        let before = world.time();
        until_closed(&mut world, &mut seen);
        assert!(world.time() - before >= 60 * S, "whoever says goodbye first waits for a minute");
    }
    // Both at once
    let mut world = connected();
    world.sides.iter_mut().for_each(Connection::close);
    until_closed(&mut world, &mut seen);
    let all = [
        SynSent,
        SynReceived,
        Established,
        FinWait1,
        FinWait2,
        CloseWait,
        Closing,
        LastAck,
        TimeWait,
        Closed,
    ];
    assert_eq!(all.iter().filter(|s| !seen.contains(s)).collect::<Vec<_>>(), [] as [&State; 0]);
}

#[test]
fn lost_goodbye() {
    for from in [0, 1] {
        for number in 0..2 {
            let mut world = connected();
            world.sides[0].close();
            let mut count = 0;
            world.drop_if = Some(Box::new(move |f, _| {
                count += (f == from) as usize;
                f == from && count == number + 1
            }));
            world.run(5 * S, |w| w.sides[1].state() == CloseWait);
            world.sides[1].close();
            until_closed(&mut world, &mut HashSet::new());
        }
    }
}

#[test]
fn half_closed() {
    let mut world = connected();
    world.sides[0].write(b"question").unwrap();
    world.sides[0].close();
    assert_eq!(world.sides[0].write(b"more"), Err(Error::Closed));
    let mut got = [0; 100];
    world.run(S, |w| w.sides[1].read(&mut got) == Ok(Some(8)));
    world.run(S, |w| w.sides[1].read(&mut got) == Ok(Some(0)));
    world.wait(1000 * S); // the other direction may stay open for as long as it likes
    world.sides[1].write(b"a late answer").unwrap();
    world.sides[1].close();
    world.run(S, |w| w.sides[0].read(&mut got) == Ok(Some(13)));
    world.run(S, |w| w.sides[0].read(&mut got) == Ok(Some(0)));
}

#[test]
fn forged_reset() {
    let mut world = connected();
    let now = world.now;
    let expected = Seq(5001);
    let reset = |seq| Segment { rst: true, ..Segment::empty(1002, 1001, seq) };
    let a = &mut world.sides[0];
    // Far away: ignored without a word
    a.arrived(now, &reset(expected + (1 << 30)));
    assert!(a.next_segment(now).is_none());
    // Somewhere in the window: somebody may be guessing. The real one will answer with the exact number.
    a.arrived(now, &reset(expected + 1000));
    assert_eq!(a.state(), Established);
    let answer = a.next_segment(now).unwrap();
    assert_eq!((answer.ack, answer.rst, answer.length()), (Some(expected), false, 0));
    // The same for a hello in the middle
    a.arrived(now + S, &Segment { syn: true, ..Segment::empty(1002, 1001, expected) });
    assert_eq!(a.state(), Established);
    assert!(!a.next_segment(now + S).unwrap().rst);
    a.arrived(now, &reset(expected));
    assert_eq!((a.state(), a.error()), (Closed, Some(Error::Reset)));
    assert_eq!(a.write(b"x"), Err(Error::Reset));
}

#[test]
fn abort_tells_the_other_side() {
    let mut world = connected();
    world.sides[0].abort();
    world.run(S, |w| w.sides[1].state() == Closed);
    assert_eq!(world.sides[1].error(), Some(Error::Reset));
}

#[test]
fn old_segment_from_before() {
    // A segment of an earlier connection arrives. It isn't data, whatever it says.
    let mut world = connected();
    let now = world.now;
    for seq in [Seq(4000), Seq(5001) + (1 << 20), Seq(5001) + (1 << 31)] {
        world.sides[0]
            .arrived(now, &Segment { ack: Some(Seq(101)), data: b"old", ..Segment::empty(1002, 1001, seq) });
        assert_eq!(world.sides[0].read(&mut [0; 10]), Ok(None));
        assert_eq!(world.sides[0].next_segment(now).unwrap().ack, Some(Seq(5001)));
    }
    // A confirmation for something that we've never sent
    let wrong =
        Segment { ack: Some(Seq(5000)), data: b"xyz", window: 9, ..Segment::empty(1002, 1001, Seq(5001)) };
    world.sides[0].arrived(now, &wrong);
    assert_eq!(world.sides[0].read(&mut [0; 10]), Ok(None));
}

#[test]
fn deserted_after_goodbye() {
    // We've said goodbye and still listen, and then the program goes away. The other side never says goodbye.
    let mut world = connected();
    world.sides[0].close();
    world.run(S, |w| w.sides[0].state() == FinWait2);
    world.wait(500 * S);
    assert_eq!(world.sides[0].state(), FinWait2, "somebody is still there to read");
    world.sides[0].desert();
    world.wait(61 * S);
    assert_eq!(world.sides[0].state(), Closed);
}

#[test]
fn deserted_and_no_space() {
    // Nobody is left on our side, and the other one never reads. That mustn't last forever.
    let mut world = connected();
    world.sides[0].write(&[1; 200_000]).unwrap();
    world.wait(10 * S);
    world.sides[0].desert();
    world.wait(1000 * S);
    assert_eq!(world.sides[0].state(), Closed);
}

#[test]
fn a_slow_reader_loses_nothing() {
    // Everything is over, only the program hasn't read it yet. That may take longer than any waiting time.
    for closes_first in [0, 1] {
        let mut world = connected();
        world.sides[1].write(b"important").unwrap();
        world.sides[closes_first].close();
        world.wait(S);
        world.sides[1 - closes_first].close();
        world.wait(200 * S);
        assert_eq!(states(&world), [Closed; 2]);
        let mut space = [0; 20];
        assert_eq!(world.sides[0].read(&mut space), Ok(Some(9)));
        assert_eq!(world.sides[0].read(&mut space), Ok(Some(0)));
    }
}

#[test]
fn closes_before_the_hello_is_over() {
    let mut world = opened([100, 5000]);
    world.sides[0].write(b"short and quick").unwrap();
    world.sides[0].close();
    let mut space = [0; 20];
    world.run(S, |w| w.sides[1].read(&mut space) == Ok(Some(15)));
    world.run(S, |w| w.sides[1].read(&mut space) == Ok(Some(0)));
}
