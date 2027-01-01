mod common;
#[path = "common/world.rs"]
mod world;

use common::Dice;
use net::connection::{Connection, Error, State::*};
use net::seq::Seq;
use net::timing::Timing;
use std::time::{Duration, Instant};
use world::{World, ends, look};

const S: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

fn connected(delay: Duration) -> World<Connection> {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(100), now);
    let hello = a.next_segment(now).unwrap();
    let b = Connection::accept(ends(2), Seq(200), &hello, now + delay);
    let mut world = World::new(1, a, b, now);
    world.now += delay;
    world.delay = delay..delay;
    world.run(S, |w| w.sides.iter().all(|s| s.state() == Established));
    world
}

/// Side 0 sends this, and side 1 must get it.
fn send(world: &mut World<Connection>, data: &[u8], limit: Duration) {
    let (mut sent, mut got, mut space) = (0, Vec::<u8>::new(), vec![0; 50_000]);
    world.run(limit, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        while let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got.extend(&space[..n]);
        }
        got.len() >= data.len()
    });
    assert!(got == data);
}

#[test]
fn waiting_times_of_the_rfc() {
    let mut t = Timing::new();
    assert_eq!(t.wait(), S);
    t.measured(100 * MS); // average 100, spread 50: 100 + 4 * 50
    assert_eq!(t.wait(), 300 * MS);
    t.measured(100 * MS); // spread 37.5
    assert_eq!(t.wait(), 250 * MS);
    t.expired();
    t.expired();
    assert_eq!(t.wait(), 1000 * MS);
    t.measured(200 * MS); // spread 3/4 * 37.5 + 1/4 * 100 = 53.125, average 112.5
    assert_eq!(t.wait(), Duration::from_micros(325_000));
    for _ in 0..100 {
        t.measured(MS);
    }
    assert_eq!(t.wait(), 200 * MS, "never less, or a waiting confirmation would look like a loss");
    (0..50).for_each(|_| t.expired());
    assert_eq!(t.wait(), 60 * S);
}

#[test]
fn never_measures_what_was_sent_twice() {
    // The confirmation comes after 6 seconds, when the segment was sent several times already. For which of them is it?
    let mut world = connected(5 * MS);
    let before = world.sides[0].waiting_time();
    world.delay = 3 * S..3 * S;
    world.sides[0].write(b"hello").unwrap();
    world.wait(MS);
    world.run(20 * S, |w| w.sides[0].unconfirmed() == 0);
    assert!(world.sent.iter().filter(|(_, from, b)| *from == 0 && look(0, b).data == b"hello").count() > 1);
    // So it isn't measured. But we don't forget either that we've waited too short (the other half of Karn's algorithm).
    assert!(world.sides[0].waiting_time() > 2 * S);
    // Only a segment that was sent once can tell us more.
    world.delay = 5 * MS..5 * MS;
    world.sides[0].write(b"again").unwrap();
    world.wait(MS);
    world.run(20 * S, |w| w.sides[0].unconfirmed() == 0);
    assert_eq!(world.sides[0].waiting_time(), before);
}

#[test]
fn the_way_becomes_longer() {
    // Nothing gets lost. But each round trip takes longer now than we wait, so at first everything is sent twice.
    let mut world = connected(5 * MS);
    world.delay = 300 * MS..300 * MS;
    send(&mut world, &Dice::new(1).bytes(3_000_000), 60 * S);
    let bytes: usize = world.sent.iter().filter(|s| s.1 == 0).map(|(_, _, b)| look(0, b).data.len()).sum();
    assert!(bytes < 3_300_000, "{bytes} bytes sent for 3,000,000");
    assert!(world.sides[0].waiting_time() >= 600 * MS, "{:?}", world.sides[0].waiting_time());
}

#[test]
fn loss_after_gigabytes() {
    // More than half of all numbers without a loss. Then the next one must still be found without the clock.
    use net::wire::tcp::Segment;
    let world = connected(5 * MS);
    let (mut a, now) = (world.sides.into_iter().next().unwrap(), world.now);
    while a.next_segment(now).is_some() {}
    let answer = |ack| Segment { ack: Some(ack), window: 32_000, ..Segment::empty(1002, 1001, Seq(201)) };
    let data = vec![1; 256 * 1024];
    let (mut done, mut ack) = (0u64, Seq(101));
    while done < 2_300_000_000 {
        a.write(&data).unwrap();
        while let Some(s) = a.next_segment(now) {
            done += s.data.len() as u64;
            ack = s.seq + s.data.len();
        }
        a.arrived(now, &answer(ack));
    }
    a.write(&data).unwrap();
    while a.next_segment(now).is_some() {}
    (0..3).for_each(|_| a.arrived(now, &answer(ack)));
    assert_eq!(a.next_segment(now).map(|s| s.seq), Some(ack));
}

#[test]
fn one_lost_segment_costs_no_timeout() {
    for (lost, batch) in [(1, false), (5, false), (9, false), (1, true), (5, true)] {
        let mut world = connected(20 * MS);
        world.batch = batch;
        let mut count = 0;
        world.drop_if = Some(Box::new(move |from, bytes| {
            count += (from == 0 && !look(0, bytes).data.is_empty()) as usize;
            count == lost && from == 0
        }));
        send(&mut world, &Dice::new(1).bytes(100_000), 10 * S);
        // Three equal confirmations tell it sooner than any clock. So there was never a pause.
        let times: Vec<_> = world.sent.iter().filter(|s| s.1 == 0).map(|s| s.0).collect();
        let longest = times.windows(2).map(|t| t[1] - t[0]).max().unwrap();
        assert!(longest < 60 * MS, "a pause of {longest:?}");
    }
}

