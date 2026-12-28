mod common;

use common::{took, within};
use runtime::net::{TcpListener, TcpStream};
use runtime::{Builder, JoinError, block_on, sleep, spawn, unblock};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);

struct Counted(Arc<AtomicUsize>);
impl Drop for Counted {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn does_not_block_others() {
    within(10, || {
        Builder::new().threads(1).block_on(async {
            let start = Instant::now();
            let slow = unblock(|| {
                std::thread::sleep(300 * MS);
                5
            });
            for _ in 0..10 {
                sleep(5 * MS).await;
            }
            assert!(start.elapsed() < 250 * MS);
            assert_eq!(slow.await.unwrap(), 5);
        })
    });
}

#[test]
fn more_work_than_threads() {
    let sum = within(20, || {
        block_on(async {
            let all: Vec<_> = (0..1000u64)
                .map(|i| {
                    unblock(move || {
                        std::thread::sleep(MS);
                        i
                    })
                })
                .collect();
            let mut sum = 0;
            for one in all {
                sum += one.await.unwrap();
            }
            sum
        })
    });
    assert_eq!(sum, 499_500);
}

#[test]
fn panic_in_unblock() {
    within(5, || {
        block_on(async {
            for _ in 0..100 {
                assert!(matches!(unblock(|| panic!("on purpose")).await, Err(JoinError::Panicked(_))));
            }
            assert_eq!(unblock(|| 1).await.unwrap(), 1);
        })
    });
}

#[test]
fn end_drops_everything() {
    let count = Arc::new(AtomicUsize::new(0));
    within(20, || {
        block_on(async {
            for i in 0..10_000 {
                let held = Counted(count.clone());
                spawn(async move {
                    let _held = held;
                    match i % 3 {
                        0 => std::future::pending().await,
                        1 => sleep(Duration::from_secs(1000)).await,
                        _ => loop {
                            runtime::yield_now().await;
                        },
                    }
                });
            }
        })
    });
    assert_eq!(count.load(SeqCst), 10_000);
}

/// Does everything while it's dropped that one shouldn't do.
struct Busybody {
    count: Arc<AtomicUsize>,
    handle: Option<runtime::JoinHandle<()>>,
    socket: Option<TcpListener>,
}

impl Drop for Busybody {
    fn drop(&mut self) {
        let held = Counted(self.count.clone());
        drop(spawn(async move { drop(held) }));
        let held = Counted(self.count.clone());
        drop(unblock(move || drop(held)));
        self.handle.take().unwrap().abort();
        drop(self.socket.take());
        self.count.fetch_add(1, SeqCst);
    }
}

#[test]
fn spawns_while_dropped() {
    let count = Arc::new(AtomicUsize::new(0));
    within(20, || {
        block_on(async {
            for _ in 0..100 {
                let handle = Some(spawn(std::future::pending()));
                let socket = Some(TcpListener::bind("127.0.0.1:0").unwrap());
                let busybody = Busybody { count: count.clone(), handle, socket };
                spawn(async move {
                    let _busybody = busybody;
                    std::future::pending::<()>().await
                });
            }
            sleep(5 * MS).await;
        })
    });
    assert_eq!(count.load(SeqCst), 300);
}

#[test]
fn block_on_panics() {
    let count = Arc::new(AtomicUsize::new(0));
    let result = std::panic::catch_unwind(|| {
        within(10, || {
            block_on(async {
                let held = Counted(count.clone());
                spawn(async move {
                    let _held = held;
                    std::future::pending::<()>().await
                });
                panic!("on purpose");
            })
        })
    });
    assert_eq!(result.unwrap_err().downcast_ref(), Some(&"on purpose"));
    assert_eq!(count.load(SeqCst), 1);
    assert_eq!(block_on(async { 1 }), 1, "this thread can have a new runtime");
}

#[test]
fn waits_for_begun_work() {
    let done = Arc::new(AtomicUsize::new(0));
    let (time, _) = took(|| {
        within(10, || {
            block_on(async {
                let done = done.clone();
                drop(unblock(move || {
                    std::thread::sleep(200 * MS);
                    done.fetch_add(1, SeqCst);
                }));
                sleep(50 * MS).await;
            })
        })
    });
    assert_eq!(done.load(SeqCst), 1);
    assert!(time >= 200 * MS);
}

#[test]
fn ends_in_the_middle_of_work() {
    // The end comes while everybody is busy with everything. Many times, because it's about the moment.
    within(60, || {
        for i in 0..300u64 {
            let count = Arc::new(AtomicUsize::new(0));
            Builder::new().threads(4).block_on(async {
                let (sender, mut receiver) = runtime::channel(2);
                for _ in 0..20 {
                    let (held, sender) = (Counted(count.clone()), sender.clone());
                    spawn(async move {
                        let _held = held;
                        for n in 0..u64::MAX {
                            let _ = sender.send(n).await;
                            unblock(|| ()).await.unwrap();
                            sleep(Duration::from_micros(n % 50)).await;
                        }
                    });
                }
                let end = Instant::now() + Duration::from_micros(i * 20);
                while Instant::now() < end {
                    receiver.recv().await;
                }
            });
            assert_eq!(count.load(SeqCst), 20);
        }
    });
}

#[test]
fn connect_by_name() {
    within(10, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let port = listener.local_addr().unwrap().port();
            // It may also mean ::1, where nobody listens. Then the next address is tried.
            let stream = TcpStream::connect_to(("localhost", port)).await.unwrap();
            assert_eq!(stream.peer_addr().unwrap().port(), port);
            assert!(TcpStream::connect_to("there.is.no.such.name.invalid:80").await.is_err());
        })
    });
}
