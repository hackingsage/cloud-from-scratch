//! The worker threads: where they find tasks, when they sleep, and how everything ends.

use crate::blocking::Pool;
use crate::idle::{Decision, Idle};
use crate::queue::{Local, Stealer, queue};
use crate::reactor::Reactor;
use crate::sync::{Mutex, lock, wake};
use crate::task::{self, JoinHandle, Schedule, TaskRef};
use crate::turns;
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::*};
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};
use std::time::Duration;

pub(crate) struct Shared {
    /// What comes from outside of the workers, and what doesn't fit into their own queues.
    queue: Mutex<VecDeque<TaskRef>>,
    /// Its length, to look at without a lock.
    queued: AtomicUsize,
    stealers: Box<[Stealer<TaskRef>]>,
    idle: Idle,
    pub reactor: Reactor,
    /// All that are alive, so that the end can find them. shortcut: one lock for all, split it if `spawn` gets slow
    tasks: Mutex<Tasks>,
    next: AtomicU64,
    /// There are no tasks any more, and there won't be any.
    over: AtomicBool,
    pub blocking: Arc<Pool>,
}

#[derive(Default)]
struct Tasks {
    alive: HashMap<u64, TaskRef>,
    closed: bool,
}

/// What this thread knows about its runtime.
struct Here {
    shared: Arc<Shared>,
    /// Only workers have one.
    own: Option<Local<TaskRef>>,
    /// Puts tasks into the queue without waking anybody, because the worker will do that itself in a moment.
    quiet: bool,
}

thread_local! {
    static HERE: RefCell<Option<Here>> = const { RefCell::new(None) };
}

/// The runtime that this thread belongs to.
pub(crate) fn current() -> Arc<Shared> {
    let here = HERE.try_with(|h| h.borrow().as_ref().map(|h| h.shared.clone())).ok().flatten();
    here.expect("there is no runtime on this thread. Call this inside of block_on")
}

impl Schedule for Shared {
    fn schedule(&self, task: TaskRef) {
        let mut task = Some(task);
        let mut quiet = false;
        let _ = HERE.try_with(|here| {
            if let Some(here) = here.borrow_mut().as_mut()
                && std::ptr::eq(&*here.shared, self)
                && let Some(own) = &mut here.own
                && let Some(task) = task.take()
            {
                own.push(task, &mut |task| self.push(task));
                quiet = here.quiet;
            }
        });
        if let Some(task) = task {
            self.push(task);
        }
        if !quiet {
            self.idle.call_one(|| self.reactor.interrupt());
        }
    }

    fn finished(&self, id: u64) {
        let mut tasks = lock(&self.tasks);
        let gone = tasks.alive.remove(&id);
        let over = tasks.closed && tasks.alive.is_empty();
        drop(tasks);
        drop(gone);
        if over {
            self.finish();
        }
    }
}

impl Shared {
    fn push(&self, task: TaskRef) {
        let mut queue = lock(&self.queue);
        queue.push_back(task);
        self.queued.store(queue.len(), Relaxed);
    }

    /// The next one from the shared queue. If `own` is empty, it takes a fair part of the others along.
    fn take(&self, own: &mut Local<TaskRef>, along: bool) -> Option<TaskRef> {
        if self.queued.load(Relaxed) == 0 {
            return None;
        }
        let mut queue = lock(&self.queue);
        let first = queue.pop_front();
        let part = if along { (queue.len() / self.stealers.len()).min(64) } else { 0 };
        let rest: Vec<TaskRef> = queue.drain(..part).collect();
        self.queued.store(queue.len(), Relaxed);
        drop(queue);
        rest.into_iter().for_each(|task| own.push(task, &mut |task| self.push(task)));
        first
    }

    fn work_in_sight(&self) -> bool {
        self.queued.load(Relaxed) > 0 || self.stealers.iter().any(|s| !s.is_empty())
    }

    fn finish(&self) {
        self.over.store(true, Release);
        // Whoever is just lying down looks at `over` once more. So: first say it, then call.
        self.idle.call_all(|| self.reactor.interrupt());
    }

    pub fn spawn<F>(self: &Arc<Self>, future: F) -> JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let id = self.next.fetch_add(1, Relaxed);
        let mut tasks = lock(&self.tasks);
        if tasks.closed {
            drop(tasks); // dropping the future may run somebody's code
            return task::never();
        }
        // Under the lock, because it may be done before we've written it down.
        let (task, handle) = task::new(id, future, self.clone());
        tasks.alive.insert(id, task);
        handle
    }
}

