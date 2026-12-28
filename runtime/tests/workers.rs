mod common;

use common::{alone, open_files, processor_time, threads, within};
use runtime::{Builder, JoinError, JoinHandle, block_on, spawn};
use std::collections::HashSet;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};
use std::time::{Duration, Instant};

/// Lets the others run once.
async fn again() {
    let mut first = true;
    poll_fn(|cx| {
        if !std::mem::replace(&mut first, false) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await
}

#[test]
fn many_tasks() {
    static RUNS: AtomicUsize = AtomicUsize::new(0);
    within(60, || {
        block_on(async {
            let parents: Vec<_> = (0..8)
                .map(|_| {
                    spawn(async {
                        let children: Vec<JoinHandle<()>> = (0..125_000)
                            .map(|_| {
                                spawn(async {
                                    RUNS.fetch_add(1, SeqCst);
                                })
                            })
                            .collect();
                        for child in children {
                            child.await.unwrap();
                        }
                    })
                })
                .collect();
            for parent in parents {
                parent.await.unwrap();
            }
        })
    });
    assert_eq!(RUNS.load(SeqCst), 1_000_000);
}

#[test]
fn uses_all_threads() {
    let seen = Arc::new(Mutex::new(HashSet::new()));
    within(20, || {
        Builder::new().threads(4).block_on(async {
            // Each waits until four different threads have come by. So they really run at the same time.
            let tasks: Vec<_> = (0..4)
                .map(|_| {
                    let seen = seen.clone();
                    spawn(async move {
                        seen.lock().unwrap().insert(std::thread::current().id());
                        while seen.lock().unwrap().len() < 4 {
                            std::thread::yield_now();
                        }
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
fn one_thread_is_enough() {
    let result = within(20, || {
        Builder::new().threads(1).block_on(async {
            let tasks: Vec<_> = (0..1000u64)
                .map(|i| {
                    spawn(async move {
                        again().await;
                        i
                    })
                })
                .collect();
            let mut sum = 0;
            for task in tasks {
                sum += task.await.unwrap();
            }
            sum
        })
    });
    assert_eq!(result, 499_500);
}

#[test]
fn shared_queue_is_not_forgotten() {
    within(20, || {
        Builder::new().threads(1).block_on(async {
            let forever = spawn(async {
                loop {
                    again().await;
                }
            });
            // From here, tasks go into the shared queue, and the worker's own one is never empty.
            for _ in 0..100 {
                spawn(async {}).await.unwrap();
            }
            forever.abort();
            assert!(matches!(forever.await, Err(JoinError::Aborted)));
        })
    });
}

#[test]
fn idle_is_quiet() {
    alone("idle_is_quiet", || {
        block_on(async {
            let sleeping: Vec<_> = (0..1000).map(|_| spawn(std::future::pending::<()>())).collect();
            std::thread::sleep(Duration::from_millis(100));
            let before = processor_time();
            std::thread::sleep(Duration::from_secs(1));
            let used = processor_time() - before;
            assert!(used < Duration::from_millis(10), "{used:?}");
            drop(sleeping);
        })
    });
}

/// A place where a task leaves its waker, and waits until `open` is set.
#[derive(Default)]
struct Gate {
    open: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Gate {
    async fn pass(self: Arc<Self>) {
        poll_fn(|cx| {
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            if self.open.load(SeqCst) { Poll::Ready(()) } else { Poll::Pending }
        })
        .await
    }
}

#[test]
fn wakes_from_outside() {
    within(60, || {
        block_on(async {
            for _ in 0..2000 {
                let gate = Arc::new(Gate::default());
                let task = spawn(gate.clone().pass());
                let other = std::thread::spawn(move || {
                    gate.open.store(true, SeqCst);
                    if let Some(waker) = gate.waker.lock().unwrap().take() {
                        waker.wake();
                    }
                });
                task.await.unwrap();
                other.join().unwrap();
            }
        })
    });
}

#[test]
fn wakes_after_the_end() {
    let gate = Arc::new(Gate::default());
    within(20, || {
        block_on(async {
            let _task = spawn(gate.clone().pass());
            while gate.waker.lock().unwrap().is_none() {
                again().await;
            }
        })
    });
    let waker = gate.waker.lock().unwrap().take().unwrap();
    waker.wake_by_ref();
    waker.wake();
    assert_eq!(Arc::strong_count(&gate), 1, "the task was dropped");
}

#[test]
fn a_burst_reaches_everybody() {
    // A thousand tasks at once, again and again, with all workers asleep in between.
    within(60, || {
        Builder::new().threads(8).block_on(async {
            for _ in 0..200 {
                let tasks: Vec<_> = (0..1000).map(|_| spawn(again())).collect();
                for task in tasks {
                    task.await.unwrap();
                }
                std::thread::sleep(Duration::from_micros(200));
            }
        })
    });
}

#[test]
fn not_send_in_block_on() {
    let text = std::rc::Rc::new("only here".to_string());
    let length = within(5, || {
        block_on(async {
            spawn(async {}).await.unwrap();
            text.len()
        })
    });
    assert_eq!(length, 9);
}

#[test]
#[should_panic(expected = "block_on inside of a runtime")]
fn block_on_twice() {
    within(5, || block_on(async { block_on(async {}) }));
}

#[test]
#[should_panic(expected = "there is no runtime on this thread")]
fn spawn_without_runtime() {
    drop(spawn(async {}));
}

#[test]
fn a_panic_stays_in_its_task() {
    within(5, || {
        Builder::new().threads(1).block_on(async {
            for _ in 0..10 {
                let error = spawn(async { panic!("on purpose") }).await.unwrap_err();
                assert_eq!(format!("{error:?}"), "Panicked(\"on purpose\")");
            }
            assert_eq!(spawn(async { 1 }).await.unwrap(), 1);
        })
    });
}

#[test]
fn runtime_in_a_loop() {
    alone("runtime_in_a_loop", || {
        let before = (threads(), open_files());
        let start = Instant::now();
        for i in 0..1000 {
            let result =
                Builder::new().threads(4).block_on(async move { spawn(async move { i }).await.unwrap() });
            assert_eq!(result, i);
        }
        // Linux still lists a thread for a moment after it was joined.
        while threads() > before.0 && start.elapsed() < Duration::from_secs(20) {
            std::thread::yield_now();
        }
        assert_eq!((threads(), open_files()), before);
    });
}
