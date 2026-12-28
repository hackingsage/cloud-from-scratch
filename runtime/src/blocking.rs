//! Threads for work that blocks: files, looking up names, long calculations.

use crate::scheduler::current;
use crate::task::{self, JoinHandle, Schedule, TaskRef};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::thread;
use std::time::Duration;

const MOST_THREADS: usize = 64;
const PATIENCE: Duration = Duration::from_secs(10);

pub(crate) struct Pool {
    state: Mutex<State>,
    work: Condvar,
    myself: Weak<Pool>,
}

#[derive(Default)]
struct State {
    jobs: VecDeque<TaskRef>,
    /// Threads that wait for a job.
    free: usize,
    threads: HashMap<u64, thread::JoinHandle<()>>,
    next: u64,
    closed: bool,
}

impl Pool {
    pub fn new() -> Arc<Pool> {
        Arc::new_cyclic(|myself| Pool {
            state: Mutex::default(),
            work: Condvar::new(),
            myself: myself.clone(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    // ANCHOR: work
    fn work(&self, me: u64) {
        let mut state = self.lock();
        loop {
            if let Some(job) = state.jobs.pop_front() {
                drop(state);
                job.run(); // catches panics
                state = self.lock();
                continue;
            }
            if state.closed {
                return;
            }
            state.free += 1;
            let (back, waited) =
                self.work.wait_timeout(state, PATIENCE).unwrap_or_else(|poisoned| poisoned.into_inner());
            state = back;
            state.free -= 1;
            if waited.timed_out() && state.jobs.is_empty() && !state.closed {
                state.threads.remove(&me); // nobody needs to wait for us
                return;
            }
        }
    }
    // ANCHOR_END: work

    /// Waits for the work that has begun. The rest is dropped.
    pub fn close(&self) {
        let mut state = self.lock();
        state.closed = true;
        let jobs = std::mem::take(&mut state.jobs);
        let threads = std::mem::take(&mut state.threads);
        drop(state);
        self.work.notify_all();
        jobs.into_iter().for_each(refuse);
        threads.into_values().for_each(|t| drop(t.join()));
    }
}

/// Whoever waits for it gets `Aborted`.
fn refuse(job: TaskRef) {
    job.cancel();
    job.run();
}

impl Schedule for Pool {
    fn schedule(&self, job: TaskRef) {
        let mut state = self.lock();
        if state.closed {
            drop(state);
            return refuse(job);
        }
        state.jobs.push_back(job);
        if state.jobs.len() <= state.free {
            return self.work.notify_one();
        }
        if state.threads.len() < MOST_THREADS {
            let me = state.next;
            state.next += 1;
            let pool = self.myself.upgrade().expect("somebody has just called us");
            let thread = thread::Builder::new().name(format!("blocking {me}")).spawn(move || pool.work(me));
            match thread {
                Ok(thread) => drop(state.threads.insert(me, thread)),
                // The others will do it. If there are none, nobody ever would.
                Err(e) => assert!(!state.threads.is_empty(), "no thread for blocking work: {e}"),
            }
        }
    }

    fn finished(&self, _: u64) {}
}

/// Runs this on a thread where it may block, or calculate for as long as it likes. Once it has begun, it can't be stopped:
/// `abort` comes too late then, and the end of the runtime waits for it.
///
/// These threads don't belong to the runtime. So `spawn` and `sleep` panic in there. A channel works.
pub fn unblock<T, F>(f: F) -> JoinHandle<T>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    task::new(0, async move { f() }, current().blocking.clone()).1
}
