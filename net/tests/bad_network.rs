//! Two programs that behave at random, and a network that's bad at random. Every byte must arrive once and in order, both
//! sides must be closed at the end, and nothing may be left.
//!
//!     BAD_NETWORK_SEEDS=100000 cargo test --release --test bad_network       BAD_NETWORK_FIRST=1234 begins with that seed

mod common;
#[path = "common/world.rs"]
mod world;

use common::Dice;
use net::connection::{Connection, Error, State};
use net::seq::Seq;
use net::wire::tcp::Segment;
use std::time::{Duration, Instant};
use world::{World, ends};

const MS: Duration = Duration::from_millis(1);

/// The byte that side `side` sends at this place.
fn byte(side: usize, at: usize) -> u8 {
    ((at * 31 + side * 77) >> 3) as u8 ^ (at >> 11) as u8
}

struct Program {
    side: usize,
    /// So many bytes in all, and at most so many at once
    total: usize,
    write_at_once: usize,
    read_at_once: usize,
    written: usize,
    read: usize,
    over: bool,
    /// It does nothing until then.
    writes_at: Instant,
    reads_at: Instant,
    /// It reads nothing before it has written everything.
    writes_first: bool,
    /// How often it takes a break, and how long at most
    breaks: f64,
    longest: usize,
    /// The time of all breaks so far
    paused: Duration,
    /// It breaks the connection off after so many bytes.
    aborts: Option<usize>,
}

impl Program {
    fn new(side: usize, dice: &mut Dice, now: Instant) -> Program {
        let size = |dice: &mut Dice, most: usize| {
            let bits = 1 + dice.below(most);
            1 + dice.below(1 << bits)
        };
        Program {
            side,
            // Some have much more than fits into the space of both sides.
            total: match dice.below(10) {
                0 => 0,
                1 => size(dice, 22),
                _ => size(dice, 18),
            },
            write_at_once: size(dice, 17),
            read_at_once: size(dice, 17),
            written: 0,
            read: 0,
            over: false,
            writes_at: now,
            reads_at: now,
            writes_first: false,
            breaks: if dice.chance(0.5) { 0.0 } else { 0.1 },
            longest: size(dice, 16),
            paused: Duration::ZERO,
            aborts: dice.chance(0.05).then(|| size(dice, 17)),
        }
    }

    fn step(&mut self, c: &mut Connection, now: Instant, dice: &mut Dice, seed: u64) {
        let paused = &mut self.paused;
        let mut pause = |dice: &mut Dice, longest| {
            let time = MS * dice.below(longest) as u32;
            *paused += time;
            now + time
        };
        if dice.chance(0.01) {
            c.set_nodelay(dice.chance(0.5));
        }
        if self.aborts.is_some_and(|n| self.written + self.read >= n) && c.error().is_none() {
            self.aborts = None;
            c.abort();
        }
        if now >= self.writes_at && self.written < self.total && c.can_write() {
            let count = (1 + dice.below(self.write_at_once)).min(self.total - self.written);
            let data: Vec<u8> = (0..count).map(|i| byte(self.side, self.written + i)).collect();
            self.written += c.write(&data).unwrap_or(0);
            if dice.chance(self.breaks) {
                self.writes_at = pause(dice, self.longest);
            }
        }
        if self.written == self.total && now >= self.writes_at {
            c.close();
        }
        if now >= self.reads_at && !self.over && (!self.writes_first || self.written == self.total) {
            let mut space = vec![0; 1 + dice.below(self.read_at_once)];
            match c.read(&mut space) {
                Ok(Some(0)) => self.over = true,
                Ok(Some(n)) => {
                    for (i, b) in space[..n].iter().enumerate() {
                        assert!(
                            *b == byte(1 - self.side, self.read + i),
                            "seed {seed}: byte {}",
                            self.read + i
                        );
                    }
                    self.read += n;
                }
                Ok(None) => {}
                Err(_) => self.over = true,
            }
            if dice.chance(self.breaks) {
                self.reads_at = pause(dice, self.longest);
            }
        }
    }
}

