//! Many threads at once: readers next to a writer, and a log that begins again under their feet.

mod common;
#[path = "common/power.rs"]
mod power;

use common::{Dice, fresh, within};
use power::Power;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use store::disk::{Disk, File, Folder};
use store::{Error, Options, Store, View, check};

const MS: Duration = Duration::from_millis(1);

fn set(store: &Store, key: &str, value: &str) {
    let mut tx = store.write().unwrap();
    tx.set(key.as_bytes(), value.as_bytes()).unwrap();
    tx.commit().unwrap();
}

fn get(view: &View, key: &str) -> Option<String> {
    view.get(key.as_bytes()).unwrap().map(|v| String::from_utf8(v).unwrap())
}

/// A disk that does something in the middle of each save
struct During {
    disk: Box<dyn Disk>,
    what: Arc<dyn Fn() + Send + Sync>,
}

struct DuringFile(Arc<dyn File>, Arc<dyn Fn() + Send + Sync>);

impl Disk for During {
    fn open(&self, name: &str) -> io::Result<Arc<dyn File>> {
        Ok(Arc::new(DuringFile(self.disk.open(name)?, self.what.clone())))
    }
    fn save_folder(&self) -> io::Result<()> {
        self.disk.save_folder()
    }
}

impl File for DuringFile {
    fn read_at(&self, space: &mut [u8], at: u64) -> io::Result<usize> {
        self.0.read_at(space, at)
    }
    fn write_at(&self, data: &[u8], at: u64) -> io::Result<()> {
        self.0.write_at(data, at)
    }
    fn save(&self) -> io::Result<()> {
        self.0.save()?;
        (self.1)();
        Ok(())
    }
    fn length(&self) -> io::Result<u64> {
        self.0.length()
    }
    fn cut(&self, length: u64) -> io::Result<()> {
        self.0.cut(length)
    }
}

#[test]
fn written_while_saving() {
    // While the first one is being saved, a second one comes into the log. That one isn't on the disk yet.
    let later: Arc<Mutex<Option<Store>>> = Arc::default();
    let store = later.clone();
    let what = Arc::new(move || {
        if let Some(store) = store.lock().unwrap().take() {
            let mut tx = store.write().unwrap();
            tx.set(b"second", b"yes").unwrap();
            drop(tx.append().unwrap());
        }
    });
    let disk = During { disk: Box::new(Power::new()), what };
    let store = Store::open_with(&disk, "s", Options::default()).unwrap();
    *later.lock().unwrap() = Some(store.clone());
    set(&store, "first", "yes");
    let view = store.read().unwrap();
    assert_eq!((get(&view, "first"), get(&view, "second")), (Some("yes".into()), None));
    set(&store, "third", "yes");
    assert_eq!(get(&store.read().unwrap(), "second"), Some("yes".into()));
}

#[test]
fn a_view_never_changes() {
    for clear_first in [false, true] {
        let store =
            Store::open_with(&Power::new(), "s", Options { patience: MS, ..Options::default() }).unwrap();
        let value = "x".repeat(200);
        (0..100).for_each(|n| set(&store, &format!("{n}"), &value));
        if clear_first {
            assert!(store.clear().unwrap()); // now it reads from the tree's file, and not from the log
        }
        let view = store.read().unwrap();
        let before: Vec<_> = view.range(..).map(Result::unwrap).collect();
        if !clear_first {
            // It sees everything that there is, so the log may begin again under it.
            assert!(store.clear().unwrap());
        }
        for round in 0..20 {
            (0..100).for_each(|n| set(&store, &format!("{n}"), &format!("{round}")));
            let mut tx = store.write().unwrap();
            (0..50).for_each(|n| _ = tx.remove(format!("{n}").as_bytes()).unwrap());
            tx.commit().unwrap();
            assert!(!store.clear().unwrap(), "somebody still needs the old pages");
            assert!(view.range(..).map(Result::unwrap).eq(before.iter().cloned()), "round {round}");
            check::store(&view).unwrap();
        }
        drop(view);
        assert!(store.clear().unwrap());
        check::store(&store.read().unwrap()).unwrap();
    }
}

