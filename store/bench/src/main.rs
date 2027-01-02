//! store-bench ours|simple|redb|sqlite save|order|random|fill|open FOLDER
//!
//! Prints lines such as `save, 1 thread: 1834.2`. Everything that's read is also checked.

mod engines;

use engines::{Change, Engine, open};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

const COUNT: u64 = 200_000;
const TIME: Duration = Duration::from_secs(3);

/// A number that looks like any other, but each `n` has its own. So nothing is ever loaded twice.
fn mixed(n: u64) -> u64 {
    let n = (n ^ n >> 31).wrapping_mul(0x7FB5_D329_728E_A185);
    (n ^ n >> 27).wrapping_mul(0x81DA_DEF4_BC2D_D44D) ^ n
}

/// 16 bytes
fn key(n: u64) -> Vec<u8> {
    [n.to_be_bytes(), n.to_be_bytes()].concat()
}

/// 100 bytes that belong to the key
fn value(key: &[u8]) -> Vec<u8> {
    key.iter().cycle().take(100).copied().collect()
}

fn change(n: u64) -> Change {
    let key = key(n);
    let value = value(&key);
    (key, value)
}

/// Some virtual disks now and then lose the message that something is done, and Linux only looks for itself after 30 seconds.
/// That has nothing to do with the store. So whatever takes longer than this is left out, with its time.
const LOST: Duration = Duration::from_secs(1);

/// When did somebody wait for that? From when to when
static WAITS: Mutex<Vec<(Instant, Instant)>> = Mutex::new(Vec::new());

/// One change, or several in one commit. `false`: it doesn't count.
fn write(engine: &dyn Engine, changes: &[Change]) -> bool {
    let begin = Instant::now();
    engine.write(changes);
    let normal = begin.elapsed() < LOST;
    if !normal {
        WAITS.lock().unwrap().push((begin, Instant::now()));
    }
    normal
}

/// The time since then, without the lost one. Several threads may have waited at the same moment.
fn time_since(begin: Instant) -> f64 {
    let mut waits: Vec<_> = WAITS.lock().unwrap().drain(..).collect();
    waits.sort();
    let (mut lost, mut until) = (Duration::ZERO, begin);
    for (from, to) in waits {
        lost += to.saturating_duration_since(from.max(until));
        until = until.max(to);
    }
    if !lost.is_zero() {
        eprintln!("left out: {:.0} s", lost.as_secs_f64());
    }
    (begin.elapsed() - lost).as_secs_f64()
}

/// How often per second can this be done by so many threads? `f` says whether it counts.
fn per_second(threads: u64, f: impl Fn(u64, u64) -> bool + Sync) -> f64 {
    let (over, count) = (AtomicBool::new(false), AtomicU64::new(0));
    let begin = Instant::now();
    thread::scope(|s| {
        for t in 0..threads {
            let (f, over, count) = (&f, &over, &count);
            s.spawn(move || {
                let mut n = 0;
                while !over.load(Relaxed) {
                    count.fetch_add(f(t, n) as u64, Relaxed);
                    n += 1;
                }
            });
        }
        thread::sleep(TIME);
        over.store(true, Relaxed);
    });
    count.load(Relaxed) as f64 / time_since(begin)
}

fn read_some(engine: &dyn Engine, t: u64, n: u64) -> bool {
    // A hundred at once, so that beginning a transaction doesn't matter much
    let keys: Vec<_> = (0..100).map(|i| key(mixed(mixed(t << 40 | n << 8 | i) % COUNT))).collect();
    let mut at = 0;
    engine.read(&keys, &mut |v| {
        assert!(v.is_some_and(|v| v.len() == 100 && v[..16] == keys[at]));
        at += 1;
    });
    assert_eq!(at, 100);
    true
}

fn load(engine: &dyn Engine, number: impl Fn(u64) -> u64) -> f64 {
    let (begin, mut count) = (Instant::now(), 0);
    for block in 0..COUNT / 1000 {
        let changes: Vec<_> = (block * 1000..(block + 1) * 1000).map(|n| change(number(n))).collect();
        count += 1000 * write(engine, &changes) as u64;
    }
    count as f64 / time_since(begin)
}