/// What became of it: closed by both, broken off on purpose, or given up
#[derive(PartialEq, Clone, Copy)]
enum End {
    Good,
    Aborted,
    GaveUp,
}

fn run(seed: u64) -> (End, usize, Duration) {
    let mut dice = Dice::new(seed);
    let now = Instant::now();
    let first = |dice: &mut Dice| {
        let before = dice.below(200_000) as u32;
        Seq(match dice.below(4) {
            0 => u32::MAX - before,
            1 => (1 << 31) - before,
            _ => dice.below(1 << 32) as u32,
        })
    };
    let (one, two) = (first(&mut dice), first(&mut dice));
    let mut a = Connection::connect(ends(1), one, now);
    let b = if dice.chance(0.1) {
        Connection::connect(ends(2), two, now) // both at once
    } else {
        let hello = a.next_segment(now).unwrap();
        // Sometimes from an old program, with other options
        let mut hello = Segment { data: &[], ..hello };
        if dice.chance(0.2) {
            hello.options.mss = Some(100 + dice.below(1400) as u16);
        }
        Connection::accept(ends(2), two, &hello, now)
    };
    let mut world = World::new(seed, a, b, now);
    let bad = |dice: &mut Dice, most: f64| {
        if dice.chance(0.5) { 0.0 } else { dice.below(1000) as f64 / 1000.0 * most }
    };
    world.lose = bad(&mut dice, 0.1);
    world.double = bad(&mut dice, 0.2);
    world.damage = bad(&mut dice, 0.05);
    let shortest = MS * dice.below(100) as u32 / 4;
    world.delay = shortest..shortest + MS * if dice.chance(0.5) { 0 } else { dice.below(50) as u32 };
    if dice.chance(0.3) {
        world.line = Some((20_000.0 + dice.below(5_000_000) as f64, MS * (20 + dice.below(300) as u32)));
    }
    world.batch = dice.chance(0.5);
    if world.batch {
        world.late = MS * dice.below(30) as u32;
    }
    world.every = Some(MS * (1 + dice.below(40) as u32));
    let mut programs = [0, 1].map(|side| Program::new(side, &mut dice, now));
    // A reset can get lost like everything else, and then the other side only notices when it sends something. In a real
    // host, it's told then that there's no such connection. Here, there's nobody who could say that.
    let perfect = world.lose == 0.0 && world.damage == 0.0 && world.line.is_none() && world.delay.is_empty();
    if !perfect {
        programs.iter_mut().for_each(|p| p.aborts = None);
    }
    // Both write more than fits into the space of both. One reads late, and the other one only after it has written
    // everything. By chance, that would almost never happen.
    if dice.chance(0.02) {
        programs[0].reads_at = now + MS * dice.below(100_000) as u32;
        programs[1].writes_first = true;
        for p in &mut programs {
            (p.total, p.breaks, p.aborts) = (p.total + (1 << 20), 0.0, None);
            (p.write_at_once, p.read_at_once) = (1 << 17, 1 << 17);
        }
        programs[0].paused = programs[0].reads_at - now;
    }
    // Not more than a thousand steps or so for everything, or it would take forever in every sense.
    let most = programs[0].total.max(programs[1].total);
    if most > 1 << 18 {
        // With 10% loss, the waiting time often doubles up to a minute, and megabytes would take hours.
        (world.lose, world.damage) = (world.lose / 5.0, world.damage / 5.0);
    }
    programs.iter_mut().for_each(|p| {
        p.write_at_once = p.write_at_once.max(most / 500);
        p.read_at_once = p.read_at_once.max(most / 500);
    });
    let aborts = programs.iter().any(|p| p.aborts.is_some());
    let breaks = !aborts && dice.chance(0.2);
    let (mut back_at, mut cuts) = (now, 0);
    // On a perfect line, nobody waits for anything but the programs: their breaks, and their few bytes at a time.
    let steps: usize = programs
        .iter()
        .map(|p| p.total / p.write_at_once + programs[1 - p.side].total / p.read_at_once)
        .sum();
    let quick = (perfect && !breaks && !aborts).then(|| {
        let round = (world.delay.end + world.late) * 2 + world.every.unwrap();
        Duration::from_secs(10) + round * (50 + 4 * steps as u32)
    });
    world.run(Duration::from_secs(20_000), |w| {
        // Somebody pulls the cable, and plugs it in again.
        if breaks && w.now >= back_at {
            w.cut = !w.cut && cuts < 2 && dice.chance(0.01);
            cuts += w.cut as usize;
            back_at = w.now + if w.cut { MS * dice.below(20_000) as u32 } else { Duration::ZERO };
        }
        for (program, side) in programs.iter_mut().zip(&mut w.sides) {
            program.step(side, w.now, &mut dice, seed);
        }
        if w.sides.iter().any(|s| s.error() == Some(Error::TimedOut)) {
            return true; // the other side can't know that. It has nothing to send, and waits
        }
        let limit =
            quick.map_or(Duration::from_secs(19_000), |q| q + programs[0].paused + programs[1].paused);
        if w.time() > limit {
            let mut text = format!("seed {seed} isn't done after {limit:?}:");
            for (p, c) in programs.iter().zip(&w.sides) {
                text += &format!(
                    "\n  {:?}, {:?}, wrote {} of {}, read {}, {} under way, next time {:?}",
                    c.state(),
                    c.error(),
                    p.written,
                    p.total,
                    p.read,
                    c.unconfirmed(),
                    c.next_time().map(|t| t - w.now)
                );
            }
            for (time, from, bytes) in w.sent.iter().rev().take(8).rev() {
                text += &format!(
                    "\n  {time:?} from {from}: {:?}",
                    Segment { data: &[], ..world::look(*from, bytes) }
                );
            }
            panic!("{text}");
        }
        programs.iter().all(|p| p.over)
            && w.sides.iter().all(|s| [State::TimeWait, State::Closed].contains(&s.state()))
    });
    let time = world.time();
    let errors = [world.sides[0].error(), world.sides[1].error()];
    let whole = programs[0].read == programs[1].total && programs[1].read == programs[0].total;
    let end = if errors.contains(&Some(Error::TimedOut)) {
        End::GaveUp
    } else if aborts && !whole || errors != [None; 2] {
        assert!(aborts, "seed {seed}: {errors:?} without a reason");
        End::Aborted
    } else {
        assert!(
            whole,
            "seed {seed}: {} of {}, {} of {}",
            programs[0].read, programs[1].total, programs[1].read, programs[0].total
        );
        End::Good
    };
    world.every = None;
    world.sides.iter_mut().for_each(Connection::desert);
    world.wait(Duration::from_secs(1000));
    for side in &world.sides {
        assert_eq!((side.state(), side.next_time()), (State::Closed, None), "seed {seed}: something is left");
    }
    (end, programs[0].read + programs[1].read, time)
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |n| n.parse().expect("a number"))
}

#[test]
fn bad_networks() {
    let (start, count) = (number("BAD_NETWORK_FIRST", 0), number("BAD_NETWORK_SEEDS", 500));
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let parts: Vec<_> = (0..threads)
        .map(|t| {
            std::thread::spawn(move || {
                let mut all = Vec::new();
                for seed in (start..start + count).filter(|s| s % threads == t) {
                    let result = std::panic::catch_unwind(|| run(seed));
                    all.push(result.unwrap_or_else(|_| panic!("seed {seed}")));
                }
                all
            })
        })
        .collect();
    let all: Vec<_> = parts.into_iter().flat_map(|p| p.join().unwrap()).collect();
    let of = |end| all.iter().filter(|r| r.0 == end).count();
    let (bytes, time) = (all.iter().map(|r| r.1).sum::<usize>(), all.iter().map(|r| r.2).sum::<Duration>());
    println!(
        "{count} networks from {start}: {} good ends, {} broken off, {} given up, {bytes} bytes in {} simulated hours",
        of(End::Good),
        of(End::Aborted),
        of(End::GaveUp),
        time.as_secs() / 3600
    );
    assert!(of(End::GaveUp) as u64 <= 1 + count / 1000, "with so little loss, giving up must be very rare");
}
