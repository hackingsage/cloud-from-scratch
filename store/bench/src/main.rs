//! store-bench ours|simple|redb|sqlite save|load|fill|open FOLDER
//!
//! Prints lines such as `save, 1 thread: 1834.2`. Everything that's read is also checked.

mod engines;

use engines::{Change, Engine, open};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::thread;
use std::time::{Duration, Instant};

const COUNT: u64 = 1_000_000;
const TIME: Duration = Duration::from_secs(5);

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

/// How often per second can this be done by so many threads?
fn per_second(threads: u64, time: Duration, f: impl Fn(u64, u64) + Sync) -> f64 {
    let (over, count) = (AtomicBool::new(false), AtomicU64::new(0));
    let begin = Instant::now();
    thread::scope(|s| {
        for t in 0..threads {
            let (f, over, count) = (&f, &over, &count);
            s.spawn(move || {
                let mut n = 0;
                while !over.load(Relaxed) {
                    f(t, n);
                    n += 1;
                }
                count.fetch_add(n, Relaxed);
            });
        }
        thread::sleep(time);
        over.store(true, Relaxed);
    });
    count.load(Relaxed) as f64 / begin.elapsed().as_secs_f64()
}

fn read_some(engine: &dyn Engine, t: u64, n: u64) {
    // A hundred at once, so that beginning a transaction doesn't matter much
    let keys: Vec<_> = (0..100).map(|i| key(mixed(mixed(t << 40 | n << 8 | i) % COUNT))).collect();
    let mut at = 0;
    engine.read(&keys, &mut |v| {
        assert!(v.is_some_and(|v| v.len() == 100 && v[..16] == keys[at]));
        at += 1;
    });
    assert_eq!(at, 100);
}

fn load(engine: &dyn Engine, number: impl Fn(u64) -> u64) -> f64 {
    let begin = Instant::now();
    for block in 0..COUNT / 1000 {
        let changes: Vec<_> = (block * 1000..(block + 1) * 1000).map(|n| change(number(n))).collect();
        engine.write(&changes);
    }
    COUNT as f64 / begin.elapsed().as_secs_f64()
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
                let speed = per_second(threads, TIME, |t, n| engine.write(&[change(mixed(t << 40 | n))]));
                println!("save, {threads} threads: {speed:.1}");
            }
        }
        "load" => {
            let in_order = folder.join("in_order");
            std::fs::create_dir(&in_order).unwrap();
            println!("load in order: {:.1}", load(&*open(name, &in_order), |n| n));
            println!("MiB, loaded in order: {:.1}", size(&in_order));
            let random = folder.join("random");
            std::fs::create_dir(&random).unwrap();
            let engine = open(name, &random);
            println!("load at random: {:.1}", load(&*engine, mixed));
            println!("MiB, loaded at random: {:.1}", size(&random));
            println!("read, 1 threads: {:.1}", 100.0 * per_second(1, TIME, |t, n| read_some(&*engine, t, n)));
            println!("read, 4 threads: {:.1}", 100.0 * per_second(4, TIME, |t, n| read_some(&*engine, t, n)));
            let begin = Instant::now();
            let mut before = Vec::new();
            let count = engine.walk(&mut |k, v| {
                assert!(k > &before[..] && v.len() == 100 && v[..16] == *k);
                before = k.to_vec();
            });
            assert_eq!(count, COUNT);
            println!("walk: {:.1}", COUNT as f64 / begin.elapsed().as_secs_f64());
            let writes = AtomicU64::new(0);
            let reads = per_second(5, TIME, |t, n| {
                if t == 4 {
                    engine.write(&[change(mixed(n))]); // the same that's there already
                    writes.fetch_add(1, Relaxed);
                } else {
                    read_some(&*engine, t, n);
                }
            });
            let writes = writes.load(Relaxed) as f64 / TIME.as_secs_f64();
            println!("read, 4 threads next to a writer: {:.1}", 100.0 * (reads - writes));
            println!("save, 1 thread next to 4 readers: {writes:.1}");
        }
        // Fills it, and dies without closing anything.
        "fill" if name == "simple" => {
            // By hand, because saving a million times takes ten minutes. The format is written down in `simple.rs`.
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
        _ => panic!("save, load, fill or open"),
    }
}