fn size(folder: &Path) -> f64 {
    let all = std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().metadata().unwrap().len());
    all.sum::<u64>() as f64 / (1 << 20) as f64
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [name, work, folder] = &args[..] else { panic!("store-bench ENGINE WORK FOLDER") };
    let folder = Path::new(folder);
    match &work[..] {
        "save" => {
            let engine = open(name, folder);
            for threads in [1, 16] {
                let speed = per_second(threads, |t, n| write(&*engine, &[change(mixed(t << 40 | n))]));
                println!("save, {threads} threads: {speed:.1}");
            }
        }
        "order" => {
            println!("load in order: {:.1}", load(&*open(name, folder), |n| n));
            println!("MiB, loaded in order: {:.1}", size(folder));
        }
        "random" => {
            let engine = open(name, folder);
            println!("load at random: {:.1}", load(&*engine, mixed));
            println!("MiB, loaded at random: {:.1}", size(folder));
            println!("read, 1 threads: {:.1}", 100.0 * per_second(1, |t, n| read_some(&*engine, t, n)));
            println!("read, 4 threads: {:.1}", 100.0 * per_second(4, |t, n| read_some(&*engine, t, n)));
            let begin = Instant::now();
            let mut before = Vec::new();
            let count = engine.walk(&mut |k, v| {
                assert!(k > &before[..] && v.len() == 100 && v[..16] == *k);
                before = k.to_vec();
            });
            assert_eq!(count, COUNT);
            println!("walk: {:.1}", COUNT as f64 / begin.elapsed().as_secs_f64());
            let over = AtomicBool::new(false);
            let (reads, writes) = thread::scope(|s| {
                let writer = s.spawn(|| {
                    let (begin, mut count, mut n) = (Instant::now(), 0, 0);
                    while !over.load(Relaxed) {
                        count += write(&*engine, &[change(mixed(n % COUNT))]) as u64; // the same that's there already
                        n += 1;
                    }
                    count as f64 / time_since(begin)
                });
                let begin = Instant::now();
                let count = AtomicU64::new(0);
                thread::scope(|s| {
                    for t in 0..4 {
                        let (engine, count) = (&engine, &count);
                        s.spawn(move || {
                            let mut n = 0;
                            while begin.elapsed() < TIME {
                                count.fetch_add(read_some(&**engine, t, n) as u64, Relaxed);
                                n += 1;
                            }
                        });
                    }
                });
                over.store(true, Relaxed);
                (count.load(Relaxed) as f64 / TIME.as_secs_f64(), writer.join().unwrap())
            });
            println!("read, 4 threads next to a writer: {:.1}", 100.0 * reads);
            println!("save, 1 thread next to 4 readers: {writes:.1}");
        }
        // Fills it, and dies without closing anything.
        "fill" if name == "simple" => {
            // By hand, because saving so often takes minutes. The format is written down in `simple.rs`.
            let mut all = Vec::new();
            for n in 0..COUNT {
                let (key, value) = change(mixed(n));
                let rest = [&16u32.to_le_bytes()[..], &100u32.to_le_bytes(), &key, &value].concat();
                all.extend(store::crc::crc32c(0, &rest).to_le_bytes());
                all.extend(rest);
            }
            std::fs::write(folder.join("simple"), all).unwrap();
        }
        "fill" => {
            let engine = open(name, folder);
            load(&*engine, mixed);
            (0..500).for_each(|n| engine.write(&[change(mixed(n))]));
            std::process::abort();
        }
        "open" => {
            let begin = Instant::now();
            let engine = open(name, folder);
            read_some(&*engine, 0, 0);
            println!("open after a crash, milliseconds: {:.2}", begin.elapsed().as_secs_f64() * 1000.0);
        }
        _ => panic!("save, order, random, fill or open"),
    }
}
