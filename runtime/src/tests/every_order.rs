//! `loom` runs each of these in all orders that the threads can take.

use super::List;
use crate::task::{JoinError, new};
use loom::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use loom::thread;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

fn model(f: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(3);
    builder.check(f);
}

/// A task that's done as soon as `news` is 1, and its waker.
fn waits_for(news: &Arc<AtomicUsize>, list: &Arc<List>) -> (crate::task::JoinHandle<()>, Waker) {
    let place: Arc<Mutex<Option<Waker>>> = Arc::default();
    let (inside, news) = (place.clone(), news.clone());
    let future = std::future::poll_fn(move |cx| {
        *inside.lock().unwrap() = Some(cx.waker().clone());
        // Relaxed on purpose: only the wakeup makes sure that the news is seen.
        if news.load(Relaxed) == 1 { Poll::Ready(()) } else { Poll::Pending }
    });
    let (_, handle) = new(1, future, list.clone());
    list.run_all();
    let waker = place.lock().unwrap().take().unwrap();
    (handle, waker)
}

// ANCHOR: wake_against_idle
/// The news arrives at any moment around a run of the task. It must run once more, and see it.
#[test]
fn wake_against_idle() {
    model(|| {
        let (news, list) = (Arc::new(AtomicUsize::new(0)), List::new());
        let (handle, waker) = waits_for(&news, &list);
        waker.wake_by_ref(); // so that it's ready or running when the news arrives
        let other = thread::spawn(move || {
            news.store(1, Relaxed);
            waker.wake();
        });
        list.run_all();
        other.join().unwrap();
        list.run_all();
        assert!(handle.is_finished(), "the wakeup got lost");
    });
}
// ANCHOR_END: wake_against_idle

#[test]
fn two_wakes_one_run() {
    model(|| {
        let (news, list) = (Arc::new(AtomicUsize::new(0)), List::new());
        let (_handle, waker) = waits_for(&news, &list);
        let second = waker.clone();
        let other = thread::spawn(move || second.wake());
        waker.wake();
        other.join().unwrap();
        assert_eq!(list.run_all(), 1);
    });
}

/// Two threads run what's ready, while the task wakes itself. `loom` notices if both touch the future at once.
#[test]
fn one_runner_at_a_time() {
    model(|| {
        let list = List::new();
        let mut left = 2;
        let future = std::future::poll_fn(move |cx| {
            cx.waker().wake_by_ref();
            left -= 1;
            if left == 0 { Poll::Ready(()) } else { Poll::Pending }
        });
        let (_, handle) = new(1, future, list.clone());
        let second = list.clone();
        let other = thread::spawn(move || second.run_all());
        list.run_all();
        other.join().unwrap();
        list.run_all();
        assert!(handle.is_finished());
        assert_eq!(list.finished(), [1]);
    });
}

#[test]
fn abort_against_run() {
    model(|| {
        let (news, list) = (Arc::new(AtomicUsize::new(0)), List::new());
        let (mut handle, waker) = waits_for(&news, &list);
        news.store(1, Relaxed);
        waker.wake();
        let second = list.clone();
        let other = thread::spawn(move || second.run_all());
        handle.abort();
        other.join().unwrap();
        list.run_all();
        let result = pin!(&mut handle).poll(&mut Context::from_waker(Waker::noop()));
        assert!(matches!(result, Poll::Ready(Ok(()) | Err(JoinError::Aborted))));
        assert_eq!(list.finished(), [1]);
    });
}

#[test]
fn join_against_done() {
    model(|| {
        let list = List::new();
        let (_, handle) = new(1, async { 5 }, list.clone());
        let second = list.clone();
        let other = thread::spawn(move || second.run_all());
        assert_eq!(loom::future::block_on(handle).unwrap(), 5);
        other.join().unwrap();
    });
}

// ---- The queue. It has only 4 places here, so that it gets full. ----

/// Everything that comes out, in all ways, must be exactly 0..count.
fn exactly(mut all: Vec<usize>, count: usize) {
    all.sort();
    assert!(all.iter().copied().eq(0..count), "{all:?}");
}