struct Worker {
    shared: Arc<Shared>,
    me: usize,
    searching: bool,
    /// We've just been at the reactor, and nobody may have taken our place.
    left_reactor: bool,
    random: u32,
    woken: Vec<Waker>,
}

fn with_own<R>(f: impl FnOnce(&mut Local<TaskRef>) -> R) -> R {
    HERE.with_borrow_mut(|h| f(h.as_mut().and_then(|h| h.own.as_mut()).expect("a worker has a queue")))
}

impl Worker {
    // ANCHOR: work
    fn work(mut self) {
        let mut count = 0u32;
        let mut greedy = false;
        while !self.shared.over.load(Acquire) {
            count = count.wrapping_add(1);
            // Now and then the others get their turn, even if our own queue never gets empty.
            let mut task = None;
            if greedy || count.is_multiple_of(61) {
                self.visit_reactor();
                task = with_own(|own| self.shared.take(own, false));
            }
            match task.or_else(|| self.find()) {
                Some(task) => {
                    self.hand_on();
                    turns::begin();
                    task.run();
                    greedy = turns::end(); // that took long, so others may be waiting already
                }
                None => self.rest(),
            }
        }
        if self.searching {
            self.shared.idle.stop_searching();
        }
    }
    // ANCHOR_END: work

    // ANCHOR: find
    fn find(&mut self) -> Option<TaskRef> {
        if let Some(task) = with_own(|own| own.pop().or_else(|| self.shared.take(own, true))) {
            return Some(task);
        }
        self.searching = self.searching || self.shared.idle.start_searching();
        if !self.searching {
            return None;
        }
        // Not always beginning with the same one, or all thieves would meet there.
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        let count = self.shared.stealers.len();
        let first = self.random as usize % count;
        let mut others = (0..count).map(|i| (first + i) % count).filter(|&i| i != self.me);
        with_own(|own| {
            others
                .find_map(|i| self.shared.stealers[i].steal_into(own))
                .or_else(|| self.shared.take(own, true))
        })
    }
    // ANCHOR_END: find

    // ANCHOR: hand_on
    /// We're about to be busy. If there's more to do, or nobody is at the reactor, then somebody else must get up.
    fn hand_on(&mut self) {
        let was_searching = std::mem::take(&mut self.searching);
        let left_reactor = std::mem::take(&mut self.left_reactor);
        let was_last = was_searching && self.shared.idle.stop_searching();
        if !was_last && !left_reactor {
            return;
        }
        crate::sync::fence(SeqCst);
        if self.shared.idle.nobody_sleeps() {
            return;
        }
        if self.shared.work_in_sight() || !self.shared.reactor.is_held() {
            self.shared.idle.call_one(|| self.shared.reactor.interrupt());
        }
    }
    // ANCHOR_END: hand_on

    // ANCHOR: rest
    /// There's nothing to do. One of the sleeping workers waits at the reactor, the others in their beds.
    fn rest(&mut self) {
        let shared = self.shared.clone();
        let mut turn = None;
        let searching = std::mem::take(&mut self.searching);
        let decision = shared.idle.lie_down(self.me, searching, || {
            turn = shared.reactor.try_hold();
            !shared.work_in_sight() && !shared.over.load(Acquire)
        });
        if let Decision::StayUp { searching } = decision {
            self.searching = searching;
            self.left_reactor = turn.is_some(); // somebody may have found it taken, and gone to bed
            return;
        }
        let Some(turn) = turn else {
            shared.idle.sleep(self.me);
            self.searching = true;
            return;
        };
        if shared.idle.go_to_reactor(self.me) {
            turn.wait(None, &mut self.woken);
        }
        drop(turn);
        self.searching = shared.idle.get_up(self.me);
        self.left_reactor = true;
        self.wake_them();
    }
    // ANCHOR_END: rest

    /// Has something happened outside? Doesn't wait for it.
    fn visit_reactor(&mut self) {
        let shared = self.shared.clone();
        if let Some(turn) = shared.reactor.try_hold() {
            turn.wait(Some(Duration::ZERO), &mut self.woken);
            drop(turn);
            self.left_reactor = true;
            self.wake_them();
        }
    }

    /// They all land in our own queue. `hand_on` calls somebody for them, once.
    fn wake_them(&mut self) {
        let quiet = |on| HERE.with_borrow_mut(|h| h.as_mut().expect("a worker").quiet = on);
        quiet(true);
        self.woken.drain(..).for_each(wake);
        quiet(false);
    }
}

