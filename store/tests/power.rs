//! Pulling the plug. A random program works with the store until the power goes, at any moment, also while the store is being
//! opened again. Then it must have exactly the state after one of the commits: the last one that was confirmed, or a later one.
//!
//!     STORE_SEEDS=100000 cargo test --release --test power power_cuts      STORE_FIRST=1234 begins with that seed

mod common;
#[path = "common/power.rs"]
mod power;

use common::{Dice, within};
use power::Power;
use std::collections::BTreeMap;
use std::time::Duration;
use store::{Error, Options, Saving, Store, Tx, View, check};

type Map = BTreeMap<Vec<u8>, Vec<u8>>;

/// This key has the number of the commit. So we know which state we're looking at.
const NUMBER: &[u8] = b"number";

struct Program {
    power: Power,
    dice: Dice,
    /// The state after each commit
    states: Vec<Map>,
    /// The last one that must never be lost: it was confirmed, or somebody has seen it.
    safe: usize,
}

fn number(value: Option<Vec<u8>>) -> usize {
    value.map_or(0, |v| String::from_utf8(v).unwrap().parse().unwrap())
}

impl Program {
    fn new(seed: u64) -> Program {
        Program { power: Power::new(), dice: Dice::new(seed), states: vec![Map::new()], safe: 0 }
    }

    fn open(&mut self) -> Result<Store, Error> {
        let options = Options {
            cache_pages: 1 + self.dice.below(30),
            clear_at: 1 + self.dice.below(40) as u64,
            patience: Duration::ZERO,
        };
        Store::open_with(&self.power, "s", options)
    }

    /// What's in there must be one of the states.
    fn look(&mut self, view: &View) -> Result<usize, Error> {
        let n = number(view.get(NUMBER)?);
        let content: Map = view.range(..).collect::<Result<_, _>>()?;
        assert!(n < self.states.len() && content == self.states[n], "this isn't the state after commit {n}");
        Ok(n)
    }

    /// Adds some changes to this transaction, and a new state to the list.
    fn change(&mut self, tx: &mut Tx) -> Result<Map, Error> {
        let mut map = self.states.last().unwrap().clone();
        for _ in 0..self.dice.below(6) {
            let key = format!("{}", self.dice.below(60)).into_bytes();
            if self.dice.chance(0.65) {
                let most = if self.dice.chance(0.1) { 9000 } else { 300 };
                let length = self.dice.below(most);
                let value = self.dice.bytes(length);
                assert_eq!(tx.set(&key, &value)?, map.insert(key, value).is_none());
            } else {
                assert_eq!(tx.remove(&key)?, map.remove(&key).is_some());
            }
        }
        let n = self.states.len().to_string().into_bytes();
        tx.set(NUMBER, &n)?;
        map.insert(NUMBER.to_vec(), n);
        Ok(map)
    }

    /// Works until something fails, or until it has done enough.
    fn work(&mut self, store: &Store, steps: usize) -> Result<(), Error> {
        let mut waiting: Vec<(usize, Saving)> = Vec::new();
        let mut views: Vec<(View, usize)> = Vec::new();
        for _ in 0..steps {
            match self.dice.below(10) {
                0..5 => {
                    let mut tx = store.write()?;
                    let map = self.change(&mut tx)?;
                    if self.dice.chance(0.1) {
                        continue; // never happened
                    }
                    // From here on, it may be there after a power cut, even if this fails.
                    self.states.push(map);
                    waiting.push((self.states.len() - 1, tx.append()?));
                    if self.dice.chance(0.6) {
                        let at = self.dice.below(waiting.len());
                        let (n, saving) = waiting.swap_remove(at);
                        saving.wait()?;
                        self.safe = self.safe.max(n);
                    }
                }
                5 => waiting.clear(),
                6 => {
                    store.clear()?;
                }
                7 => {
                    let view = store.read()?;
                    let n = self.look(&view)?;
                    assert!(n >= self.safe, "it was confirmed, but nobody can see it");
                    self.safe = n; // now somebody has seen it
                    if self.dice.chance(0.3) {
                        views.push((view, n));
                    }
                }
                8 => views.clear(),
                _ => {
                    for (view, n) in &views {
                        assert_eq!(self.look(view)?, *n, "a view never changes");
                    }
                }
            }
        }
        Ok(())
    }

