//! Everything that threads share, from `std` or from `loom`. With `--cfg every_order`, a test runs the same code in all orders
//! that the threads can take.

#[cfg(not(every_order))]
pub(crate) use std::sync::{
    Condvar, Mutex, MutexGuard,
    atomic::{AtomicU32, AtomicU64, AtomicUsize, fence},
};

#[cfg(every_order)]
pub(crate) use loom::sync::{
    Condvar, Mutex, MutexGuard,
    atomic::{AtomicU32, AtomicU64, AtomicUsize, fence},
};

#[cfg(every_order)]
pub(crate) use loom::cell::UnsafeCell;

/// The one from `loom` notices if two threads are inside at once, so ours has the same form.
#[cfg(not(every_order))]
#[derive(Debug)]
pub(crate) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);

#[cfg(not(every_order))]
impl<T> UnsafeCell<T> {
    pub fn new(value: T) -> UnsafeCell<T> {
        UnsafeCell(std::cell::UnsafeCell::new(value))
    }

    pub fn with<R>(&self, f: impl FnOnce(*const T) -> R) -> R {
        f(self.0.get())
    }

    pub fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
        f(self.0.get())
    }
}

/// A panic while somebody holds a lock is that task's problem. What we keep behind locks is always left in order.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Calls somebody's waker. If it panics, that's not the problem of whoever has the news.
pub(crate) fn wake(waker: std::task::Waker) {
    quietly(|| waker.wake());
}

/// Runs somebody's code, where a panic would hit the wrong one.
pub(crate) fn quietly(f: impl FnOnce()) {
    if let Err(panic) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        std::mem::forget(panic); // dropping it could panic again
    }
}

pub(crate) fn wait<'a, T>(alarm: &Condvar, guard: MutexGuard<'a, T>) -> MutexGuard<'a, T> {
    alarm.wait(guard).unwrap_or_else(|poisoned| poisoned.into_inner())
}
