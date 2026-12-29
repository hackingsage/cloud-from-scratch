mod common;
#[path = "common/world.rs"]
mod world;

use net::connection::{Connection, State::*};
use net::seq::Seq;
use net::wire::tcp::Segment;
use std::time::{Duration, Instant};
use world::{World, ends, look};

const S: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);
const MSS: usize = 1460;

fn connected(delay: Duration) -> World<Connection> {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(100), now);
    let hello = a.next_segment(now).unwrap();
    let b = Connection::accept(ends(2), Seq(200), &hello, now + delay);
    let mut world = World::new(1, a, b, now);
    world.now += delay;
    world.delay = delay..delay;
    world.run(S, |w| w.sides.iter().all(|s| s.state() == Established));
    world.wait(delay); // the window arrives with the first confirmation
    world
}

/// Side 0 sends as fast as it may, and side 1 reads everything.
fn busy(world: &mut World<Connection>, time: Duration, mut look: impl FnMut(&World<Connection>)) -> usize {
    let (data, mut space, mut got) = (vec![7; 100_000], vec![0; 100_000], 0);
    let end = world.now + time;
    world.run(time + 100 * S, |w| {
        w.sides[0].write(&data).unwrap();
        while let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got += n;
        }
        look(w);
        w.now >= end
    });
    got
}

/// How many bytes side 0 has sent in each round trip.
fn per_round(world: &World<Connection>, from: Duration, round: Duration) -> Vec<usize> {
    let mut rounds = Vec::new();
    for (time, side, bytes) in &world.sent {
        if *side == 0 && *time >= from {
            let i = ((*time - from).as_micros() / round.as_micros()) as usize;
            rounds.resize(rounds.len().max(i + 1), 0);
            rounds[i] += look(0, bytes).data.len();
        }
    }
    rounds
}

#[test]
fn slow_start_doubles() {
    let mut world = connected(50 * MS);
    let from = world.time();
    busy(&mut world, 350 * MS, |_| {});
    let rounds = per_round(&world, from, 100 * MS);
    assert_eq!(rounds[0], 10 * MSS, "ten segments to begin with");
    for w in rounds.windows(2) {
        assert!((3 * w[0] / 2..=2 * w[0] + MSS).contains(&w[1]), "{rounds:?}");
    }
}

#[test]
fn halves_after_a_loss() {
    let mut world = connected(50 * MS);
    busy(&mut world, 330 * MS, |_| {});
    let before = world.sides[0].congestion_window();
    let mut left = 1;
    world.drop_if = Some(Box::new(move |from, b| {
        from == 0 && !look(0, b).data.is_empty() && std::mem::take(&mut left) == 1
    }));
    let mut windows = Vec::new();
    busy(&mut world, 700 * MS, |w| windows.push(w.sides[0].congestion_window()));
    let after = *windows.last().unwrap();
    assert!((before as f64 * 0.35..before as f64 * 1.4).contains(&(after as f64)), "{before} -> {after}");
    let lowest = *windows.iter().min().unwrap();
    assert!(lowest >= before / 3, "one loss is no reason to begin again: {before} -> {lowest}");
    // From then on it grows by one segment in each round trip.
    busy(&mut world, 1000 * MS, |_| {});
    let grown = world.sides[0].congestion_window() - after;
    assert!((6 * MSS..=13 * MSS).contains(&grown), "{grown}");
}

#[test]
fn several_losses_in_one_window() {
    let mut world = connected(20 * MS);
    busy(&mut world, 130 * MS, |_| {});
    let mut count = 0;
    world.drop_if = Some(Box::new(move |from, b| {
        count += (from == 0 && !look(0, b).data.is_empty()) as usize;
        from == 0 && [3, 7, 12].contains(&count)
    }));
    let mut lowest = usize::MAX;
    busy(&mut world, 600 * MS, |w| lowest = lowest.min(w.sides[0].congestion_window()));
    assert!(lowest > 2 * MSS, "the clock had to help: {lowest}");
}

#[test]
fn starts_over_after_a_timeout() {
    let mut world = connected(20 * MS);
    busy(&mut world, 130 * MS, |_| {});
    let before = world.sides[0].congestion_window();
    world.cut = true;
    world.wait(500 * MS);
    assert_eq!(world.sides[0].congestion_window(), MSS);
    world.cut = false;
    busy(&mut world, 3 * S, |_| {});
    assert!(world.sides[0].congestion_window() > before / 2);
}

