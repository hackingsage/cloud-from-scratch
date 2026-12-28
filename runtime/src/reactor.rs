//! The place where a worker sleeps if it waits for the world outside: for files, with `epoll`, and for a certain time.

use crate::sys::{Doorbell, Epoll, Happened, NOTHING};
use std::collections::{BTreeMap, HashMap};
use std::io;
use std::os::fd::BorrowedFd;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::{Context, Poll, Waker, ready};
use std::time::{Duration, Instant};

const DOORBELL: u64 = u64::MAX;

pub(crate) struct Reactor {
    epoll: Epoll,
    doorbell: Doorbell,
    held: AtomicBool,
    /// For files and timers. A number is never used twice, so news about a file that's gone can't reach another one.
    next: AtomicU64,
    files: Mutex<HashMap<u64, Arc<File>>>,
    /// shortcut: each change costs a search. A timer wheel would be cheaper with hundreds of thousands
    timers: Mutex<BTreeMap<(Instant, u64), Waker>>,
    /// The runtime has ended, and nobody will ever wait here again.
    closed: AtomicBool,
}

/// What we know about a file that somebody waits for.
pub(crate) struct File {
    number: u64,
    directions: [Mutex<Direction>; 2],
}

pub(crate) const READ: usize = 0;
pub(crate) const WRITE: usize = 1;

#[derive(Default)]
struct Direction {
    /// How often Linux has told us something new.
    news: u64,
    /// We've seen that there's nothing to read, or no space to write. It stays so until there's news.
    nothing: bool,
    /// The other side is gone. There won't be any more news, so from now on we always try.
    over: bool,
    waiting: Vec<(u64, Waker)>,
}

/// What we keep behind these locks is always in order, even if somebody's waker panics.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only one at a time waits here.
pub(crate) struct Turn<'a>(&'a Reactor);

impl Reactor {
    pub fn new() -> io::Result<Reactor> {
        let epoll = Epoll::new()?;
        let doorbell = Doorbell::new(&epoll, DOORBELL)?;
        Ok(Reactor {
            epoll,
            doorbell,
            held: AtomicBool::new(false),
            next: AtomicU64::new(1),
            files: Mutex::default(),
            timers: Mutex::default(),
            closed: AtomicBool::new(false),
        })
    }

    pub fn try_hold(&self) -> Option<Turn<'_>> {
        // Not `then_some`: that would build a Turn in any case, and dropping it opens the reactor for others.
        (!self.held.swap(true, AcqRel)).then(|| Turn(self))
    }

    pub fn is_held(&self) -> bool {
        self.held.load(Relaxed)
    }

    /// Whoever waits here comes back at once, or as soon as it tries to wait.
    pub fn interrupt(&self) {
        self.doorbell.ring();
    }

    /// For something that needs a name of its own.
    pub fn number(&self) -> u64 {
        self.next.fetch_add(1, Relaxed)
    }

    // ---- Timers ----

    pub fn new_timer(&self, at: Instant) -> (Instant, u64) {
        (at, self.number())
    }

    // ANCHOR: set_timer
    pub fn set_timer(&self, key: (Instant, u64), waker: &Waker) {
        let mut timers = lock(&self.timers);
        let before = timers.insert(key, waker.clone());
        let is_first = timers.first_key_value().is_some_and(|(first, _)| *first == key);
        drop(timers);
        // Whoever waits at the reactor has set its alarm for a later time.
        if is_first && before.is_none() && self.is_held() {
            self.interrupt();
        }
    }
    // ANCHOR_END: set_timer

    pub fn remove_timer(&self, key: (Instant, u64)) {
        let gone = lock(&self.timers).remove(&key);
        drop(gone); // the last waker of a task may drop the whole task, so not under the lock
    }

    // ---- Files ----

    pub fn add(&self, fd: BorrowedFd) -> io::Result<Arc<File>> {
        let file = Arc::new(File { number: self.number(), directions: Default::default() });
        lock(&self.files).insert(file.number, file.clone());
        // Edge-triggered: Linux tells us only about changes. Then we needn't ask it for each wait.
        let events = libc::EPOLLIN | libc::EPOLLOUT | libc::EPOLLRDHUP | libc::EPOLLET;
        if let Err(e) = self.epoll.add(fd, events, file.number) {
            lock(&self.files).remove(&file.number);
            return Err(e);
        }
        Ok(file)
    }

    pub fn remove(&self, file: &File, fd: BorrowedFd) {
        // Closing it isn't enough: as long as somebody has a copy, Linux would go on watching it.
        let _ = self.epoll.remove(fd);
        lock(&self.files).remove(&file.number);
    }

    // ANCHOR: poll_file
    /// Tries, and if it would block, waits for news. `name` tells those apart who wait for the same direction.
    /// `was_all`: this result means that the next try would block for sure.
    pub fn poll_file<R>(
        &self,
        file: &File,
        direction: usize,
        name: u64,
        cx: &mut Context,
        mut try_it: impl FnMut() -> io::Result<R>,
        was_all: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        ready!(crate::turns::poll_budget(cx));
        let direction = &file.directions[direction];
        loop {
            let (news, nothing) = {
                let direction = lock(direction);
                (direction.news, direction.nothing)
            };
            if !nothing {
                match try_it() {
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Ok(result) => {
                        if was_all(&result) {
                            let mut direction = lock(direction);
                            direction.nothing = direction.news == news && !direction.over;
                        }
                        return Poll::Ready(Ok(result));
                    }
                    Err(e) => return Poll::Ready(Err(e)),
                }
            }
            let mut direction = lock(direction);
            if direction.news != news {
                continue; // something has happened between trying and now, and nobody will tell us again
            }
            direction.nothing = !direction.over;
            if self.closed.load(Acquire) {
                return Poll::Ready(Err(io::Error::other("the runtime of this file has ended")));
            }
            let mut old = Some(cx.waker().clone());
            match direction.waiting.iter_mut().find(|(n, _)| *n == name) {
                Some((_, place)) => old = Some(std::mem::replace(place, cx.waker().clone())),
                None => direction.waiting.extend(old.take().map(|waker| (name, waker))),
            }
            drop(direction);
            crate::turns::give_back();
            drop(old); // as with the timers: not under the lock
            return Poll::Pending;
        }
    }
    // ANCHOR_END: poll_file

    /// How many files and timers there are. Afterwards, there should be none.
    #[cfg(test)]
    pub fn left(&self) -> (usize, usize) {
        (lock(&self.files).len(), lock(&self.timers).len())
    }

    /// How many tasks wait for a file.
    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        lock(&self.files).values().flat_map(|f| &f.directions).map(|d| lock(d).waiting.len()).sum()
    }

    // ---- The end ----

    /// Nobody will wait here any more. Whoever still wants something from us gets to know that.
    pub fn close(&self) {
        self.closed.store(true, Release);
        let files: Vec<_> = lock(&self.files).values().cloned().collect();
        let mut wakers = Vec::new();
        for file in files {
            file.something_new(READ, true, &mut wakers);
            file.something_new(WRITE, true, &mut wakers);
        }
        wakers.extend(std::mem::take(&mut *lock(&self.timers)).into_values());
        wakers.into_iter().for_each(crate::sync::wake);
    }
}

