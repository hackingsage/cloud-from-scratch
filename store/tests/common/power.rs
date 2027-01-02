#![allow(dead_code)]

//! A disk in memory that loses power. It remembers what was saved for sure. Everything else may arrive or not, in any
//! combination. And a seed always gives the same disk again.

use super::Dice;
use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use store::disk::{Disk, File};

/// Disks promise that a block of this size never arrives by half.
const BLOCK: usize = 512;

#[derive(Clone, Default)]
pub struct Power(Arc<Mutex<Inner>>);

#[derive(Default)]
struct Inner {
    files: BTreeMap<String, State>,
    operations: u64,
    cut_after: Option<u64>,
    /// How many saves there were, and which of them fails
    saves: u64,
    fail_save: Option<u64>,
    /// So many bytes can still be written.
    space: Option<u64>,
    off: bool,
    /// After a failed save, a program sees the old data again. Linux may throw away what it couldn't save.
    forgets: bool,
}

#[derive(Default)]
struct State {
    /// What a program sees
    now: Vec<u8>,
    /// What's on the disk for sure
    saved: Vec<u8>,
    /// Since the last save: each version of each block. Each of them may have arrived.
    blocks: BTreeMap<usize, Vec<Version<Vec<u8>>>>,
    lengths: Vec<Version<usize>>,
    /// The folder was saved since the file was created.
    named: bool,
    open: Weak<()>,
}

struct Version<T> {
    what: T,
    /// Saving it has failed. Linux reports that once, and then believes that there's nothing left to save.
    lost: bool,
}

struct Handle {
    power: Power,
    name: String,
    _open: Arc<()>,
}

fn no_power() -> io::Error {
    io::Error::other("the power is gone")
}

impl Power {
    pub fn new() -> Power {
        Power::default()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The power goes in the middle of the operation after so many more.
    pub fn cut_after(&self, operations: u64) {
        let mut inner = self.lock();
        inner.cut_after = Some(inner.operations + operations);
    }

    /// The next save is number 0.
    pub fn fail_save(&self, number: u64) {
        let mut inner = self.lock();
        inner.fail_save = Some(inner.saves + number);
    }

    pub fn forgets_after_an_error(&self) {
        self.lock().forgets = true;
    }

    pub fn full_after(&self, bytes: u64) {
        self.lock().space = Some(bytes);
    }

    /// Everything that changes something counts, reading doesn't.
    pub fn operations(&self) -> u64 {
        self.lock().operations
    }

    pub fn saves(&self) -> u64 {
        self.lock().saves
    }

    pub fn is_off(&self) -> bool {
        self.lock().off
    }

    /// What a program sees in the file, and for changing it behind the store's back
    pub fn bytes(&self, name: &str) -> Vec<u8> {
        self.lock().files.get(name).map_or(Vec::new(), |f| f.now.clone())
    }

    pub fn put(&self, name: &str, bytes: Vec<u8>) {
        let state = State { now: bytes.clone(), saved: bytes, named: true, ..State::default() };
        self.lock().files.insert(name.into(), state);
    }

    pub fn remove(&self, name: &str) {
        self.lock().files.remove(name);
    }

    /// The power is back. What's left?
    pub fn after_the_cut(&self, dice: &mut Dice) -> Power {
        let inner = self.lock();
        let mut files = BTreeMap::new();
        // All, nothing, or something in between: all three must happen often.
        let mut arrives = [0.0, 1.0, 0.5, 0.9, 0.1][dice.below(5)];
        for (name, state) in &inner.files {
            if !state.named && dice.chance(0.5) {
                continue;
            }
            if dice.chance(0.2) {
                arrives = 0.5;
            }
            let mut left = state.saved.clone();
            if !state.lengths.is_empty() && dice.chance(arrives) {
                left.resize(state.lengths[later(dice, state.lengths.len())].what, 0);
            }
            for (at, versions) in &state.blocks {
                if dice.chance(arrives) {
                    let what = &versions[later(dice, versions.len())].what;
                    let end = (at * BLOCK + what.len()).min(left.len());
                    if at * BLOCK < end {
                        left[at * BLOCK..end].copy_from_slice(&what[..end - at * BLOCK]);
                    }
                }
            }
            let named = State { now: left.clone(), saved: left, named: true, ..State::default() };
            files.insert(name.clone(), named);
        }
        Power(Arc::new(Mutex::new(Inner { files, ..Inner::default() })))
    }
}

/// Mostly the last one, sometimes an older one
fn later(dice: &mut Dice, count: usize) -> usize {
    if dice.chance(0.7) { count - 1 } else { dice.below(count) }
}

impl Inner {
    /// One more operation. `true`: the power goes right in the middle of it.
    fn count(&mut self) -> io::Result<bool> {
        if self.off {
            return Err(no_power());
        }
        self.off = self.cut_after == Some(self.operations);
        self.operations += 1;
        Ok(self.off)
    }
}

impl Disk for Power {
    fn open(&self, name: &str) -> io::Result<Arc<dyn File>> {
        let mut inner = self.lock();
        if inner.count()? {
            return Err(no_power());
        }
        let state = inner.files.entry(name.into()).or_default();
        if state.open.strong_count() > 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let open = Arc::new(());
        state.open = Arc::downgrade(&open);
        Ok(Arc::new(Handle { power: self.clone(), name: name.into(), _open: open }))
    }

