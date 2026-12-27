//! A worker's own queue. Only its owner puts tasks in and takes them from the front, but others may steal half of them.

use crate::sync::{AtomicU32, AtomicU64, UnsafeCell};
use std::mem::MaybeUninit;
use std::sync::Arc;
use std::sync::atomic::Ordering::{AcqRel, Acquire, Relaxed, Release};

#[cfg(not(every_order))]
const PLACES: u32 = 256;
#[cfg(every_order)]
const PLACES: u32 = 4;

// ANCHOR: ring
struct Ring<T> {
    /// Two positions in one number, so that they change together: up to where thieves are *done* copying, and up to
    /// where tasks are *taken*. If they differ, a thief is at work.
    front: AtomicU64,
    /// Where the next one goes. Only the owner writes it.
    back: AtomicU32,
    places: Box<[UnsafeCell<MaybeUninit<T>>]>,
}
// ANCHOR_END: ring

// Positions only grow, and run over at the end of the number. So they're compared by their distance.

fn both(done: u32, taken: u32) -> u64 {
    (done as u64) << 32 | taken as u64
}

fn apart(front: u64) -> (u32, u32) {
    ((front >> 32) as u32, front as u32)
}

// SAFETY: a value is written by the owner and read by whoever has moved `front` over it, so by one thread each.
unsafe impl<T: Send> Sync for Ring<T> {}
unsafe impl<T: Send> Send for Ring<T> {}

impl<T> Ring<T> {
    /// SAFETY: the caller must have the right to this place: it's empty, and only the owner calls this.
    unsafe fn put(&self, at: u32, item: T) {
        self.places[(at % PLACES) as usize].with_mut(|p| unsafe { (*p).write(item) });
    }

    /// SAFETY: the caller has moved `front` over this place, and reads it once.
    unsafe fn get(&self, at: u32) -> T {
        self.places[(at % PLACES) as usize].with(|p| unsafe { (*p).assume_init_read() })
    }
}

/// The owner's side.
pub(crate) struct Local<T>(Arc<Ring<T>>);

/// The side for everybody else.
pub(crate) struct Stealer<T>(Arc<Ring<T>>);

pub(crate) fn queue<T>() -> (Local<T>, Stealer<T>) {
    queue_at(0)
}

pub(crate) fn queue_at<T>(start: u32) -> (Local<T>, Stealer<T>) {
    let ring = Arc::new(Ring {
        front: AtomicU64::new(both(start, start)),
        back: AtomicU32::new(start),
        places: (0..PLACES).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect(),
    });
    (Local(ring.clone()), Stealer(ring))
}

impl<T> Local<T> {
    // ANCHOR: push
    /// Puts it at the back. If there's no space, half of the queue goes to `overflow`, and then this one.
    pub fn push(&mut self, item: T, overflow: &mut dyn FnMut(T)) {
        let ring = &*self.0;
        let back = ring.back.load(Relaxed); // our own
        let mut front = ring.front.load(Acquire);
        loop {
            let (done, taken) = apart(front);
            if back.wrapping_sub(done) < PLACES {
                // SAFETY: thieves are done with this place, and nobody looks behind `back`.
                unsafe { ring.put(back, item) };
                ring.back.store(back.wrapping_add(1), Release);
                return;
            }
            if done != taken {
                // A thief is about to make space. No reason to wait for it.
                return overflow(item);
            }
            let half = taken.wrapping_add(PLACES / 2);
            match ring.front.compare_exchange(front, both(half, half), AcqRel, Acquire) {
                Ok(_) => {
                    for i in 0..PLACES / 2 {
                        // SAFETY: we've just moved `front` over them.
                        overflow(unsafe { ring.get(taken.wrapping_add(i)) });
                    }
                    return overflow(item);
                }
                Err(now) => front = now,
            }
        }
    }
    // ANCHOR_END: push

    pub fn pop(&mut self) -> Option<T> {
        let ring = &*self.0;
        let back = ring.back.load(Relaxed);
        let mut front = ring.front.load(Acquire);
        loop {
            let (done, taken) = apart(front);
            if taken == back {
                return None;
            }
            let next = taken.wrapping_add(1);
            let after = if done == taken { both(next, next) } else { both(done, next) };
            match ring.front.compare_exchange(front, after, AcqRel, Acquire) {
                // SAFETY: we've just moved `front` over it.
                Ok(_) => return Some(unsafe { ring.get(taken) }),
                Err(now) => front = now,
            }
        }
    }

    fn len(&self) -> u32 {
        let (done, _) = apart(self.0.front.load(Acquire));
        self.0.back.load(Relaxed).wrapping_sub(done)
    }
}

impl<T> Drop for Local<T> {
    fn drop(&mut self) {
        while self.pop().is_some() {}
    }
}

impl<T> Stealer<T> {
    // ANCHOR: steal
    /// Takes half of the tasks, puts them into the thief's own queue, and gives back one of them.
    pub fn steal_into(&self, into: &mut Local<T>) -> Option<T> {
        if into.len() > PLACES / 2 {
            return None; // no space, and nothing to complain about either
        }
        let ring = &*self.0;
        // First claim them...
        let mut front = ring.front.load(Acquire);
        let (first, count) = loop {
            let (done, taken) = apart(front);
            if done != taken {
                return None; // another thief is here already
            }
            let there = ring.back.load(Acquire).wrapping_sub(taken);
            if there == 0 {
                return None;
            }
            let count = there - there / 2;
            if there <= PLACES {
                let claimed = both(done, taken.wrapping_add(count));
                match ring.front.compare_exchange(front, claimed, AcqRel, Acquire) {
                    Ok(_) => break (taken, count),
                    Err(now) => front = now,
                }
            } else {
                front = ring.front.load(Acquire); // it was old, or there couldn't be so many
            }
        };
        // ...then copy...
        let back = into.0.back.load(Relaxed);
        for i in 0..count - 1 {
            // SAFETY: they're ours since the exchange, and `into` has space for half a queue.
            unsafe { into.0.put(back.wrapping_add(i), ring.get(first.wrapping_add(i))) };
        }
        let last = unsafe { ring.get(first.wrapping_add(count - 1)) };
        // ...and then say so. From now on, the owner may write into these places again.
        let mut front = ring.front.load(Acquire);
        loop {
            let (_, taken) = apart(front); // the owner may have taken more meanwhile
            match ring.front.compare_exchange(front, both(taken, taken), AcqRel, Acquire) {
                Ok(_) => break,
                Err(now) => front = now,
            }
        }
        into.0.back.store(back.wrapping_add(count - 1), Release);
        Some(last)
    }
    // ANCHOR_END: steal

    pub fn is_empty(&self) -> bool {
        let (_, taken) = apart(self.0.front.load(Acquire));
        self.0.back.load(Acquire) == taken
    }
}