impl File {
    fn something_new(&self, direction: usize, over: bool, woken: &mut Vec<Waker>) {
        let mut direction = lock(&self.directions[direction]);
        direction.news += 1;
        direction.nothing = false;
        direction.over |= over;
        woken.extend(direction.waiting.drain(..).map(|(_, waker)| waker));
    }

    /// Whoever waited under this name doesn't any more.
    pub fn forget(&self, direction: usize, name: u64) {
        let mut direction = lock(&self.directions[direction]);
        let at = direction.waiting.iter().position(|(n, _)| *n == name);
        let gone = at.map(|at| direction.waiting.swap_remove(at));
        drop(direction);
        drop(gone);
    }
}

impl Turn<'_> {
    // ANCHOR: wait
    /// Waits until something happens, and collects who has to be told. `None` is without a limit.
    pub fn wait(&self, longest: Option<Duration>, woken: &mut Vec<Waker>) {
        let reactor = self.0;
        let next =
            lock(&reactor.timers).keys().next().map(|(at, _)| at.saturating_duration_since(Instant::now()));
        let longest = [longest, next].into_iter().flatten().min();
        let mut space: [Happened; 256] = [NOTHING; 256];
        let events = reactor.epoll.wait(&mut space, longest).expect("epoll_wait");
        if !events.is_empty() {
            let files = lock(&reactor.files);
            for event in events {
                let (number, what) = (event.u64, event.events as libc::c_int);
                if number == DOORBELL {
                    reactor.doorbell.answer();
                }
                let Some(file) = files.get(&number) else { continue };
                // After an error or a hang-up, both directions must try, to find out about it.
                let broken = what & (libc::EPOLLHUP | libc::EPOLLERR) != 0;
                let ended = what & libc::EPOLLRDHUP != 0;
                if broken || ended || what & libc::EPOLLIN != 0 {
                    file.something_new(READ, broken || ended, woken);
                }
                if broken || what & libc::EPOLLOUT != 0 {
                    file.something_new(WRITE, broken, woken);
                }
            }
        }
        let mut timers = lock(&reactor.timers);
        if !timers.is_empty() {
            let later = timers.split_off(&(Instant::now(), u64::MAX));
            woken.extend(std::mem::replace(&mut *timers, later).into_values());
        }
    }
    // ANCHOR_END: wait
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.held.store(false, Release);
    }
}