#[test]
fn a_view_that_never_ends() {
    let store = Store::open_with(
        &Power::new(),
        "s",
        Options { clear_at: 20, patience: 20 * MS, ..Options::default() },
    )
    .unwrap();
    set(&store, "a", "old");
    let view = store.read().unwrap();
    let begin = Instant::now();
    (0..1000).for_each(|n| set(&store, "a", &format!("{n}")));
    // It tries in vain now and then, but not at each commit.
    assert!(begin.elapsed() < 3000 * MS, "{:?}", begin.elapsed());
    assert!(store.log_pages() >= 1000, "the log must grow");
    assert_eq!(get(&view, "a"), Some("old".into()));
    drop(view);
    (0..40).for_each(|n| set(&store, "a", &format!("{n}")));
    assert!(store.log_pages() < 50, "and begins again when it's gone: {}", store.log_pages());
}

#[test]
fn overlapping_views() {
    // There's always one, but none for long.
    within(300, || {
        let path = fresh("overlapping_views");
        let store =
            Store::open_with(&Folder::new(&path), "s", Options { clear_at: 50, ..Options::default() })
                .unwrap();
        let (over, open, gaps) = (AtomicBool::new(false), AtomicU64::new(0), AtomicU64::new(0));
        thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while !over.load(SeqCst) {
                        let view = store.read().unwrap();
                        open.fetch_add(1, SeqCst);
                        thread::sleep(5 * MS);
                        gaps.fetch_add((open.fetch_sub(1, SeqCst) == 1) as u64, SeqCst);
                        drop(view);
                    }
                });
            }
            let mut longest = 0;
            for n in 0..600 {
                set(&store, "a", &format!("{n}"));
                longest = longest.max(store.log_pages());
            }
            over.store(true, SeqCst);
            assert!(longest < 120, "the log has had {longest} pages");
        });
    })
}

/// Tells the other threads if this one fails. Otherwise, they'd wait for it.
struct Failed<'a>(&'a AtomicBool);

impl Drop for Failed<'_> {
    fn drop(&mut self) {
        self.0.fetch_or(thread::panicking(), SeqCst);
    }
}

#[test]
fn the_sum_never_changes() {
    const ACCOUNTS: usize = 200;
    within(300, || {
        let options = Options { cache_pages: 8, clear_at: 20, patience: 10 * MS };
        let store = Store::open_with(&Folder::new(&fresh("the_sum_never_changes")), "s", options).unwrap();
        let key = |n: usize| format!("account {n:04}").into_bytes();
        let mut tx = store.write().unwrap();
        // With long names, so that there are many pages
        (0..ACCOUNTS)
            .for_each(|n| _ = tx.set(&key(n), &[&100u64.to_le_bytes()[..], &[7; 300]].concat()).unwrap());
        tx.commit().unwrap();
        let amount = |v: Vec<u8>| u64::from_le_bytes(v[..8].try_into().unwrap());
        let (moves, looks) = (AtomicU64::new(0), AtomicU64::new(0));
        // Not for so many seconds: if something else writes a lot, the disk may do nothing for half a minute.
        let failed = AtomicBool::new(false);
        let goes_on = || !failed.load(SeqCst) && (moves.load(SeqCst) < 3000 || looks.load(SeqCst) < 3000);
        thread::scope(|s| {
            for t in 0..4 {
                let (store, moves, looks, goes_on, failed) = (&store, &moves, &looks, &goes_on, &failed);
                s.spawn(move || {
                    let mut dice = Dice::new(t);
                    let _failed = Failed(failed);
                    while goes_on() {
                        let (from, to) = (key(dice.below(ACCOUNTS)), key(dice.below(ACCOUNTS)));
                        let mut tx = store.write().unwrap();
                        let (has, value) = {
                            let v = tx.get(&from).unwrap().unwrap();
                            (amount(v.clone()), dice.below(50) as u64)
                        };
                        let moved = value.min(has);
                        let with = |n: u64, dice: &mut Dice| {
                            [&n.to_le_bytes()[..], &vec![dice.below(256) as u8; 250 + dice.below(100)]]
                                .concat()
                        };
                        tx.set(&from, &with(has - moved, &mut dice)).unwrap();
                        let there = amount(tx.get(&to).unwrap().unwrap());
                        tx.set(&to, &with(there + moved, &mut dice)).unwrap();
                        tx.commit().unwrap();
                        moves.fetch_add(1, SeqCst);
                    }
                });
                s.spawn(move || {
                    let _failed = Failed(failed);
                    while goes_on() {
                        let view = store.read().unwrap();
                        let all: Vec<_> = view.range(..).map(|e| amount(e.unwrap().1)).collect();
                        assert_eq!((all.len(), all.iter().sum::<u64>()), (ACCOUNTS, ACCOUNTS as u64 * 100));
                        looks.fetch_add(1, SeqCst);
                    }
                });
            }
        });
        println!("{} moves, {} looks", moves.load(SeqCst), looks.load(SeqCst));
        check::store(&store.read().unwrap()).unwrap();
    })
}