#[test]
fn last_segment_lost() {
    // Nothing comes after it, so there are no equal confirmations. Only the clock helps.
    let mut world = connected(20 * MS);
    let mut count = 0;
    world.drop_if = Some(Box::new(move |from, bytes| {
        count += (from == 0 && !look(0, bytes).data.is_empty()) as usize;
        count == 3 && from == 0
    }));
    send(&mut world, &Dice::new(1).bytes(3 * 1460), 2 * S);
}

#[test]
fn doubles_and_gives_up() {
    let mut world = connected(5 * MS);
    world.cut = true;
    world.sides[0].write(b"is anybody there?").unwrap();
    let before = world.time();
    world.run(1000 * S, |w| w.sides[0].state() == Closed);
    assert_eq!(world.sides[0].error(), Some(Error::TimedOut));
    assert_eq!(world.sides[0].write(b"x"), Err(Error::TimedOut));
    let times: Vec<_> =
        world.sent.iter().filter(|(t, from, _)| *from == 0 && *t >= before).map(|s| s.0 - before).collect();
    assert_eq!(times.len(), 11, "once, and ten more times");
    let waits: Vec<_> = times.windows(2).map(|t| t[1] - t[0]).collect();
    assert_eq!(waits[0], 200 * MS);
    waits.windows(2).for_each(|w| assert_eq!(w[1], (2 * w[0]).min(60 * S)));
    // 0.2 * (2^9 - 1) = 102.2 until the tenth, which waited for 60 instead of 102.4, and 60 more at the end
    let end = world.time() - before;
    assert!((150 * S..250 * S).contains(&end), "{end:?}");
}

#[test]
fn network_comes_back() {
    let mut world = connected(5 * MS);
    let data = Dice::new(1).bytes(200_000);
    world.sides[0].write(&data[..100_000]).unwrap();
    world.cut = true;
    world.wait(60 * S);
    world.cut = false;
    let (mut got, mut space, mut sent) = (0, vec![0; 50_000], 100_000);
    world.run(60 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        while let Some(n) = w.sides[1].read(&mut space).unwrap() {
            assert!(space[..n] == data[got..got + n]);
            got += n;
        }
        got == data.len()
    });
}

#[test]
fn lost_confirmations() {
    // Each confirmation covers everything before it. So half of them can get lost, and nothing has to be sent again.
    let mut world = connected(5 * MS);
    let mut count = 0;
    world.drop_if = Some(Box::new(move |from, _| {
        count += from;
        from == 1 && count % 2 == 0
    }));
    let data = Dice::new(1).bytes(500_000);
    send(&mut world, &data, 10 * S);
    let bytes: usize = world.sent.iter().filter(|s| s.1 == 0).map(|(_, _, b)| look(0, b).data.len()).sum();
    assert!(bytes < data.len() + 5000, "{bytes}");
}

// ---- What others have found in their TCP lately: smoltcp's changes 1219 and 1223 of October 2026 ----

#[test]
fn space_runs_out_while_data_is_lost() {
    // Two segments are under way. The first is confirmed, the second is lost, and there's no space left. Then there is.
    use net::wire::tcp::Segment;
    let mut world = connected(5 * MS);
    let mut now = world.now + S;
    let a = &mut world.sides[0];
    while a.next_segment(now).is_some() {}
    a.write(&[7; 2 * 1460]).unwrap();
    assert_eq!(
        std::iter::from_fn(|| a.next_segment(now).map(|s| s.data.len())).collect::<Vec<_>>(),
        [1460, 1460]
    );
    let answer =
        |window| Segment { ack: Some(Seq(101 + 1460)), window, ..Segment::empty(1002, 1001, Seq(201)) };
    a.arrived(now, &answer(0));
    // It asks for space, less and less often. Not with a new byte: then all our numbers would be too high for them.
    let mut times = Vec::new();
    for _ in 0..4 {
        assert!(a.next_segment(now).is_none());
        let next = a.next_time().expect("somebody must ask");
        assert!(next > now, "it would never sleep");
        times.push(next - now);
        now = next;
        let question = a.next_segment(now).unwrap();
        assert_eq!((question.seq, question.data.len()), (Seq(101 + 1460 - 1), 0));
        a.arrived(now, &answer(0));
    }
    assert!(times.windows(2).all(|t| t[1] == 2 * t[0]), "{times:?}");
    // At last: everything that isn't confirmed goes out at once.
    a.arrived(now, &answer(1000));
    assert_eq!(a.next_segment(now).unwrap().data.len(), 1460);
}

#[test]
fn goodbye_into_a_full_window() {
    // Their last bytes fill our space exactly, and then comes their goodbye. It takes a number, but no space.
    let mut world = connected(5 * MS);
    let data = Dice::new(1).bytes(256 * 1024);
    let mut sent = 0;
    world.run(10 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        sent == data.len()
    });
    world.sides[0].close();
    world.wait(20 * S);
    let (mut got, mut space, mut over) = (0, vec![0; 100_000], false);
    world.run(100 * S, |w| {
        while let Ok(Some(n)) = w.sides[1].read(&mut space) {
            assert!(space[..n] == data[got..got + n]);
            got += n;
            if n == 0 {
                over = true;
                break;
            }
        }
        over
    });
    assert_eq!(got, data.len());
}
