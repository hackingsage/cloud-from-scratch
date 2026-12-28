//! Who sleeps, who looks for work, and who wakes whom. The one rule: as long as there's work, somebody is awake for it.

use crate::sync::{AtomicUsize, Condvar, Mutex, fence, lock, wait};
use std::sync::atomic::Ordering::{AcqRel, Relaxed, SeqCst};

pub(crate) struct Idle {
    /// As many as in `sleepers`, to look at without a lock.
    asleep: AtomicUsize,
    /// They're awake without having work. While there's one, nobody else has to be woken: it will find the new task.
    searching: AtomicUsize,
    sleepers: Mutex<Vec<usize>>,
    beds: Box<[Bed]>,
}

struct Bed {
    state: Mutex<State>,
    alarm: Condvar,
}

#[derive(PartialEq, Clone, Copy)]
enum State {
    Awake,
    InBed,
    AtReactor,
    Called,
}

#[derive(PartialEq, Debug)]
pub(crate) enum Decision {
    Sleep,
    /// There's work after all. `searching`: we've been called meanwhile, so we count as somebody who searches.
    StayUp {
        searching: bool,
    },
}

impl Idle {
    pub fn new(workers: usize) -> Idle {
        let bed = || Bed { state: Mutex::new(State::Awake), alarm: Condvar::new() };
        Idle {
            asleep: AtomicUsize::new(0),
            searching: AtomicUsize::new(0),
            sleepers: Mutex::new(Vec::new()),
            beds: (0..workers).map(|_| bed()).collect(),
        }
    }

    // ANCHOR: lie_down
    /// First say that we sleep, then look once more. In the other order, a task that comes in between is lost: we
    /// haven't seen it, and whoever brought it hasn't seen that we sleep.
    pub fn lie_down(&self, me: usize, searching: bool, mut nothing_to_do: impl FnMut() -> bool) -> Decision {
        {
            let mut sleepers = lock(&self.sleepers);
            sleepers.push(me);
            self.asleep.store(sleepers.len(), Relaxed);
        }
        if searching {
            self.searching.fetch_sub(1, AcqRel);
        }
        fence(SeqCst);
        if nothing_to_do() { Decision::Sleep } else { Decision::StayUp { searching: self.get_up(me) } }
    }

    /// There's a new task, and it's already where everybody can see it. Wakes somebody, if that's necessary.
    pub fn call_one(&self, ring: impl FnOnce()) {
        fence(SeqCst);
        if self.searching.load(Relaxed) > 0 || self.asleep.load(Relaxed) == 0 {
            return;
        }
        let me = {
            let mut sleepers = lock(&self.sleepers);
            if self.searching.load(Relaxed) > 0 {
                return;
            }
            let Some(me) = sleepers.pop() else { return };
            self.asleep.store(sleepers.len(), Relaxed);
            self.searching.fetch_add(1, AcqRel); // for the one we wake, or the next caller would wake another one
            me
        };
        self.call(me, ring);
    }
    // ANCHOR_END: lie_down

    /// For the end.
    pub fn call_all(&self, ring: impl Fn()) {
        let all = {
            let mut sleepers = lock(&self.sleepers);
            self.asleep.store(0, Relaxed);
            self.searching.fetch_add(sleepers.len(), AcqRel);
            std::mem::take(&mut *sleepers)
        };
        all.into_iter().for_each(|me| self.call(me, &ring));
    }

    fn call(&self, me: usize, ring: impl FnOnce()) {
        let bed = &self.beds[me];
        let before = std::mem::replace(&mut *lock(&bed.state), State::Called);
        match before {
            State::AtReactor => ring(),
            _ => bed.alarm.notify_one(),
        }
    }

    /// After `lie_down` said `Sleep`: until somebody calls. From then on we're searching.
    pub fn sleep(&self, me: usize) {
        let bed = &self.beds[me];
        let mut state = lock(&bed.state);
        if *state != State::Called {
            *state = State::InBed;
        }
        while *state != State::Called {
            state = wait(&bed.alarm, state);
        }
        *state = State::Awake;
    }

    /// After `lie_down` said `Sleep`: `true` if we may wait at the reactor. Whoever calls us then has to ring.
    pub fn go_to_reactor(&self, me: usize) -> bool {
        let mut state = lock(&self.beds[me].state);
        if *state == State::Called {
            return false;
        }
        *state = State::AtReactor;
        true
    }

    /// We're up again without having waited for a call. Has somebody called us all the same? Then we're searching.
    pub fn get_up(&self, me: usize) -> bool {
        {
            let mut sleepers = lock(&self.sleepers);
            if let Some(at) = sleepers.iter().position(|&s| s == me) {
                sleepers.remove(at);
                self.asleep.store(sleepers.len(), Relaxed);
                drop(sleepers);
                *lock(&self.beds[me].state) = State::Awake;
                return false;
            }
        }
        // Somebody has crossed us off the list. The call itself may still be on its way.
        self.sleep(me);
        true
    }

    /// Not more than half of the workers search at once. They would only disturb each other.
    pub fn start_searching(&self) -> bool {
        if 2 * self.searching.load(Relaxed) >= self.beds.len() {
            return false;
        }
        self.searching.fetch_add(1, AcqRel);
        true
    }

    /// We've found something. Whoever is the last to search must see to it that the rest is found, too: meanwhile,
    /// nobody has been called because of us.
    pub fn stop_searching(&self) -> bool {
        self.searching.fetch_sub(1, AcqRel) == 1
    }

    pub fn nobody_sleeps(&self) -> bool {
        self.asleep.load(Relaxed) == 0
    }
}
