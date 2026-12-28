//! Tasks that do things at random. Whatever happens, each must end, and be dropped exactly once.
//!
//!     RANDOM_SEEDS=100000 cargo test --release --test random      RANDOM_FIRST=1234 begins with that seed

mod common;

use common::within;
use runtime::net::Async;
use runtime::{Builder, Either, JoinError, channel, race, sleep, spawn, timeout, unblock, yield_now};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::task::Poll;
use std::time::Duration;

#[derive(Default)]
struct Counts {
    begun: AtomicUsize,
    dropped: AtomicUsize,
    panics: AtomicUsize,
    aborts: AtomicUsize,
    /// From now on, others may be gone at any moment.
    ending: AtomicBool,
}

impl Counts {
    fn check(&self, right: bool, what: &str) {
        assert!(right || self.ending.load(SeqCst), "{what}");
    }
}

/// Also those of tasks that nobody waits for.
static FAILURES: AtomicUsize = AtomicUsize::new(0);

struct Alive(Arc<Counts>);

impl Alive {
    fn new(counts: &Arc<Counts>) -> Alive {
        counts.begun.fetch_add(1, SeqCst);
        Alive(counts.clone())
    }
}

impl Drop for Alive {
    fn drop(&mut self) {
        self.0.dropped.fetch_add(1, SeqCst);
    }
}

/// xorshift, so that a seed always gives the same decisions.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Dice {
        Dice((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }
}

struct OnPurpose;

type Life = Pin<Box<dyn Future<Output = ()> + Send>>;

fn live(mut dice: Dice, depth: u32, counts: Arc<Counts>) -> Life {
    let alive = Alive::new(&counts);
    Box::pin(async move {
        let _alive = alive;
        for _ in 0..dice.below(6) {
            let short = Duration::from_micros(dice.below(100));
            match dice.below(if depth == 0 { 5 } else { 11 }) {
                0 => yield_now().await,
                1 => sleep(short).await,
                2 => {
                    let alive = Alive::new(&counts);
                    counts.check(unblock(move || drop(alive)).await.is_ok(), "blocking work was refused");
                }
                3 if dice.below(4) == 0 => {
                    counts.panics.fetch_add(1, SeqCst);
                    std::panic::panic_any(OnPurpose);
                }
                3 => (0..dice.below(300)).for_each(|_| std::hint::spin_loop()),
                4 => {
                    let _ = timeout(short, yield_now()).await;
                }
                5 => {
                    // Children, some of them aborted at some moment, some never waited for
                    let mut children = Vec::new();
                    for _ in 0..dice.below(5) {
                        let child = Dice::new(dice.below(u64::MAX));
                        children.push(spawn(live(child, depth - 1, counts.clone())));
                    }
                    for child in children {
                        match dice.below(4) {
                            0 => {
                                child.abort();
                                counts.aborts.fetch_add(1, SeqCst);
                                expected(child.await);
                            }
                            1 => drop(child),
                            _ => expected(child.await),
                        }
                    }
                }
                6 => {
                    // A conversation through channels with one place. If a wakeup is lost, both wait forever.
                    let (question, mut questions) = channel(1);
                    let (answer, mut answers) = channel(1);
                    let alive = Alive::new(&counts);
                    let other = spawn(async move {
                        let _alive = alive;
                        while let Some(n) = questions.recv().await {
                            if answer.send(n + 1).await.is_err() {
                                break;
                            }
                        }
                    });
                    for n in 0..dice.below(30) {
                        counts.check(question.send(n).await.is_ok(), "nobody listens");
                        counts.check(answers.recv().await == Some(n + 1), "a wrong answer");
                    }
                    drop(question);
                    counts.check(other.await.is_ok(), "the other one didn't end well");
                }
                7 => {
                    // Many senders, some of which give up while they wait in the line
                    let (sender, mut receiver) = channel(1 + dice.below(3) as usize);
                    let count = 1 + dice.below(8);
                    for i in 0..count {
                        let (sender, patience) = (sender.clone(), Duration::from_micros(dice.below(200)));
                        let alive = Alive::new(&counts);
                        spawn(async move {
                            let _alive = alive;
                            let _ = timeout(patience, sender.send(None)).await;
                            sender.send(Some(i)).await.ok(); // this one always arrives
                        });
                    }
                    drop(sender);
                    let mut arrived = 0;
                    while let Some(value) = receiver.recv().await {
                        arrived += value.is_some() as u64;
                    }
                    counts.check(arrived == count, "a value got lost");
                }
                8 => {
                    // Waits for many at once, more than a task may do in one turn
                    let count = dice.below(200) as usize;
                    let mut open: Vec<_> = (0..count)
                        .map(|i| {
                            let (sender, receiver) = channel(1);
                            let (time, alive) = (Duration::from_micros(dice.below(300)), Alive::new(&counts));
                            spawn(async move {
                                let _alive = alive;
                                sleep(time).await;
                                sender.send(i).await.ok();
                            });
                            receiver
                        })
                        .collect();
                    let mut values = 0;
                    std::future::poll_fn(|cx| {
                        open.retain_mut(|r| {
                            loop {
                                match r.poll_recv(cx) {
                                    Poll::Ready(Some(_)) => values += 1, // ask again, or nobody has our waker
                                    Poll::Ready(None) => return false,
                                    Poll::Pending => return true,
                                }
                            }
                        });
                        if open.is_empty() { Poll::Ready(()) } else { Poll::Pending }
                    })
                    .await;
                    counts.check(values == count, "a value got lost");
                }
                9 => {
                    // A conversation over a socket, which one side ends
                    let (a, b) = UnixStream::pair().unwrap();
                    let (a, b) = (Async::new(a).unwrap(), Async::new(b).unwrap());
                    let alive = Alive::new(&counts);
                    let echo = spawn(async move {
                        let _alive = alive;
                        let mut buffer = [0; 100];
                        while let Ok(n @ 1..) = b.read_with(|mut s| s.read(&mut buffer)).await {
                            if b.write_with(|mut s| s.write(&buffer[..n])).await.is_err() {
                                break;
                            }
                        }
                    });
                    for i in 0..dice.below(20) as u8 {
                        let sent = a.write_with(|mut s| s.write(&[i])).await;
                        let mut back = [0];
                        let got = a.read_with(|mut s| s.read(&mut back)).await;
                        counts.check(matches!((sent, got), (Ok(1), Ok(1))) && back == [i], "a wrong echo");
                    }
                    drop(a);
                    counts.check(echo.await.is_ok(), "the echo didn't end well");
                }
                _ => {
                    let child = Dice::new(dice.below(u64::MAX));
                    // The loser of a race is dropped wherever it is
                    let child = live(child, depth - 1, counts.clone());
                    if let Either::First(()) = race(sleep(short), child).await {
                        counts.aborts.fetch_add(1, SeqCst);
                    }
                }
            }
        }
    })
}

