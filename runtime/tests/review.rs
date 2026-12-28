//! What an independent review found. Each of these failed before.

mod common;

use common::{alone, processor_time, within};
use runtime::net::{TcpListener, TcpStream};
use runtime::{Builder, block_on, channel, sleep, sleep_until, spawn, timeout, unblock};
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);

/// The first of many that's ready.
async fn first<F: Future + Unpin>(mut all: Vec<F>) -> F::Output {
    poll_fn(|cx| {
        let mut ready = all.iter_mut().map(|f| Pin::new(f).poll(cx)).filter(Poll::is_ready);
        ready.next().unwrap_or(Poll::Pending)
    })
    .await
}

#[test]
fn waits_for_many() {
    // More than a task may do in one turn. Waiting isn't doing.
    alone("waits_for_many", || {
        block_on(async {
            let (senders, receivers): (Vec<_>, Vec<_>) = (0..500).map(|_| channel(1)).unzip();
            let waiting =
                receivers.into_iter().map(|mut r| Box::pin(async move { r.recv().await })).collect();
            let got = spawn(first(waiting));

            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut pairs = Vec::new();
            for _ in 0..200 {
                let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
                pairs.push((Arc::new(client), listener.accept().await.unwrap().0));
            }
            let reads = pairs.iter().map(|(client, _)| {
                let client = client.clone();
                Box::pin(async move { client.read(&mut [0; 10]).await.unwrap() })
            });
            let read = spawn(first(reads.collect()));

            sleep(100 * MS).await;
            let before = processor_time();
            sleep(500 * MS).await;
            let used = processor_time() - before;
            assert!(used < 10 * MS, "{used:?} for waiting");
            senders[499].send(7).await.unwrap();
            assert_eq!(got.await.unwrap(), Some(7));
            pairs[199].1.write_all(b"abc").await.unwrap();
            assert_eq!(read.await.unwrap(), 3);
        })
    });
}

/// The smallest thing that can run a future, as `pollster` and others do.
fn foreign<F: Future>(future: F) -> F::Output {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut future = std::pin::pin!(future);
    loop {
        match future.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(result) => return result,
            Poll::Pending => thread::park(),
        }
    }
}

#[test]
fn channels_work_everywhere() {
    within(10, || {
        block_on(async {
            let (sender, mut receiver) = channel(10);
            let other = thread::spawn(move || foreign(async { while receiver.recv().await.is_some() {} }));
            for i in 0..1000 {
                sender.send(i).await.unwrap();
            }
            drop(sender);
            other.join().unwrap();
        });
        runtime::simple::block_on(async {
            let (sender, mut receiver) = channel(1);
            for i in 0..1000 {
                sender.send(i).await.unwrap();
                assert_eq!(receiver.recv().await, Some(i));
            }
        });
        // Also on a thread that had a runtime before
        foreign(async {
            let (sender, mut receiver) = channel(1);
            for i in 0..1000 {
                sender.send(i).await.unwrap();
                assert_eq!(receiver.recv().await, Some(i));
            }
        });
    });
}

struct Angry;
impl Wake for Angry {
    fn wake(self: Arc<Self>) {
        panic!("a waker panics on purpose");
    }
}

#[test]
fn a_waker_that_panics() {
    within(20, || {
        for threads in [1, 4] {
            for _ in 0..5 {
                Builder::new().threads(threads).block_on(async {
                    let angry = Waker::from(Arc::new(Angry));
                    let mut handle = spawn(sleep(5 * MS));
                    assert!(Pin::new(&mut handle).poll(&mut Context::from_waker(&angry)).is_pending());
                    let mut timer = sleep(5 * MS);
                    assert!(Pin::new(&mut timer).poll(&mut Context::from_waker(&angry)).is_pending());
                    sleep(20 * MS).await;
                    // All workers are still alive.
                    let tasks: Vec<_> = (0..100).map(|i| spawn(async move { i })).collect();
                    for (i, task) in tasks.into_iter().enumerate() {
                        assert_eq!(task.await.unwrap(), i);
                    }
                });
            }
        }
    });
}

#[test]
fn refused_work_can_still_spawn() {
    struct Spawns(Arc<AtomicUsize>);
    impl Drop for Spawns {
        fn drop(&mut self) {
            drop(spawn(async {}));
            self.0.fetch_add(1, SeqCst);
        }
    }
    let count = Arc::new(AtomicUsize::new(0));
    within(10, || {
        block_on(async {
            for _ in 0..64 {
                drop(unblock(|| thread::sleep(200 * MS)));
            }
            for _ in 0..3 {
                let held = Spawns(count.clone());
                drop(unblock(move || drop(held))); // there's no thread for it before the end
            }
            sleep(50 * MS).await;
        })
    });
    assert_eq!(count.load(SeqCst), 3);
}

#[test]
fn sleeping_in_the_past_lets_others_run() {
    within(5, || {
        Builder::new().threads(1).block_on(async {
            let past = Instant::now();
            for greedy in [
                spawn(async {
                    loop {
                        sleep(Duration::ZERO).await
                    }
                }),
                spawn(async move {
                    loop {
                        sleep_until(past).await
                    }
                }),
            ] {
                sleep(20 * MS).await;
                greedy.abort();
                assert!(greedy.await.is_err());
            }
            // A timeout must still work for somebody who never waits.
            let (sender, mut receiver) = channel(1);
            let forever = async {
                loop {
                    sender.send(1).await.unwrap();
                    receiver.recv().await;
                }
            };
            assert!(timeout(20 * MS, forever).await.is_err());
        })
    });
}

#[test]
fn a_waker_that_owns_a_sender() {
    struct Holds(#[allow(dead_code)] Mutex<runtime::Sender<u32>>);
    #[allow(clippy::manual_noop_waker)] // what counts is what happens when it's dropped
    impl Wake for Holds {
        fn wake(self: Arc<Self>) {}
    }
    within(5, || {
        block_on(async {
            for again in [false, true] {
                let (sender, _receiver) = channel(1);
                sender.send(0).await.unwrap();
                let mut waiting = Box::pin(sender.send(1));
                let waker = Waker::from(Arc::new(Holds(Mutex::new(sender.clone()))));
                assert!(waiting.as_mut().poll(&mut Context::from_waker(&waker)).is_pending());
                drop(waker); // now only the line keeps it
                if again {
                    assert!(waiting.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_pending());
                }
                drop(waiting);
            }
        })
    });
}

#[test]
fn nobody_jumps_the_line() {
    #[derive(Default)]
    struct Called(AtomicUsize);
    impl Wake for Called {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, SeqCst);
        }
    }
    within(5, || {
        block_on(async {
            let (sender, mut receiver) = channel(1);
            sender.send(0).await.unwrap();
            let called = [Arc::new(Called::default()), Arc::new(Called::default())];
            let wakers = called.clone().map(Waker::from);
            let mut waiting = [Box::pin(sender.send(1)), Box::pin(sender.send(2))];
            // The second one is polled again without a reason, for example because it's part of a `race`.
            for who in [0, 1, 1] {
                assert!(waiting[who].as_mut().poll(&mut Context::from_waker(&wakers[who])).is_pending());
            }
            receiver.recv().await;
            assert_eq!(called.map(|c| c.0.load(SeqCst)), [1, 0]);
        })
    });
}
