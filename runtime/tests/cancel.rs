mod common;

use common::within;
use runtime::net::{TcpListener, TcpStream};
use runtime::{Builder, Closed, Either, block_on, channel, race, sleep, spawn, timeout, yield_now};
use std::future::{pending, ready};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);

#[test]
fn the_first_wins() {
    within(5, || {
        block_on(async {
            assert_eq!(race(ready(1), ready(2)).await, Either::First(1));
            assert_eq!(race(pending::<()>(), ready(2)).await, Either::Second(2));
            assert_eq!(race(sleep(5 * MS), sleep(500 * MS)).await, Either::First(()));
        })
    });
}

#[test]
fn read_loses_nothing() {
    // A read that's cancelled again and again. Every byte must still arrive, once and in order.
    within(30, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let a = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
            let (b, _) = listener.accept().await.unwrap();
            let writing = spawn(async move {
                for i in 0..2000u32 {
                    b.write_all(&[i as u8]).await.unwrap();
                    if i % 10 == 0 {
                        sleep(MS).await;
                    }
                }
            });
            let mut all: Vec<u8> = Vec::new();
            while all.len() < 2000 {
                let mut buffer = [0; 3];
                if let Either::First(n) = race(a.read(&mut buffer), yield_now()).await {
                    all.extend(&buffer[..n.unwrap()]);
                }
            }
            writing.await.unwrap();
            assert!(all.iter().enumerate().all(|(i, &b)| b == i as u8));
        })
    });
}

#[test]
fn woken_and_dropped() {
    // Two wait for the only place. The first is woken, but dropped before it runs. The second must get the place.
    within(5, || {
        Builder::new().threads(1).block_on(async {
            let (sender, mut receiver) = channel(1);
            sender.send(0).await.unwrap();
            let mut first = Box::pin(sender.send(1));
            assert!(timeout(MS, &mut first).await.is_err());
            let second = sender.clone();
            let waiting = spawn(async move { second.send(2).await });
            sleep(20 * MS).await;
            assert_eq!(receiver.recv().await, Some(0)); // wakes the first one
            drop(first);
            waiting.await.unwrap().unwrap();
            assert_eq!(receiver.recv().await, Some(2));
        })
    });
}

#[test]
fn closed_from_both_sides() {
    within(5, || {
        block_on(async {
            let (sender, mut receiver) = channel(2);
            let second = sender.clone();
            sender.send(1).await.unwrap();
            drop(sender);
            second.send(2).await.unwrap();
            let waiting =
                spawn(async move { (receiver.recv().await, receiver.recv().await, receiver.recv().await) });
            sleep(10 * MS).await;
            drop(second);
            assert_eq!(waiting.await.unwrap(), (Some(1), Some(2), None));

            let (sender, receiver) = channel(1);
            sender.send(1).await.unwrap();
            let waiting = spawn(async move { (sender.send(2).await, sender.send(3).await) });
            sleep(10 * MS).await;
            drop(receiver);
            assert_eq!(waiting.await.unwrap(), (Err(Closed(2)), Err(Closed(3))));
        })
    });
}

#[test]
fn what_is_left_is_dropped() {
    let item = Arc::new(());
    within(5, || {
        block_on(async {
            let (sender, receiver) = channel(10);
            for _ in 0..5 {
                sender.send(item.clone()).await.unwrap();
            }
            drop(receiver);
            assert_eq!(Arc::strong_count(&item), 1);
        })
    });
}

#[test]
fn in_order_from_each_sender() {
    for places in [1, 3, 100] {
        within(60, || {
            block_on(async {
                let (sender, mut receiver) = channel(places);
                for who in 0..8usize {
                    let sender = sender.clone();
                    spawn(async move {
                        for i in 0..5000u32 {
                            sender.send((who, i)).await.unwrap();
                        }
                    });
                }
                drop(sender);
                let mut next = [0; 8];
                while let Some((who, i)) = receiver.recv().await {
                    assert_eq!(next[who], i, "from {who}");
                    next[who] += 1;
                }
                assert_eq!(next, [5000; 8]);
            })
        });
    }
}

#[test]
fn slow_greedy_task_lets_others_run() {
    // Each of its turns takes about a millisecond. After one of them, not after 61, a timer must get its chance.
    within(20, || {
        Builder::new().threads(1).block_on(async {
            let greedy = spawn(async {
                let (sender, mut receiver) = channel(1);
                loop {
                    sender.send(()).await.unwrap();
                    receiver.recv().await;
                    let start = Instant::now();
                    while start.elapsed() < Duration::from_micros(16) {}
                }
            });
            let late = spawn(async {
                let mut late = Vec::new();
                for _ in 0..30 {
                    let start = Instant::now();
                    sleep(10 * MS).await;
                    late.push(start.elapsed() - 10 * MS);
                }
                late.sort();
                late[15]
            });
            let late = late.await.unwrap();
            assert!(!greedy.is_finished());
            assert!(late < 8 * MS, "half of the timers were more than {late:?} late");
        })
    });
}

#[test]
fn busy_socket_lets_others_run() {
    // One thread, and a connection that always has data. A timer must still be on time.
    within(20, || {
        Builder::new().threads(1).block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            std::thread::spawn(move || {
                let mut stream = std::net::TcpStream::connect(address).unwrap();
                while std::io::Write::write_all(&mut stream, &[7; 1 << 16]).is_ok() {}
            });
            let (stream, _) = listener.accept().await.unwrap();
            let busy = spawn(async move {
                let mut total = 0;
                loop {
                    total += stream.read(&mut [0; 100]).await.unwrap(); // small, so that it's never empty
                    std::hint::black_box(total);
                }
            });
            let late = spawn(async {
                let mut late = Vec::new();
                for _ in 0..50 {
                    let start = Instant::now();
                    sleep(10 * MS).await;
                    late.push(start.elapsed() - 10 * MS);
                }
                late.sort();
                late[25]
            });
            let late = late.await.unwrap();
            assert!(!busy.is_finished());
            assert!(late < 2 * MS, "half of the timers were more than {late:?} late");
        })
    });
}
