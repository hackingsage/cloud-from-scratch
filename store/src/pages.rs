//! Which version of a page does somebody see? Here are both files, the cache, and everything that happens at the same time:
//! one writer, readers, waiting for the disk, and clearing the log.

use crate::disk::{Disk, File};
use crate::error::Error;
use crate::log::{self, Header};
use crate::node;
use crate::page::{Bytes, PAGE, Page, PageNo};
use crate::store::Options;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock, TryLockError};
use std::time::{Duration, Instant};

const MAGIC: [u8; 8] = *b"storetre";

/// What's in page 0
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Head {
    pub name: u64,
    /// How many pages there are, with this one
    pub total: u32,
    pub root: PageNo,
    /// The first page that nobody uses. 0: there's none.
    pub free: PageNo,
    pub keys: u64,
}

impl Head {
    pub fn write(&self) -> Page {
        let mut page = Page::default();
        let bytes = page.bytes_mut();
        bytes[4] = node::HEAD;
        bytes[8..16].copy_from_slice(&MAGIC);
        bytes[16..18].copy_from_slice(&log::VERSION.to_le_bytes());
        bytes[20..28].copy_from_slice(&self.name.to_le_bytes());
        bytes[28..32].copy_from_slice(&self.total.to_le_bytes());
        bytes[32..36].copy_from_slice(&self.root.0.to_le_bytes());
        bytes[36..40].copy_from_slice(&self.free.0.to_le_bytes());
        bytes[40..48].copy_from_slice(&self.keys.to_le_bytes());
        page
    }

    fn read(page: &Page) -> Option<Head> {
        let mut bytes = Bytes(&page.bytes()[8..]);
        if node::kind(page) != node::HEAD || bytes.array()? != MAGIC || bytes.u32()? != log::VERSION as u32 {
            return None;
        }
        Some(Head {
            name: bytes.u64()?,
            total: bytes.u32()?,
            root: PageNo(bytes.u32()?),
            free: PageNo(bytes.u32()?),
            keys: bytes.u64()?,
        })
    }
}

/// How far the tree's file needs the log: as long as this salt is in its header, at least up to this entry. It's in page 0,
/// behind everything else. Together, they're in the first block of 512 bytes, which a power cut never tears. So page 0 may be
/// written in place, although it may not be in the log.
const NEEDS: usize = 48;

fn needs(page: &Page) -> Option<(u64, u64)> {
    let mut bytes = Bytes(&page.bytes()[NEEDS..]);
    bytes.u64().zip(bytes.u64())
}

// ANCHOR: copy_pages
/// Copies these entries of the log into the tree's file, and saves it. As soon as the first one is there, the file is a
/// mixture of old and new, and only right together with the log. So it says that first. Otherwise, nobody would notice if the
/// log gets damaged later, and ends too early.
fn copy_pages(
    tree: &dyn File,
    log: &dyn File,
    (salt, until): (u64, u64),
    pages: &BTreeMap<PageNo, u64>,
    mut copied: impl FnMut(PageNo, Page),
) -> Result<(), Error> {
    let read = |no: PageNo, entry: u64| log::page(log, entry, no)?.ok_or(Error::Damaged(no));
    pages.iter().try_for_each(|(no, entry)| read(*no, *entry).map(drop))?; // as long as nothing was changed
    let mut zero = match pages.get(&PageNo(0)) {
        Some(entry) => read(PageNo(0), *entry)?,
        None => page_in(tree, PageNo(0))?.ok_or(Error::Damaged(PageNo(0)))?,
    };
    zero.bytes_mut()[NEEDS..NEEDS + 8].copy_from_slice(&salt.to_le_bytes());
    zero.bytes_mut()[NEEDS + 8..NEEDS + 16].copy_from_slice(&until.to_le_bytes());
    zero.seal(PageNo(0));
    tree.write_at(zero.bytes(), 0)?;
    tree.save()?;
    for (no, entry) in pages.iter().filter(|(no, _)| no.0 != 0) {
        let page = read(*no, *entry)?;
        tree.write_at(page.bytes(), no.place())?;
        copied(*no, page);
    }
    Ok(tree.save()?)
}
// ANCHOR_END: copy_pages