/// Starts a runtime.
pub struct Builder {
    threads: usize,
}

impl Default for Builder {
    fn default() -> Builder {
        Builder::new()
    }
}

impl Builder {
    /// One worker thread for each processor.
    pub fn new() -> Builder {
        Builder { threads: thread::available_parallelism().map_or(1, |n| n.get()) }
    }

    /// How many worker threads. The one that calls `block_on` comes on top.
    pub fn threads(mut self, count: usize) -> Builder {
        assert!(count > 0, "a runtime needs at least one worker thread");
        self.threads = count;
        self
    }

    /// See [`block_on`].
    pub fn block_on<F: Future>(self, future: F) -> F::Output {
        assert!(HERE.with_borrow(|h| h.is_none()), "block_on inside of a runtime. Use .await, or spawn");
        let (owners, stealers): (Vec<_>, Vec<_>) = (0..self.threads).map(|_| queue()).unzip();
        let shared = Arc::new(Shared {
            queue: Mutex::new(VecDeque::new()),
            queued: AtomicUsize::new(0),
            stealers: stealers.into(),
            idle: Idle::new(self.threads),
            reactor: Reactor::new().expect("a runtime needs epoll"),
            tasks: Mutex::new(Tasks::default()),
            next: AtomicU64::new(0),
            over: AtomicBool::new(false),
            blocking: Pool::new(),
        });
        let mut end = End { shared: shared.clone(), workers: Vec::new() };
        for (me, own) in owners.into_iter().enumerate() {
            let shared = shared.clone();
            let work = move || {
                let own = Some(own);
                HERE.set(Some(Here { shared: shared.clone(), own, quiet: false }));
                let random = 0x9E37_79B9u32.wrapping_mul(me as u32 + 1);
                Worker { shared, me, searching: false, left_reactor: false, random, woken: Vec::new() }
                    .work();
                HERE.take();
            };
            let worker = thread::Builder::new().name(format!("worker {me}")).spawn(work);
            end.workers.push(worker.expect("a runtime needs its threads"));
        }
        HERE.set(Some(Here { shared, own: None, quiet: false }));
        run_here(future)
    }
}

/// Runs this future on the current thread, and everything that it spawns on worker threads. When the future is done,
/// all tasks that are still alive are dropped.
pub fn block_on<F: Future>(future: F) -> F::Output {
    Builder::new().block_on(future)
}

/// Runs this future by itself, next to the others. Panics outside of `block_on`, and that includes the threads of
/// [`unblock`](crate::unblock).
pub fn spawn<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    current().spawn(future)
}

/// `block_on`'s own future isn't a task. So its waker wakes the thread.
struct Unpark {
    thread: Thread,
    woken: AtomicBool,
}

impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        if !self.woken.swap(true, AcqRel) {
            self.thread.unpark();
        }
    }
}

fn run_here<F: Future>(future: F) -> F::Output {
    let unpark = Arc::new(Unpark { thread: thread::current(), woken: AtomicBool::new(false) });
    let waker = Waker::from(unpark.clone());
    let mut future = pin!(future);
    loop {
        turns::begin();
        if let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return result;
        }
        while !unpark.woken.swap(false, AcqRel) {
            thread::park();
        }
    }
}

/// Runs when `block_on` returns, also because of a panic.
struct End {
    shared: Arc<Shared>,
    workers: Vec<thread::JoinHandle<()>>,
}

impl Drop for End {
    // ANCHOR: end
    fn drop(&mut self) {
        let alive: Vec<TaskRef> = {
            let mut tasks = lock(&self.shared.tasks);
            tasks.closed = true;
            tasks.alive.values().cloned().collect()
        };
        if alive.is_empty() {
            self.shared.finish();
        }
        // Each of them is dropped by a worker. The last one says that it's over.
        alive.iter().for_each(TaskRef::cancel);
        drop(alive);
        let results: Vec<_> = self.workers.drain(..).map(|w| w.join()).collect();
        self.shared.blocking.close(); // drops what hasn't begun, and that may still want to `spawn`
        self.shared.reactor.close();
        HERE.take();
        turns::end();
        // A worker never panics. If it does, it's our mistake, and shouldn't be hidden.
        if let Some(panic) = results.into_iter().find_map(Result::err)
            && !thread::panicking()
        {
            std::panic::resume_unwind(panic);
        }
    }
    // ANCHOR_END: end
}