    fn save_folder(&self) -> io::Result<()> {
        let mut inner = self.lock();
        if inner.count()? {
            return Err(no_power());
        }
        inner.files.values_mut().for_each(|f| f.named = true);
        Ok(())
    }
}

impl Handle {
    fn change(&self, f: impl FnOnce(&mut State)) -> io::Result<()> {
        let mut inner = self.power.lock();
        let goes = inner.count()?;
        f(inner.files.get_mut(&self.name).ok_or(io::ErrorKind::NotFound)?);
        if goes { Err(no_power()) } else { Ok(()) }
    }
}

impl State {
    fn resize(&mut self, length: usize) {
        if length != self.now.len() {
            self.now.resize(length, 0);
            self.lengths.push(Version { what: length, lost: false });
        }
    }

    fn write(&mut self, data: &[u8], at: usize) {
        if data.is_empty() {
            return;
        }
        if at + data.len() > self.now.len() {
            self.resize(at + data.len());
        }
        // If saving the length has failed, writing there again brings it back: no data without the length for it.
        let known =
            self.lengths.last().map_or(self.saved.len(), |l| if l.lost { self.saved.len() } else { l.what });
        if at + data.len() > known {
            self.lengths.push(Version { what: at + data.len(), lost: false });
        }
        self.now[at..at + data.len()].copy_from_slice(data);
        for block in at / BLOCK..=(at + data.len() - 1) / BLOCK {
            let end = ((block + 1) * BLOCK).min(self.now.len());
            let what = self.now[block * BLOCK..end].to_vec();
            self.blocks.entry(block).or_default().push(Version { what, lost: false });
        }
    }

    fn save(&mut self) {
        if let Some(length) = self.lengths.pop_if(|l| !l.lost) {
            self.saved.resize(length.what, 0);
            self.lengths.clear();
        }
        let mut far = 0;
        self.blocks.retain(|at, versions| {
            let Some(Version { what, lost: false }) = versions.last() else { return true };
            let end = (at * BLOCK + what.len()).min(self.saved.len());
            if at * BLOCK < end {
                self.saved[at * BLOCK..end].copy_from_slice(&what[..end - at * BLOCK]);
            }
            far = end;
            false
        });
        // The disk has data up to here. So a shorter length from before, which couldn't be saved, won't come back.
        self.lengths.retain(|l| l.what >= far);
    }
}

impl File for Handle {
    fn read_at(&self, space: &mut [u8], at: u64) -> io::Result<usize> {
        let inner = self.power.lock();
        if inner.off {
            return Err(no_power());
        }
        let now = &inner.files.get(&self.name).ok_or(io::ErrorKind::NotFound)?.now;
        let from = now.get(at as usize..).unwrap_or_default();
        let count = from.len().min(space.len());
        space[..count].copy_from_slice(&from[..count]);
        Ok(count)
    }

    fn write_at(&self, data: &[u8], at: u64) -> io::Result<()> {
        if at > 1 << 30 {
            return Err(io::ErrorKind::FileTooLarge.into()); // it's only memory
        }
        let fits = {
            let mut inner = self.power.lock();
            let fits = inner.space.map_or(data.len(), |s| data.len().min(s as usize));
            inner.space = inner.space.map(|s| s - fits as u64);
            fits
        };
        self.change(|state| state.write(&data[..fits], at as usize))?;
        if fits < data.len() { Err(io::ErrorKind::StorageFull.into()) } else { Ok(()) }
    }

    fn save(&self) -> io::Result<()> {
        let mut inner = self.power.lock();
        if inner.count()? {
            return Err(no_power());
        }
        let fails = inner.fail_save == Some(inner.saves);
        inner.saves += 1;
        let forgets = inner.forgets;
        let state = inner.files.get_mut(&self.name).ok_or(io::ErrorKind::NotFound)?;
        if fails {
            if forgets {
                state.now = state.saved.clone();
            }
            state.blocks.values_mut().flatten().for_each(|v| v.lost = true);
            state.lengths.iter_mut().for_each(|v| v.lost = true);
            return Err(io::Error::other("the disk couldn't save that"));
        }
        state.save();
        Ok(())
    }

    fn length(&self) -> io::Result<u64> {
        let inner = self.power.lock();
        if inner.off {
            return Err(no_power());
        }
        Ok(inner.files.get(&self.name).ok_or(io::ErrorKind::NotFound)?.now.len() as u64)
    }

    fn cut(&self, length: u64) -> io::Result<()> {
        self.change(|state| state.resize(length as usize))
    }
}
