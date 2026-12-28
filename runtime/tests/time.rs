mod common;

use common::{took, within};
use runtime::{Builder, block_on, sleep, sleep_until, spawn, timeout};
use std::future::pending;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);

#[test]
fn never_early() {
    within(30, || {
        block_on(async {
            let tasks: Vec<_> = (0..1000u32)
                .map(|i| {
                    spawn(async move {
                        let time = Duration::from_micros((i as u64 * 7919) % 200_000);
                        let start = Instant::now();
                        sleep(time).await;
                        let late = start.elapsed().checked_sub(time).expect("too early");
                        assert!(late < 100 * MS, "{late:?} late");
                    })
                })
                .collect();
            for task in tasks {
                task.await.unwrap();
            }
        })
    });
}

#[test]
fn in_order() {
    let order = Arc::new(Mutex::new(Vec::new()));
    within(10, || {
        Builder::new().threads(1).block_on(async {
            let tasks: Vec<_> = [50, 10, 40, 20, 30]
                .map(|ms| {
                    let order = order.clone();
                    spawn(async move {
                        sleep(ms * MS).await;
                        order.lock().unwrap().push(ms);
                    })
                })
                .into();
            for task in tasks {
                task.await.unwrap();
            }
        })
    });
    assert_eq!(*order.lock().unwrap(), [10, 20, 30, 40, 50]);
}

#[test]
fn earlier_timer_interrupts() {
    let (time, _) = took(|| {
        within(3, || {
            block_on(async {
                let _long = spawn(sleep(Duration::from_secs(10)));
                std::thread::sleep(50 * MS); // now a worker waits at the reactor, for 10 seconds
                sleep(10 * MS).await;
            })
        })
    });
    assert!(time < 500 * MS, "{time:?}");
}

#[test]
fn timeout_both_ways() {
    within(5, || {
        block_on(async {
            assert_eq!(timeout(1000 * MS, async { 5 }).await, Ok(5));
            assert_eq!(
                timeout(1000 * MS, async {
                    sleep(5 * MS).await;
                    6
                })
                .await,
                Ok(6)
            );
            let error = timeout(5 * MS, pending::<()>()).await.unwrap_err();
            assert_eq!(error.to_string(), "it took too long");
        })
    });
}

#[test]
fn ready_wins() {
    within(5, || block_on(async { assert_eq!(timeout(Duration::ZERO, async { 5 }).await, Ok(5)) }));
}

#[test]
fn zero_and_the_past() {
    within(5, || {
        block_on(async {
            sleep(Duration::ZERO).await;
            sleep_until(Instant::now() - 5 * MS).await;
        })
    });
}

#[test]
fn huge_duration() {
    within(5, || {
        block_on(async {
            assert!(timeout(10 * MS, sleep(Duration::MAX)).await.is_err());
            assert!(timeout(10 * MS, sleep(Duration::from_secs(u64::MAX / 4))).await.is_err());
            assert_eq!(timeout(Duration::MAX, async { 1 }).await, Ok(1));
        })
    });
}

#[test]
fn reset_moves_it() {
    within(5, || {
        block_on(async {
            let start = Instant::now();
            let mut sleep = sleep(Duration::from_secs(60));
            assert!(timeout(10 * MS, &mut sleep).await.is_err());
            sleep.reset(start + 50 * MS);
            (&mut sleep).await;
            assert!((50 * MS..500 * MS).contains(&start.elapsed()), "{:?}", start.elapsed());
            sleep.reset(start + 100 * MS); // also after it was done
            sleep.await;
            assert!(start.elapsed() >= 100 * MS);
        })
    });
}

#[test]
fn moves_to_another_task() {
    // First polled by one task, then by another one: the second must be woken.
    within(5, || {
        block_on(async {
            let mut sleep = sleep(50 * MS);
            assert!(timeout(5 * MS, &mut sleep).await.is_err());
            spawn(sleep).await.unwrap();
        })
    });
}

#[test]
fn moves_to_another_runtime() {
    // Registered in the first one, and waited for in the second one
    within(5, || {
        let mut sleep = sleep(50 * MS);
        block_on(async { assert!(timeout(5 * MS, &mut sleep).await.is_err()) });
        block_on(sleep);
    });
}