fn expected(result: Result<(), JoinError>) {
    if let Err(JoinError::Panicked(why)) = result
        && !why.is::<OnPurpose>()
    {
        std::panic::resume_unwind(why);
    }
}

fn number(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |n| n.parse().expect("a number"))
}

#[test]
fn random_lives() {
    // Panics on purpose would fill the screen.
    let print = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if !info.payload().is::<OnPurpose>() {
            FAILURES.fetch_add(1, SeqCst);
            print(info);
        }
    }));
    let (first, count) = (number("RANDOM_FIRST", 0), number("RANDOM_SEEDS", 200));
    let mut total = (0, 0, 0);
    for seed in first..first + count {
        let counts = Arc::new(Counts::default());
        std::thread::Builder::new()
            .name(format!("seed {seed}")) // `within` prints the name if it hangs
            .spawn({
                let counts = counts.clone();
                move || {
                    within(30, || {
                        let threads = 1 + seed as usize % 5;
                        Builder::new().threads(threads).block_on(async {
                            let lives: Vec<_> = (0..20)
                                .map(|i| spawn(live(Dice::new(seed * 1000 + i), 4, counts.clone())))
                                .collect();
                            if seed % 4 == 3 {
                                // Too early for most of them
                                sleep(Duration::from_micros(seed % 500)).await;
                            } else {
                                for life in lives {
                                    expected(life.await);
                                }
                            }
                            // Children that nobody has waited for may still be there.
                            counts.ending.store(true, SeqCst);
                        })
                    })
                }
            })
            .unwrap()
            .join()
            .unwrap_or_else(|_| panic!("seed {seed}"));
        assert_eq!(FAILURES.load(SeqCst), 0, "seed {seed}");
        let (begun, dropped) = (counts.begun.load(SeqCst), counts.dropped.load(SeqCst));
        assert_eq!(begun, dropped, "seed {seed}: not every task was dropped once");
        total = (total.0 + begun, total.1 + counts.panics.load(SeqCst), total.2 + counts.aborts.load(SeqCst));
    }
    println!("{count} seeds from {first}: {} lives, {} panics, {} aborted", total.0, total.1, total.2);
}
