//! One task: a future on the heap, a small state, and its result.

use crate::sync::{AtomicU32, Mutex, UnsafeCell, lock, quietly, wake};
use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::pin::Pin;
use std::sync::Arc; // always from `std`: `Wake` takes no other
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed};
use std::task::{Context, Poll, Wake, Waker};

/// What a task needs from the rest of the runtime.
pub(crate) trait Schedule: Send + Sync + 'static {
    /// It wants to run. Somebody must call `run`, once.
    fn schedule(&self, task: TaskRef);
    /// It's done, and its future is gone.
    fn finished(&self, id: u64);
}

// ANCHOR: states
const IDLE: u32 = 0; // waits to be woken
const READY: u32 = 1; // is in a queue, once
const RUNNING: u32 = 2; // one thread is inside
const WOKEN: u32 = 3; // one thread is inside, and somebody has called the waker meanwhile
const DONE: u32 = 4;
const STATE: u32 = 7;
const ABORT: u32 = 8; // next to the state: whoever gets to run it shall drop it instead
// ANCHOR_END: states

struct Task<F: Future, S> {
    id: u64,
    state: AtomicU32,
    /// Only the thread that has moved the state from READY to RUNNING may look inside.
    future: UnsafeCell<Option<F>>,
    end: Mutex<End<F::Output>>,
    scheduler: Arc<S>,
}

struct End<T> {
    result: Option<Result<T, JoinError>>,
    waiter: Option<Waker>,
    /// The `JoinHandle` still exists, and hasn't had the result yet.
    wanted: bool,
}

/// Why there's no result.
pub enum JoinError {
    /// The task panicked, with this.
    Panicked(Box<dyn Any + Send>),
    /// Somebody called `abort`, or the runtime has ended.
    Aborted,
}

// SAFETY: only `future` isn't shareable by itself. The state makes sure that one thread at a time is inside, and with
// `F: Send` it may be another one each time. The result goes through a lock, from one thread to another.
unsafe impl<F: Future + Send, S: Send + Sync> Sync for Task<F, S> where F::Output: Send {}

impl<F, S> Wake for Task<F, S>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    S: Schedule,
{
    // ANCHOR: wake
    fn wake(self: Arc<Self>) {
        // It writes even if nothing changes. That passes on what this thread has done before, so that the next run
        // sees the news that it's woken for.
        let before = self.change(|state| match state {
            IDLE => READY,
            RUNNING => WOKEN,
            other => other,
        });
        if before & STATE == IDLE {
            self.scheduler.clone().schedule(TaskRef(self));
        }
    }
    // ANCHOR_END: wake
}

impl<F: Future, S> Task<F, S> {
    /// Changes the state, and leaves ABORT as it is. Gives back what it was before, with ABORT.
    fn change(&self, to: impl Fn(u32) -> u32) -> u32 {
        let mut before = self.state.load(Relaxed);
        loop {
            let after = to(before & STATE) | (before & ABORT);
            match self.state.compare_exchange_weak(before, after, AcqRel, Relaxed) {
                Ok(_) => return before,
                Err(now) => before = now,
            }
        }
    }
}

/// What a queue can do with a task, whatever is inside.
trait Run: Send + Sync {
    fn run(self: Arc<Self>);
    fn cancel(self: Arc<Self>);
}

impl<F, S> Run for Task<F, S>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    S: Schedule,
{
    // ANCHOR: run
    fn run(self: Arc<Self>) {
        let before = self.change(|_| RUNNING);
        debug_assert_eq!(before & STATE, READY, "only a task from a queue may run");
        if before & ABORT != 0 {
            return self.finish(Err(JoinError::Aborted));
        }
        let waker = Waker::from(self.clone());
        let polled = catch_unwind(AssertUnwindSafe(|| {
            self.future.with_mut(|future| {
                // SAFETY: we've moved the state to RUNNING, so nobody else is here. The future lives inside of an
                // `Arc` and is never moved, only dropped where it is.
                let future = unsafe { Pin::new_unchecked((*future).as_mut().expect("it isn't done")) };
                future.poll(&mut Context::from_waker(&waker))
            })
        }));
        match polled {
            Ok(Poll::Ready(value)) => self.finish(Ok(value)),
            Err(panic) => self.finish(Err(JoinError::Panicked(panic))),
            Ok(Poll::Pending) => {
                let before = self.change(|state| if state == WOKEN { READY } else { IDLE });
                if before & STATE == WOKEN {
                    self.scheduler.clone().schedule(TaskRef(self));
                }
            }
        }
    }
    // ANCHOR_END: run

    fn cancel(self: Arc<Self>) {
        self.state.fetch_or(ABORT, AcqRel);
        self.wake();
    }
}