    /// Opens it again, and checks everything.
    fn back(&mut self) -> Result<Store, Error> {
        let store = self.open()?;
        let view = store.read()?;
        let n = self.look(&view)?;
        assert!(n >= self.safe, "commit {} was confirmed, and only {n} is there", self.safe);
        check::store(&view).unwrap();
        self.states.truncate(n + 1);
        self.safe = n;
        Ok(store)
    }

    fn cut(&mut self) {
        self.power = self.power.after_the_cut(&mut self.dice);
    }

    /// Opens it until it works. The power may go several times meanwhile.
    fn come_back(&mut self) -> Store {
        loop {
            if self.dice.chance(0.4) {
                self.power.cut_after(self.dice.below(12) as u64);
            }
            match self.back() {
                Ok(store) => return store,
                // Saving can fail while opening, too. Then somebody tries again.
                Err(Error::Io(_)) if !self.power.is_off() => continue,
                Err(e) => assert!(self.power.is_off(), "{e}"),
            }
            self.cut();
        }
    }
}

fn run(seed: u64) {
    let mut p = Program::new(seed);
    for _ in 0..1 + p.dice.below(4) {
        let store = p.come_back();
        let steps = 1 + p.dice.below(60);
        match p.dice.below(4) {
            0..2 => p.power.cut_after(p.dice.below(150) as u64),
            // Saving fails, and the program is started again, without a power cut. That may come later.
            2 => {
                p.power.fail_save(p.dice.below(40) as u64);
                if p.dice.chance(0.5) {
                    p.power.forgets_after_an_error();
                }
            }
            _ => {}
        }
        let result = p.work(&store, steps);
        if let Err(e) = &result
            && !p.power.is_off()
        {
            // From now on, nobody can write. But everybody can read.
            assert!(matches!(e, Error::Io(_) | Error::Broken), "{e}");
            assert_eq!(store.write().err(), Some(Error::Broken));
            let n = p.look(&store.read().unwrap()).unwrap();
            assert!(n >= p.safe);
        }
        drop(store);
        if p.power.is_off() || p.dice.chance(0.5) {
            p.cut();
        }
    }
    p.come_back();
}

fn setting(name: &str, default: u64) -> u64 {
    std::env::var(name).map_or(default, |n| n.parse().expect("a number"))
}

#[test]
fn power_cuts() {
    within(3000, || {
        let (first, count) = (setting("STORE_FIRST", 0), setting("STORE_SEEDS", 2000));
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
        std::thread::scope(|s| {
            for t in 0..threads {
                s.spawn(move || {
                    for seed in (first..first + count).filter(|s| s % threads == t) {
                        if std::panic::catch_unwind(|| run(seed)).is_err() {
                            panic!("seed {seed}");
                        }
                    }
                });
            }
        });
        println!("{count} programs from seed {first}: nothing lost, and nothing by half");
    })
}

/// A short program in which everything happens once
fn short(p: &mut Program) -> Result<(), Error> {
    let store = p.back()?;
    for n in 0..4 {
        for wait in [false, true] {
            let mut tx = store.write()?;
            let map = p.change(&mut tx)?;
            p.states.push(map);
            let saving = tx.append()?;
            if wait {
                saving.wait()?;
                p.safe = p.states.len() - 1;
            }
        }
        if n % 2 == 1 {
            store.clear()?;
        }
    }
    drop(store);
    p.back().map(drop)
}

#[test]
fn every_single_moment() {
    within(3000, || {
        let mut p = Program::new(7);
        short(&mut p).unwrap();
        let all = p.power.operations();
        assert!((20..200).contains(&all), "{all} operations");
        for at in 0..all {
            for dice in 0..200 {
                let mut p = Program::new(7);
                p.power.cut_after(at);
                assert!(short(&mut p).is_err() && p.power.is_off(), "operation {at} of {all}");
                p.dice = Dice::new(dice);
                p.cut();
                p.back().unwrap_or_else(|e| panic!("operation {at}, dice {dice}: {e}"));
            }
        }
    })
}

#[test]
fn saving_fails_once() {
    within(3000, || {
        let mut p = Program::new(7);
        short(&mut p).unwrap();
        for at in 0..p.power.saves() {
            for dice in 0..200 {
                let mut p = Program::new(7);
                p.power.fail_save(at);
                assert!(short(&mut p).is_err(), "save {at}: nobody has noticed");
                p.dice = Dice::new(dice);
                // First the program is started again, and then the power goes, perhaps during that.
                if dice % 2 == 0 {
                    p.power.cut_after(p.dice.below(8) as u64);
                }
                if let Err(e) = p.back() {
                    assert!(p.power.is_off(), "save {at}, dice {dice}: {e}");
                }
                p.cut();
                p.back().unwrap_or_else(|e| panic!("save {at}, dice {dice}: {e}"));
            }
        }
    })
}

