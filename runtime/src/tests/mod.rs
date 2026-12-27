#[cfg(every_order)]
mod every_order;
#[cfg(not(every_order))]
mod left;
#[cfg(not(every_order))]
mod queue;
#[cfg(not(every_order))]
mod reactor;
#[cfg(not(every_order))]
mod task;

use crate::sync::{Mutex, lock};
use crate::task::{Schedule, TaskRef};
use std::collections::VecDeque;
use std::sync::Arc;

/// A scheduler that's only a list. The test itself decides when something runs.
pub(crate) struct List {
    ready: Mutex<VecDeque<TaskRef>>,
    finished: Mutex<Vec<u64>>,
}

impl List {
    fn new() -> Arc<List> {
        Arc::new(List { ready: Mutex::new(VecDeque::new()), finished: Mutex::new(Vec::new()) })
    }

    /// Runs the first one. Is there none?
    fn run_one(&self) -> bool {
        let task = lock(&self.ready).pop_front();
        task.map(TaskRef::run).is_some()
    }

    fn run_all(&self) -> usize {
        std::iter::from_fn(|| self.run_one().then_some(())).count()
    }

    fn forget_all(&self) {
        let ready = std::mem::take(&mut *lock(&self.ready));
        drop(ready);
    }

    fn finished(&self) -> Vec<u64> {
        lock(&self.finished).clone()
    }
}

impl Schedule for List {
    fn schedule(&self, task: TaskRef) {
        lock(&self.ready).push_back(task);
    }

    fn finished(&self, id: u64) {
        lock(&self.finished).push(id);
    }
}
