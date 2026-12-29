//! Writes the congestion window over time as a table, for the book:  cargo test --release --test curve -- --ignored --nocapture
mod common;
#[path = "common/world.rs"]
mod world;

use net::connection::{Connection, State};
use net::seq::Seq;
use std::time::{Duration, Instant};
use world::{World, ends};

#[test]
#[ignore = "only prints"]
fn curve() {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(1), now);
    let b = Connection::accept(ends(2), Seq(1), &a.next_segment(now).unwrap(), now);
    let mut world = World::new(1, a, b, now);
    world.delay = Duration::from_millis(20)..Duration::from_millis(20);
    // One megabyte per second, and a queue of 50 milliseconds in front of it
    world.line = Some((1e6, Duration::from_millis(50)));
    let (data, mut space, mut next) = (vec![0; 100_000], vec![0; 100_000], Duration::ZERO);
    world.run(Duration::from_secs(100), |w| {
        if w.sides[0].state() == State::Established {
            w.sides[0].write(&data).unwrap();
        }
        while let Ok(Some(_)) = w.sides[1].read(&mut space) {}
        if w.time() >= next {
            println!(
                "{:6.1} s {:7} {}",
                next.as_secs_f64(),
                w.sides[0].congestion_window(),
                "#".repeat(w.sides[0].congestion_window() / 3000)
            );
            next += Duration::from_millis(100);
        }
        w.time() > Duration::from_secs(8)
    });
}