pub struct Shared {
    tree: Arc<dyn File>,
    log: Arc<dyn File>,
    clear_at: u64,
    patience: Duration,
    state: Mutex<State>,
    /// For all who wait for something in there
    changed: Condvar,
    /// Shared: I'm reading an entry of the log. Alone: the log begins again, and entries will be written over.
    entries: RwLock<()>,
    /// Only one at a time clears the log.
    clearing: Mutex<()>,
    cache: Mutex<Cache>,
}

struct State {
    header: Header,
    /// How often the log has begun again
    round: u64,
    /// For each page its entries, in order
    entries: HashMap<PageNo, Vec<u64>>,
    /// The last entry, and what page 0 says there. The next writer goes on from here.
    end: u64,
    last: Head,
    /// The same for what the disk has confirmed. More than that, no reader sees.
    saved: u64,
    head: Head,
    /// Up to this entry, everything is also in the tree's file, and saved.
    copied: u64,
    writing: bool,
    saving: bool,
    /// Something has gone wrong while writing or saving.
    broken: Option<Error>,
    /// How many views there are, by round and by the last entry that they see
    views: BTreeMap<(u64, u64), usize>,
    /// Don't try to clear the log before it's so long.
    clear_next: u64,
}

/// Who wants to see something: in which round of the log, and up to which entry
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Mark {
    round: u64,
    entry: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Nobody has to guess it, it only has to be a different one each time.
fn random() -> u64 {
    RandomState::new().hash_one(0)
}

/// The last one of these entries that somebody may see who sees the log up to `until`
fn newest(entries: &[u64], until: u64) -> Option<u64> {
    entries[..entries.partition_point(|e| *e <= until)].last().copied()
}

impl State {
    /// How far does this mark reach in the log of today? Whoever is from an earlier round sees only the tree's file: the log
    /// only began again when all that they see was in there.
    fn reach(&self, round: u64, entry: u64) -> u64 {
        if round == self.round { entry } else { 0 }
    }

    /// The oldest view sees the log up to here.
    fn oldest(&self) -> u64 {
        self.views.keys().map(|(round, entry)| self.reach(*round, *entry)).min().unwrap_or(u64::MAX)
    }

    fn check(&self) -> Result<(), Error> {
        self.broken.clone().map_or(Ok(()), |_| Err(Error::Broken))
    }
}

// ---- Opening ----

// ANCHOR: open
/// Whatever was going on when it ended: afterwards, everything that was confirmed is in the tree's file, and the log is
/// empty. If the power goes in here, the next one begins from the front.
pub fn open(disk: &dyn Disk, name: &str, options: &Options) -> Result<(Shared, bool), Error> {
    let clear_at = options.clear_at.max(1);
    let in_use = |e: io::Error| if e.kind() == io::ErrorKind::WouldBlock { Error::InUse } else { e.into() };
    let tree = disk.open(name).map_err(in_use)?;
    let log = disk.open(&format!("{name}-log")).map_err(in_use)?;
    let empty = tree.length()? == 0;
    let zero = page_in(&*tree, PageNo(0))?;
    let in_tree = zero.as_ref().and_then(Head::read);
    let header = match Header::read(&*log)? {
        Some(header) => header,
        // Without a header, there must be nothing at all. It was saved before anything else was written.
        // And without the log, the tree's file may be a mixture of old and new pages, if the last program was killed while it
        // copied them. Nobody could see that.
        None if !empty || !is_blank(&*log)? => return Err(Error::Damaged(PageNo(0))),
        None => {
            disk.save_folder()?;
            Header { name: random(), salt: random(), again: false }
        }
    };
    if !empty && in_tree.is_some_and(|head| head.name != header.name) {
        return Err(Error::Damaged(PageNo(0))); // the log of another store
    }
    let found = log::recover(&*log, &header)?;
    // Without the tree's file, the log must have every page. And if page 0 is damaged there, the log must have that one.
    let in_log = |no: u32| found.pages.contains_key(&PageNo(no));
    // Somebody may have made this log to do harm: writing page four billion makes a file of 16 TiB.
    if found.pages.keys().any(|no| no.0 >= found.total) {
        return Err(Error::Damaged(PageNo(0)));
    }
    if empty && (header.again || !(0..found.total).all(in_log)) || !empty && in_tree.is_none() && !in_log(0) {
        return Err(Error::Damaged(PageNo(0)));
    }
    // The last program has copied more than what's still right in the log. So there are pages in the tree's file that don't
    // fit to anything else.
    if zero.as_ref().and_then(needs).is_some_and(|(salt, entry)| salt == header.salt && entry > found.end) {
        return Err(Error::Damaged(PageNo(0)));
    }
    if found.total > 0 {
        // It may only be in Linux's memory. Nobody may see it before it's safe.
        log::write_again(&*log, found.end)?;
        copy_pages(&*tree, &*log, (header.salt, found.end), &found.pages.into_iter().collect(), |_, _| {})?;
    }
    // Also if it was there already. Saving it may have failed for the program before us, and nobody would tell us.
    let header = if tree.length()? == 0 { header } else { header.next() };
    header.write(&*log)?;
    if log.length()? > log::HEADER {
        let _ = log.cut(log::HEADER); // only to give back space, so it doesn't matter if it fails
    }
    let new = tree.length()? == 0;
    let head = match new {
        true => Head { name: header.name, total: 1, root: PageNo(0), free: PageNo(0), keys: 0 },
        false => page_in(&*tree, PageNo(0))?.and_then(|p| Head::read(&p)).ok_or(Error::Damaged(PageNo(0)))?,
    };
    // Every page was written at least once. So the file is never too short, and nobody has to believe a wrong number.
    if !new && tree.length()? < head.total as u64 * PAGE as u64 {
        return Err(Error::Damaged(PageNo(0)));
    }
    let state = State {
        header,
        round: 0,
        entries: HashMap::new(),
        end: 0,
        last: head,
        saved: 0,
        head,
        copied: 0,
        writing: false,
        saving: false,
        broken: None,
        views: BTreeMap::new(),
        clear_next: clear_at,
    };
    let shared = Shared {
        tree,
        log,
        clear_at,
        patience: options.patience,
        state: Mutex::new(state),
        changed: Condvar::new(),
        entries: RwLock::new(()),
        clearing: Mutex::new(()),
        cache: Mutex::new(Cache::new(options.cache_pages)),
    };
    Ok((shared, new))
}
// ANCHOR_END: open

fn is_blank(file: &dyn File) -> io::Result<bool> {
    let mut bytes = [0; PAGE];
    file.read_at(&mut bytes, 0)?;
    Ok(bytes == [0; PAGE])
}

fn page_in(tree: &dyn File, no: PageNo) -> io::Result<Option<Page>> {
    let mut page = Page::default();
    let count = tree.read_at(page.bytes_mut(), no.place())?;
    Ok(Some(page).filter(|p| count == PAGE && p.is_whole(no)))
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait(state).unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Waits until this is true, but not longer than `end`.
    fn wait_until<'a>(
        &self,
        mut state: MutexGuard<'a, State>,
        end: Instant,
        ready: impl Fn(&State) -> bool,
    ) -> (MutexGuard<'a, State>, bool) {
        while !ready(&state) {
            let Some(left) = end.checked_duration_since(Instant::now()).filter(|l| !l.is_zero()) else {
                return (state, false);
            };
            state = self.changed.wait_timeout(state, left).unwrap_or_else(|poisoned| poisoned.into_inner()).0;
        }
        (state, true)
    }

    /// Something has gone wrong while writing or saving. From now on, nobody writes.
    fn broken(&self, error: impl Into<Error>) -> Error {
        let error = error.into();
        self.state().broken.get_or_insert(error.clone());
        self.changed.notify_all();
        error
    }

    pub fn log_pages(&self) -> u64 {
        self.state().end
    }

    // ---- Reading ----

    // ANCHOR: read
    /// The newest version of this page that somebody with this mark may see
    pub fn page(&self, mark: Mark, no: PageNo) -> Result<Arc<Page>, Error> {
        // As long as we hold this, the log doesn't begin again, and the entry that we find stays what it is.
        let _reading = self.entries.read().unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = {
            let state = self.state();
            let reach = state.reach(mark.round, mark.entry);
            state.entries.get(&no).and_then(|all| newest(all, reach))
        };
        let key = entry.map_or(Key::Tree(no), Key::Log);
        if let Some(page) = lock(&self.cache).get(key) {
            return Ok(page);
        }
        let page = match entry {
            // If the log is damaged, nobody may write any more: after the next opening, all behind it would be gone.
            Some(entry) => {
                Some(log::page(&*self.log, entry, no)?.ok_or_else(|| self.broken(Error::Damaged(no)))?)
            }
            None => page_in(&*self.tree, no)?,
        };
        let page = Arc::new(page.ok_or(Error::Damaged(no))?);
        lock(&self.cache).put(key, page.clone());
        Ok(page)
    }
    // ANCHOR_END: read

    /// Somebody begins to read, and sees what's saved by now.
    pub fn begin_view(&self) -> (Mark, Head) {
        let mut state = self.state();
        let mark = Mark { round: state.round, entry: state.saved };
        *state.views.entry((mark.round, mark.entry)).or_default() += 1;
        (mark, state.head)
    }

    pub fn end_view(&self, mark: Mark) {
        let mut state = self.state();
        if let Some(count) = state.views.get_mut(&(mark.round, mark.entry)) {
            *count -= 1;
            if *count == 0 {
                state.views.remove(&(mark.round, mark.entry));
                self.changed.notify_all(); // somebody may want to clear the log
            }
        }
    }

    // ---- Writing ----

    /// Waits for the other writer. This one goes on from the last commit, saved or not.
    pub fn begin_write(&self) -> Result<(Mark, Head), Error> {
        let mut state = self.state();
        while state.writing && state.broken.is_none() {
            state = self.wait(state);
        }
        state.check()?;
        state.writing = true;
        Ok((Mark { round: state.round, entry: state.end }, state.last))
    }

    pub fn end_write(&self) {
        self.state().writing = false;
        self.changed.notify_all();
    }

    // ANCHOR: append
    /// Puts these pages into the log. Only the one writer may call it. What's returned can be waited for.
    pub fn append(&self, pages: &BTreeMap<PageNo, Page>, head: Head) -> Result<Mark, Error> {
        let (header, end, round) = {
            let state = self.state();
            state.check()?;
            (state.header, state.end, state.round)
        };
        let list: Vec<_> = pages.iter().map(|(no, page)| (*no, page)).collect();
        log::append(&*self.log, &header, end, &list, head.total).map_err(|e| self.broken(e))?;
        let mut state = self.state();
        state.last = head;
        {
            let mut cache = lock(&self.cache);
            for (no, page) in pages {
                state.end += 1;
                let entry = state.end;
                state.entries.entry(*no).or_default().push(entry);
                cache.put(Key::Log(entry), Arc::new(page.clone()));
            }
        }
        Ok(Mark { round, entry: state.end })
    }
    // ANCHOR_END: append

    // ANCHOR: saved
    /// Waits until the disk has everything up to this entry. Whoever comes first asks the disk, for all who are in the log by
    /// then. The others wait for that one, or for the next.
    pub fn wait_saved(&self, mark: Mark) -> Result<(), Error> {
        let mut state = self.state();
        loop {
            if state.round != mark.round || state.saved >= mark.entry {
                return Ok(());
            }
            if let Some(error) = &state.broken {
                return Err(error.clone());
            }
            if state.saving {
                state = self.wait(state);
                continue;
            }
            state.saving = true;
            let (end, head) = (state.end, state.last);
            drop(state);
            let result = self.log.save();
            state = self.state();
            state.saving = false;
            match result {
                Ok(()) => (state.saved, state.head) = (end, head),
                // Not a second time: Linux reports it once, and then says that all is well.
                Err(e) => _ = state.broken.get_or_insert(e.into()),
            }
            self.changed.notify_all();
        }
    }
    // ANCHOR_END: saved

    // ---- Clearing the log ----

    /// Is the log so long that somebody should clear it?
    pub fn is_long(&self) -> bool {
        let state = self.state();
        state.end >= state.clear_next && state.broken.is_none()
    }

    // ANCHOR: clear
    /// Copies pages into the tree's file, and lets the log begin again, if nobody needs it any more.
    pub fn clear(&self) -> Result<bool, Error> {
        let _only_me = match self.clearing.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
            Err(TryLockError::WouldBlock) => return Ok(false),
        };
        self.copy()?; // most of it, while others write
        let now = Instant::now();
        let end = now.checked_add(self.patience).unwrap_or(now + Duration::from_secs(1 << 32)); // a hundred years
        let (mut state, free) = self.wait_until(self.state(), end, |s| !s.writing || s.broken.is_some());
        state.check()?;
        state.clear_next = state.end.saturating_add(self.clear_at); // if it doesn't work now, not at once again
        if !free {
            return Ok(false);
        }
        state.writing = true;
        let last = Mark { round: state.round, entry: state.end };
        drop(state);
        let result = self.begin_again(last, end);
        self.end_write();
        result
    }

    /// Nobody writes now.
    fn begin_again(&self, last: Mark, end: Instant) -> Result<bool, Error> {
        self.wait_saved(last)?;
        // New readers see everything up to the last entry. Those who see less must end first.
        let (state, ready) = self.wait_until(self.state(), end, |s| s.oldest() >= last.entry);
        let header = state.header.next();
        drop(state);
        if !ready {
            return Ok(false);
        }
        self.copy()?;
        // Everything is in the tree's file now.
        header.write(&*self.log).map_err(|e| self.broken(e))?;
        let _alone = self.entries.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut state = self.state();
        state.header = header;
        state.round += 1;
        state.entries.clear();
        (state.end, state.saved, state.copied, state.clear_next) = (0, 0, 0, self.clear_at);
        lock(&self.cache).forget_log();
        if last.entry > self.clear_at.saturating_mul(4) {
            let _ = self.log.cut(log::HEADER); // only to give back space, so it doesn't matter if it fails
        }
        Ok(true)
    }

    /// Copies what's saved into the tree's file, but nothing that's too new for the oldest view: that one may still read the
    /// old page from there.
    fn copy(&self) -> Result<(), Error> {
        let (salt, until, pages) = {
            let state = self.state();
            state.check()?;
            let until = state.saved.min(state.oldest());
            let pages = state.entries.iter().filter_map(|(no, all)| Some((*no, newest(all, until)?)));
            let pages: BTreeMap<_, _> = pages.filter(|(_, e)| *e > state.copied).collect();
            (state.header.salt, until, pages)
        };
        if pages.is_empty() {
            return Ok(());
        }
        copy_pages(&*self.tree, &*self.log, (salt, until), &pages, |no, page| {
            lock(&self.cache).put(Key::Tree(no), Arc::new(page));
        })
        .map_err(|e| self.broken(e))?;
        let mut state = self.state();
        state.copied = state.copied.max(until);
        Ok(())
    }
    // ANCHOR_END: clear
}