#[test]
fn disk_is_full() {
    within(3000, || {
        let mut p = Program::new(7);
        p.power.full_after(u64::MAX);
        short(&mut p).unwrap();
        for space in (0..300_000).step_by(1237) {
            let mut p = Program::new(7);
            p.power.full_after(space);
            if short(&mut p).is_ok() {
                return assert!(space > 50_000);
            }
            // Somebody deletes something else, and then it goes on.
            p.power.full_after(u64::MAX);
            p.back().unwrap_or_else(|e| panic!("space for {space} bytes: {e}"));
        }
        panic!("it was never enough");
    })
}

#[test]
fn old_log_over_a_newer_tree() {
    within(3000, || {
        // The log begins again. Its new header is written, and right after that new entries. If the header weren't saved first, the
        // old one could survive, together with the first old entries behind it: an old state, which would be copied over a newer
        // one. So: nothing may be written into the log's entries as long as the header isn't saved.
        let power = Power::new();
        let options = || Options::default();
        let store = Store::open_with(&power, "s", options()).unwrap();
        let set = |n: u32| {
            let mut tx = store.write().unwrap();
            tx.set(NUMBER, n.to_string().as_bytes()).unwrap();
            tx.append().unwrap()
        };
        (1..=10).for_each(|n| set(n).wait().unwrap());
        assert!(store.clear().unwrap());
        // Not confirmed. Any of these may arrive, and the first one may not: then there are old ones in front of it.
        (11..=15).for_each(|n| drop(set(n)));
        for seed in 0..500 {
            let after = power.after_the_cut(&mut Dice::new(seed));
            let store = Store::open_with(&after, "s", options()).unwrap();
            let n = number(store.read().unwrap().get(NUMBER).unwrap());
            assert!((10..=15).contains(&n), "seed {seed}: {n}");
        }
    })
}

#[test]
fn what_was_read_is_safe() {
    within(3000, || {
        // A program writes, and is killed before it has saved. Linux still has everything. The next one opens the store, and
        // somebody reads. Whatever they've seen must be there after a power cut.
        for seed in 0..300 {
            let power = Power::new();
            let store = Store::open_with(&power, "s", Options::default()).unwrap();
            let mut tx = store.write().unwrap();
            tx.set(NUMBER, b"1").unwrap();
            drop(tx.append().unwrap());
            drop(store);
            let store = Store::open_with(&power, "s", Options::default()).unwrap();
            assert_eq!(number(store.read().unwrap().get(NUMBER).unwrap()), 1);
            let after = power.after_the_cut(&mut Dice::new(seed));
            let store = Store::open_with(&after, "s", Options::default()).unwrap();
            assert_eq!(number(store.read().unwrap().get(NUMBER).unwrap()), 1, "seed {seed}");
        }
    })
}

#[test]
fn the_simple_one() {
    // The store from chapter 1, on the same disk: saving fails, the program is started again, the power goes.
    use store::simple::Simple;
    within(3000, || {
        for seed in 0..20_000 {
            let (mut dice, mut power) = (Dice::new(seed), Power::new());
            let (mut confirmed, mut tried) = (0, 0);
            for _ in 0..1 + dice.below(4) {
                match dice.below(3) {
                    0 => power.cut_after(dice.below(20) as u64),
                    1 => power.fail_save(dice.below(6) as u64),
                    _ => {}
                }
                if let Ok(mut store) = Simple::open_with(&power, "s") {
                    let n = number(store.get(NUMBER).map(<[u8]>::to_vec));
                    assert!(
                        (confirmed..=tried).contains(&n),
                        "seed {seed}: {n}, but {confirmed} was confirmed"
                    );
                    (confirmed, tried) = (n, n); // somebody has seen it
                    for _ in 0..dice.below(8) {
                        tried += 1;
                        // Long ones, so that not all of them lie in the same page
                        let ok = store.set(b"filler", &vec![1; dice.below(9000)]).is_ok()
                            && store.set(NUMBER, tried.to_string().as_bytes()).is_ok();
                        if !ok {
                            break;
                        }
                        confirmed = tried;
                    }
                }
                if power.is_off() || dice.chance(0.5) {
                    power = power.after_the_cut(&mut dice);
                }
            }
        }
    })
}