#[test]
fn one_wait_for_many() {
    within(300, || {
        let saves = Arc::new(AtomicU64::new(0));
        let count = saves.clone();
        let what = Arc::new(move || {
            count.fetch_add(1, SeqCst);
            thread::sleep(MS / 2); // like a real disk, also if this one is in memory
        });
        let disk = During { disk: Box::new(Folder::new(&fresh("one_wait_for_many"))), what };
        let store = Store::open_with(&disk, "s", Options::default()).unwrap();
        let before = saves.load(SeqCst);
        thread::scope(|s| {
            for t in 0..16 {
                let store = &store;
                s.spawn(move || (0..50).for_each(|n| set(store, &format!("{t} {n}"), "x")));
            }
        });
        let saves = saves.load(SeqCst) - before;
        println!("{saves} saves for 800 commits");
        assert!(saves < 400);
        assert_eq!(store.read().unwrap().len(), 800);
    })
}

#[test]
fn threads_and_a_power_cut() {
    // Each thread counts in a key of its own. After the cut, no confirmed number may be missing, and nobody may be ahead by
    // more than the one that was on its way.
    within(300, || {
        for seed in 0..300 {
            let mut dice = Dice::new(seed);
            let power = Power::new();
            let options = || Options { cache_pages: 4, clear_at: 10, patience: MS };
            let store = Store::open_with(&power, "s", options()).unwrap();
            power.cut_after(dice.below(300) as u64);
            let confirmed: Vec<u64> = thread::scope(|s| {
                let count = |t: usize| {
                    let store = store.clone();
                    move || {
                        for n in 1.. {
                            let one = || -> Result<(), Error> {
                                let mut tx = store.write()?;
                                tx.set(format!("{t}").as_bytes(), format!("{n}").as_bytes())?;
                                tx.commit()
                            };
                            if one().is_err() {
                                return n - 1;
                            }
                        }
                        unreachable!()
                    }
                };
                let all: Vec<_> = (0..4).map(|t| s.spawn(count(t))).collect();
                all.into_iter().map(|t| t.join().unwrap()).collect()
            });
            drop(store);
            let store = Store::open_with(&power.after_the_cut(&mut dice), "s", options()).unwrap();
            let view = store.read().unwrap();
            check::store(&view).unwrap();
            for (t, confirmed) in confirmed.iter().enumerate() {
                let n: u64 = get(&view, &format!("{t}")).map_or(0, |n| n.parse().unwrap());
                assert!(
                    n == *confirmed || n == confirmed + 1,
                    "seed {seed}: {n}, but {confirmed} was confirmed"
                );
            }
        }
    })
}