impl<F, S> Task<F, S>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    S: Schedule,
{
    /// Only for the thread that has it in RUNNING.
    fn finish(&self, mut result: Result<F::Output, JoinError>) {
        // SAFETY: as in `run`.
        let dropped = catch_unwind(AssertUnwindSafe(|| self.future.with_mut(|f| unsafe { *f = None })));
        if let Err(panic) = dropped {
            result = Err(JoinError::Panicked(panic));
        }
        self.change(|_| DONE);
        let mut end = lock(&self.end);
        let waiter = end.waiter.take();
        let unwanted = if end.wanted { end.result.replace(result) } else { Some(result) };
        drop(end);
        // Nobody will ever see these panics, but they mustn't take the worker down.
        quietly(|| drop(unwanted));
        waiter.into_iter().for_each(wake);
        self.scheduler.finished(self.id);
    }
}

/// A task that's ready to run, or that somebody keeps to cancel it.
#[derive(Clone)]
pub(crate) struct TaskRef(Arc<dyn Run>);

impl TaskRef {
    pub fn run(self) {
        self.0.run();
    }

    /// Drops the future as soon as nobody is inside. That happens in `run`, so somebody must still take care of the queue.
    pub fn cancel(&self) {
        self.0.clone().cancel();
    }
}

trait Join<T>: Send + Sync {
    fn poll_end(&self, cx: &mut Context) -> Poll<Result<T, JoinError>>;
    fn is_done(&self) -> bool;
    fn abort(self: Arc<Self>);
    fn forget(&self);
}

impl<F, S> Join<F::Output> for Task<F, S>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    S: Schedule,
{
    fn poll_end(&self, cx: &mut Context) -> Poll<Result<F::Output, JoinError>> {
        let mut end = lock(&self.end);
        assert!(end.wanted, "a JoinHandle gives its result only once");
        if let Some(result) = end.result.take() {
            end.wanted = false;
            return Poll::Ready(result);
        }
        // Not even if the state is DONE already: that comes a moment before the result.
        let old = end.waiter.replace(cx.waker().clone());
        drop(end);
        drop(old); // may run somebody's code, so not under the lock
        Poll::Pending
    }

    fn is_done(&self) -> bool {
        self.state.load(Acquire) & STATE == DONE
    }

    fn abort(self: Arc<Self>) {
        self.cancel();
    }

    fn forget(&self) {
        let mut end = lock(&self.end);
        end.wanted = false;
        let rest = (end.result.take(), end.waiter.take());
        drop(end);
        drop(rest); // may run somebody's code, so not under the lock
    }
}

/// Waits for the result of a task. Without it, the task goes on by itself.
pub struct JoinHandle<T>(Arc<dyn Join<T>>);

impl<T> JoinHandle<T> {
    /// Ends the task the next time it stops to wait. Then waiting for it gives `Aborted`, unless it was faster.
    pub fn abort(&self) {
        self.0.clone().abort();
    }

    pub fn is_finished(&self) -> bool {
        self.0.is_done()
    }
}

impl<T> Future for JoinHandle<T> {
    type Output = Result<T, JoinError>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context) -> Poll<Self::Output> {
        self.0.poll_end(cx)
    }
}

impl<T> Drop for JoinHandle<T> {
    fn drop(&mut self) {
        self.0.forget();
    }
}

impl std::fmt::Debug for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            JoinError::Aborted => write!(f, "Aborted"),
            JoinError::Panicked(why) => {
                let text = why.downcast_ref::<&str>().copied();
                let text = text.or_else(|| why.downcast_ref::<String>().map(|s| s.as_str()));
                write!(f, "Panicked({:?})", text.unwrap_or("something that isn't a text"))
            }
        }
    }
}

impl std::fmt::Display for JoinError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            JoinError::Aborted => write!(f, "the task was aborted"),
            JoinError::Panicked(_) => write!(f, "the task panicked"),
        }
    }
}

impl std::error::Error for JoinError {}

/// The handle of a task that never began, because the runtime was about to end.
pub(crate) fn never<T: Send + 'static>() -> JoinHandle<T> {
    struct Never;
    impl<T> Join<T> for Never {
        fn poll_end(&self, _: &mut Context) -> Poll<Result<T, JoinError>> {
            Poll::Ready(Err(JoinError::Aborted))
        }
        fn is_done(&self) -> bool {
            true
        }
        fn abort(self: Arc<Self>) {}
        fn forget(&self) {}
    }
    JoinHandle(Arc::new(Never))
}

/// A new task. It's handed to the scheduler at once.
pub(crate) fn new<F, S>(id: u64, future: F, scheduler: Arc<S>) -> (TaskRef, JoinHandle<F::Output>)
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
    S: Schedule,
{
    let task = Arc::new(Task {
        id,
        state: AtomicU32::new(READY),
        future: UnsafeCell::new(Some(future)),
        end: Mutex::new(End { result: None, waiter: None, wanted: true }),
        scheduler: scheduler.clone(),
    });
    let all = TaskRef(task.clone());
    scheduler.schedule(all.clone());
    (all, JoinHandle(task))
}