#[test]
fn begins_again_after_a_pause() {
    let mut world = connected(20 * MS);
    let (data, mut space) = (vec![1; 200_000], vec![0; 200_000]);
    world.sides[0].write(&data).unwrap();
    world.run(5 * S, |w| {
        while w.sides[1].read(&mut space).unwrap().is_some() {}
        w.sides[0].unconfirmed() == 0
    });
    world.wait(10 * S); // who knows what the network looks like now
    let from = world.time();
    world.sides[0].write(&data).unwrap();
    world.wait(MS);
    assert_eq!(per_round(&world, from, S)[0], 10 * MSS);
}

#[test]
fn fills_a_slow_line() {
    // 1 MB per second, 20 ms each way, and a queue of 50 ms. It has to find that out by losing packets.
    let mut world = connected(20 * MS);
    world.line = Some((1e6, 50 * MS));
    let got = busy(&mut world, 20 * S, |_| {});
    assert!(got > 14_000_000, "only {got} of 20,000,000 bytes");
    let sent: usize = world.sent.iter().filter(|s| s.1 == 0).map(|s| look(0, &s.2).data.len()).sum();
    assert!(sent < got + got / 20 + 300_000, "{sent} bytes sent for {got}");
}

#[test]
fn one_confirmation_for_two() {
    let mut world = connected(5 * MS);
    busy(&mut world, S, |_| {});
    let count = |side| world.sent.iter().filter(|s| s.1 == side).count();
    let (data, confirmations) = (count(0), count(1));
    assert!(confirmations < data * 6 / 10, "{confirmations} for {data}");
}

/// How long a question of two writes takes until the answer is there.
fn question(nodelay: bool) -> Duration {
    let mut world = connected(5 * MS);
    world.sides[0].write(b"something first").unwrap(); // afterwards, they've told us about all of their space
    world.run(5 * S, |w| w.sides[1].read(&mut [0; 100]).unwrap().is_some());
    world.wait(S);
    world.sides[0].set_nodelay(nodelay);
    let before = world.now;
    world.sides[0].write(b"question, ").unwrap();
    world.wait(Duration::ZERO); // the first part leaves
    world.sides[0].write(b"second part").unwrap();
    let (mut got, mut space) = (0, [0; 100]);
    world.run(5 * S, |w| {
        if let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got += n;
            if got == 21 {
                w.sides[1].write(b"answer").unwrap();
            }
        }
        w.sides[0].read(&mut space).unwrap().is_some()
    });
    world.now - before
}

#[test]
fn two_good_ideas() {
    // We wait with the second part until the first one is confirmed. They wait with that for something to send along.
    assert_eq!(question(false), 40 * MS + 4 * 5 * MS);
    assert_eq!(question(true), 2 * 5 * MS);
}

#[test]
fn small_writes_travel_together() {
    let mut world = connected(20 * MS);
    let from = world.time();
    for _ in 0..500 {
        world.sides[0].write(b"tiny").unwrap();
        world.wait(MS / 10);
    }
    world.wait(S);
    let count =
        world.sent.iter().filter(|s| s.1 == 0 && s.0 >= from && !look(0, &s.2).data.is_empty()).count();
    assert!(count <= 4, "{count} segments for 2,000 bytes");
}

#[test]
fn a_little_out_of_order() {
    // One segment is overtaken by two others. That happens, and it's no loss: two equal confirmations mean nothing yet.
    let mut world = connected(20 * MS);
    busy(&mut world, 90 * MS, |_| {});
    let mut space = vec![0; 100_000];
    world.run(20 * S, |w| {
        while w.sides[1].read(&mut space).unwrap().is_some() {}
        w.sides[0].unconfirmed() == 0
    });
    world.wait(S / 2); // everything has arrived, also what they say about their space
    let window = world.sent.iter().rev().find(|s| s.1 == 1).map(|s| look(1, &s.2).window).unwrap();
    let (now, a) = (world.now, &mut world.sides[0]);
    let ack = Seq(101) + a.sent_so_far();
    a.write(&[1; 10 * MSS]).unwrap();
    while a.next_segment(now).is_some() {}
    let before = a.congestion_window();
    let same = Segment { ack: Some(ack), window, ..Segment::empty(1002, 1001, Seq(201)) };
    for equal in 1..=3 {
        a.arrived(now, &same);
        let again = a.next_segment(now).map(|s| s.seq);
        assert_eq!(
            (again, a.congestion_window() == before),
            if equal < 3 { (None, true) } else { (Some(ack), false) }
        );
    }
}