fn thief(stealer: crate::queue::Stealer<usize>) -> Vec<usize> {
    let (mut own, _) = crate::queue::queue();
    let mut got: Vec<_> = stealer.steal_into(&mut own).into_iter().collect();
    got.extend(std::iter::from_fn(|| own.pop()));
    got
}

#[test]
fn owner_against_thief() {
    model(|| {
        let (mut local, stealer) = crate::queue::queue();
        (0..3).for_each(|i| local.push(i, &mut |_| unreachable!()));
        let other = thread::spawn(move || thief(stealer));
        let mut all: Vec<_> = std::iter::from_fn(|| local.pop()).collect();
        all.extend(other.join().unwrap());
        exactly(all, 3);
    });
}

#[test]
fn two_thieves() {
    model(|| {
        let (mut local, stealer) = crate::queue::queue();
        (0..4).for_each(|i| local.push(i, &mut |_| unreachable!()));
        let stealer = Arc::new(stealer);
        let steal = |s: Arc<crate::queue::Stealer<usize>>| {
            let (mut own, _) = crate::queue::queue();
            let mut got: Vec<_> = s.steal_into(&mut own).into_iter().collect();
            got.extend(std::iter::from_fn(|| own.pop()));
            got
        };
        let second = stealer.clone();
        let other = thread::spawn(move || steal(second));
        let mut all = steal(stealer);
        all.extend(other.join().unwrap());
        all.extend(std::iter::from_fn(|| local.pop()));
        exactly(all, 4);
    });
}

/// The owner writes into places that a thief has just emptied, or is still copying.
#[test]
fn push_while_stolen() {
    model(|| {
        let (mut local, stealer) = crate::queue::queue();
        (0..4).for_each(|i| local.push(i, &mut |_| unreachable!()));
        let other = thread::spawn(move || thief(stealer));
        let mut all = Vec::new();
        (4..6).for_each(|i| local.push(i, &mut |i| all.push(i)));
        all.extend(std::iter::from_fn(|| local.pop()));
        all.extend(other.join().unwrap());
        exactly(all, 6);
    });
}

// ---- Falling asleep ----

/// Two workers without work, and a task that arrives. If it's lost, both sleep forever, and `loom` says "deadlock".
#[test]
fn push_against_sleep() {
    use crate::idle::{Decision, Idle};
    model(|| {
        let idle = Arc::new(Idle::new(2));
        let work = Arc::new(AtomicUsize::new(0));
        let worker = |me: usize| {
            let (idle, work) = (idle.clone(), work.clone());
            thread::spawn(move || {
                let mut searching = idle.start_searching();
                loop {
                    if work.load(Relaxed) > 0 {
                        if searching {
                            idle.stop_searching();
                        }
                        idle.call_one(|| ()); // for the other one, so that both can end
                        return;
                    }
                    let nothing = || work.load(Relaxed) == 0;
                    searching = match idle.lie_down(me, searching, nothing) {
                        Decision::Sleep => {
                            idle.sleep(me);
                            true
                        }
                        Decision::StayUp { searching } => searching,
                    };
                }
            })
        };
        let workers = [worker(0), worker(1)];
        work.store(1, Relaxed);
        idle.call_one(|| ());
        workers.into_iter().for_each(|w| w.join().unwrap());
    });
}

// ---- The channel ----

#[test]
fn send_against_recv() {
    model(|| {
        let (sender, mut receiver) = crate::channel(1);
        let other = thread::spawn(move || {
            loom::future::block_on(async {
                sender.send(0).await.unwrap();
                sender.send(1).await.unwrap();
            })
        });
        let all = loom::future::block_on(async { (receiver.recv().await, receiver.recv().await) });
        assert_eq!(all, (Some(0), Some(1)));
        other.join().unwrap();
    });
}

#[test]
fn last_sender_leaves() {
    model(|| {
        let (sender, mut receiver) = crate::channel::<()>(1);
        let second = sender.clone();
        let other = thread::spawn(move || drop(second));
        let last = thread::spawn(move || drop(sender));
        assert_eq!(loom::future::block_on(receiver.recv()), None);
        other.join().unwrap();
        last.join().unwrap();
    });
}