// ---- Cache ----

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Key {
    Tree(PageNo),
    Log(u64),
}

/// Pages that were used lately. shortcut: one lock for all, split it if many readers fight for it
struct Cache {
    most: usize,
    /// `true`: somebody has used it since we've last looked.
    pages: HashMap<Key, (Arc<Page>, bool)>,
    line: VecDeque<Key>,
}

impl Cache {
    fn new(most: usize) -> Cache {
        Cache { most: most.max(1), pages: HashMap::new(), line: VecDeque::new() }
    }

    fn get(&mut self, key: Key) -> Option<Arc<Page>> {
        let (page, used) = self.pages.get_mut(&key)?;
        *used = true;
        Some(page.clone())
    }

    // ANCHOR: evict
    fn put(&mut self, key: Key, page: Arc<Page>) {
        if let Some(old) = self.pages.get_mut(&key) {
            old.0 = page;
            return;
        }
        // Whoever was used gets a second chance, at the end of the line.
        while self.pages.len() >= self.most
            && let Some(first) = self.line.pop_front()
        {
            match self.pages.get_mut(&first) {
                Some((_, used)) if *used => {
                    *used = false;
                    self.line.push_back(first);
                }
                _ => _ = self.pages.remove(&first),
            }
        }
        self.pages.insert(key, (page, false));
        self.line.push_back(key);
    }
    // ANCHOR_END: evict

    fn forget_log(&mut self) {
        self.pages.retain(|key, _| matches!(key, Key::Tree(_)));
        self.line.retain(|key| matches!(key, Key::Tree(_)));
    }
}
