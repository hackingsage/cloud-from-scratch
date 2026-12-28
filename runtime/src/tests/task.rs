use super::List;
use crate::task::{JoinError, JoinHandle, new};
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};

#[derive(Default)]
struct Count(AtomicUsize);

impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, SeqCst);
    }
}

fn result<T>(handle: &mut JoinHandle<T>) -> Poll<Result<T, JoinError>> {
    pin!(handle).poll(&mut Context::from_waker(Waker::noop()))
}

/// A future that says "not ready" `times` times, counts its runs, and hands out its waker.
struct Part {
    times: usize,
    runs: Arc<AtomicUsize>,
    waker: Arc<Mutex<Option<Waker>>>,
}

impl Part {
    fn new(times: usize) -> (Part, Arc<AtomicUsize>, Arc<Mutex<Option<Waker>>>) {
        let (runs, waker) = (Arc::default(), Arc::default());
        (Part { times, runs: Arc::clone(&runs), waker: Arc::clone(&waker) }, runs, waker)
    }
}

impl Future for Part {
    type Output = &'static str;
    fn poll(self: std::pin::Pin<&mut Self>, cx: &mut Context) -> Poll<&'static str> {
        *self.waker.lock().unwrap() = Some(cx.waker().clone());
        if self.runs.fetch_add(1, SeqCst) == self.times { Poll::Ready("done") } else { Poll::Pending }
    }
}

struct Dropped(Arc<AtomicUsize>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.fetch_add(1, SeqCst);
    }
}

#[test]
fn runs_once_for_many_wakes() {
    let list = List::new();
    let (part, runs, waker) = Part::new(1);
    let (_task, mut handle) = new(7, part, list.clone());
    assert_eq!(list.run_all(), 1, "a new task is ready");
    assert!(result(&mut handle).is_pending());
    let waker = waker.lock().unwrap().clone().unwrap();
    (0..5).for_each(|_| waker.wake_by_ref());
    assert_eq!(list.run_all(), 1);
    assert_eq!(runs.load(SeqCst), 2);
    assert!(matches!(result(&mut handle), Poll::Ready(Ok("done"))));
    assert_eq!(list.finished(), [7]);
}

#[test]
fn woken_while_running_runs_again() {
    let list = List::new();
    let mut left = 3;
    let future = std::future::poll_fn(move |cx| {
        cx.waker().wake_by_ref();
        cx.waker().wake_by_ref();
        left -= 1;
        if left == 0 { Poll::Ready(()) } else { Poll::Pending }
    });
    let (_task, handle) = new(1, future, list.clone());
    assert_eq!(list.run_all(), 3);
    assert!(handle.is_finished());
}

#[test]
fn wake_after_done_does_nothing() {
    let list = List::new();
    let (part, _, waker) = Part::new(0);
    let (task, _handle) = new(1, part, list.clone());
    list.run_all();
    waker.lock().unwrap().take().unwrap().wake();
    task.cancel();
    assert_eq!(list.run_all(), 0);
    assert_eq!(list.finished(), [1]);
}

#[test]
fn the_waiter_is_woken() {
    let list = List::new();
    let (_task, mut handle) = new(1, async { 5 }, list.clone());
    let count = Arc::new(Count::default());
    assert!(pin!(&mut handle).poll(&mut Context::from_waker(&count.clone().into())).is_pending());
    list.run_all();
    assert_eq!(count.0.load(SeqCst), 1);
    assert!(matches!(result(&mut handle), Poll::Ready(Ok(5))));
}

#[test]
fn panic_reaches_the_waiter() {
    let list = List::new();
    let (_task, mut handle) = new(1, async { panic!("on purpose") }, list.clone());
    list.run_all();
    let Poll::Ready(Err(JoinError::Panicked(why))) = result::<()>(&mut handle) else { panic!("no panic") };
    assert_eq!(why.downcast_ref(), Some(&"on purpose"));
    assert_eq!(list.finished(), [1]);
}

struct Angry;
impl Drop for Angry {
    fn drop(&mut self) {
        panic!("dropped on purpose");
    }
}

#[test]
fn panic_while_dropping() {
    // The future panics when it's dropped, because it's aborted while it waits.
    let list = List::new();
    let future = async {
        let _angry = Angry;
        std::future::pending::<()>().await
    };
    let (task, mut handle) = new(1, future, list.clone());
    list.run_all();
    task.cancel();
    list.run_all();
    assert!(matches!(result(&mut handle), Poll::Ready(Err(JoinError::Panicked(_)))));

    // Nobody wants the result, and it panics when it's dropped.
    let (_task, handle) = new(2, async { Angry }, list.clone());
    drop(handle);
    list.run_all();
    assert_eq!(list.finished(), [1, 2]);
}

#[test]
fn abort_before_during_after() {
    let list = List::new();
    let (part, runs, _) = Part::new(5);
    let (_task, mut handle) = new(1, part, list.clone());
    handle.abort();
    list.run_all();
    assert_eq!(runs.load(SeqCst), 0, "aborted before its first run");
    assert!(matches!(result(&mut handle), Poll::Ready(Err(JoinError::Aborted))));

    let (part, runs, _) = Part::new(5);
    let (_task, mut handle) = new(2, part, list.clone());
    list.run_all();
    handle.abort();
    handle.abort();
    assert_eq!(list.run_all(), 1);
    assert_eq!(runs.load(SeqCst), 1);
    assert!(matches!(result(&mut handle), Poll::Ready(Err(JoinError::Aborted))));

    let (_task, mut handle) = new(3, async { 3 }, list.clone());
    list.run_all();
    handle.abort();
    assert!(matches!(result(&mut handle), Poll::Ready(Ok(3))));
}

#[test]
fn abort_itself() {
    let list = List::new();
    let own: Arc<Mutex<Option<JoinHandle<()>>>> = Arc::default();
    let inside = own.clone();
    let future = std::future::poll_fn(move |_| {
        inside.lock().unwrap().as_ref().unwrap().abort();
        Poll::Pending
    });
    let (_task, handle) = new(1, future, list.clone());
    *own.lock().unwrap() = Some(handle);
    list.run_all();
    assert!(own.lock().unwrap().as_ref().unwrap().is_finished());
}

#[test]
fn dropped_exactly_once() {
    let count = Arc::new(AtomicUsize::new(0));
    let list = List::new();
    let held = Dropped(count.clone());
    let (task, handle) = new(
        1,
        async move {
            std::future::pending::<()>().await;
            drop(held)
        },
        list.clone(),
    );
    list.run_all();
    drop(handle);
    assert_eq!(count.load(SeqCst), 0, "without its handle, a task lives on");
    task.cancel();
    list.run_all();
    assert_eq!(count.load(SeqCst), 1);
    drop(task);
    assert_eq!(count.load(SeqCst), 1);

    // A result that nobody reads
    for early in [true, false] {
        let before = count.load(SeqCst);
        let held = Dropped(count.clone());
        let (task, handle) = new(2, async move { held }, list.clone());
        let handle = if early {
            drop(handle);
            None
        } else {
            Some(handle)
        };
        list.run_all();
        drop((handle, task));
        assert_eq!(count.load(SeqCst), before + 1);
    }

    // A task that never ran
    let held = Dropped(count.clone());
    let before = count.load(SeqCst);
    drop(new(3, async move { drop(held) }, list.clone()));
    list.forget_all(); // or the list keeps the task, and the task the list
    assert_eq!(count.load(SeqCst), before + 1);
}
