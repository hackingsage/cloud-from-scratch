//! What users see: a store, views of it, and transactions.

use crate::disk::{Disk, Folder};
use crate::error::Error;
use crate::node;
use crate::page::{Bytes, Page, PageNo};
use crate::pages::{self, Head, Mark, Shared};
use crate::tree::{self, Change, Keys, Pages, Range};
use std::collections::BTreeMap;
use std::ops::{Bound, RangeBounds};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub struct Options {
    /// So many pages stay in memory.
    pub cache_pages: usize,
    /// The log is cleared when it has so many pages.
    pub clear_at: u64,
    /// So long it may stop the writer for that, and wait for old views to end. If that isn't enough, it tries again later.
    pub patience: Duration,
}

impl Default for Options {
    fn default() -> Options {
        Options { cache_pages: 16_384, clear_at: 1000, patience: Duration::from_millis(100) }
    }
}

/// Keys and values in a file. Clones are the same store.
#[derive(Clone)]
pub struct Store(Arc<Shared>);

impl Store {
    /// Creates it if it isn't there. Next to it is a second file, with `-log` at the end of its name. Both belong together.
    pub fn open(path: impl AsRef<Path>) -> Result<Store, Error> {
        let path = path.as_ref();
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let name = path.file_name().and_then(|n| n.to_str());
        let name = name.ok_or(std::io::Error::from(std::io::ErrorKind::InvalidFilename))?;
        Store::open_with(&Folder::new(folder), name, Options::default())
    }

    pub fn open_with(disk: &dyn Disk, name: &str, options: Options) -> Result<Store, Error> {
        let (shared, new) = pages::open(disk, name, &options)?;
        let store = Store(Arc::new(shared));
        if new {
            let mut tx = store.write()?;
            tx.head.root = tree::new(&mut tx)?;
            tx.commit()?;
        }
        Ok(store)
    }

    /// The state of now, for as long as one likes. But as long as it's there, the log can't be cleared completely.
    pub fn read(&self) -> Result<View, Error> {
        let (mark, head) = self.0.begin_view();
        Ok(View { shared: self.0.clone(), mark, head })
    }

    /// Waits until no other transaction writes.
    pub fn write(&self) -> Result<Tx, Error> {
        let (mark, head) = self.0.begin_write()?;
        Ok(Tx { shared: self.0.clone(), mark, before: head, head, changed: BTreeMap::new(), failed: None })
    }

    /// Copies everything from the log into the tree's file. `true`: the log is empty now. It happens by itself now and then.
    pub fn clear(&self) -> Result<bool, Error> {
        self.0.clear()
    }

    pub fn log_pages(&self) -> u64 {
        self.0.log_pages()
    }
}

fn owned<'a>(bounds: impl RangeBounds<&'a [u8]>) -> (Bound<Vec<u8>>, Bound<Vec<u8>>) {
    let owned = |bound: Bound<&&[u8]>| bound.map(|key| key.to_vec());
    (owned(bounds.start_bound()), owned(bounds.end_bound()))
}

/// The state of one moment. Whatever others write, here nothing changes.
pub struct View {
    shared: Arc<Shared>,
    mark: Mark,
    pub(crate) head: Head,
}

impl View {
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        tree::get(self, self.head.root, key)
    }

    /// Is there such a key? Cheaper than `get` if the value is long.
    pub fn has(&self, key: &[u8]) -> Result<bool, Error> {
        tree::has(self, self.head.root, key)
    }

    /// Like `range`, but without reading the values
    pub fn keys<'a>(&self, bounds: impl RangeBounds<&'a [u8]>) -> Keys<&View> {
        Keys::new(self.range(bounds))
    }

    /// In the order of the keys. For example `range(&b"a"[..]..)` or `range(..)`
    pub fn range<'a>(&self, bounds: impl RangeBounds<&'a [u8]>) -> Range<&View> {
        let (from, to) = owned(bounds);
        Range::new(self, self.head.root, from, to)
    }

    /// How many keys there are
    pub fn len(&self) -> u64 {
        self.head.keys
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Pages for View {
    fn page(&self, no: PageNo) -> Result<Arc<Page>, Error> {
        if no.0 >= self.head.total {
            return Err(Error::Damaged(no));
        }
        self.shared.page(self.mark, no)
    }
}

impl Drop for View {
    fn drop(&mut self) {
        self.shared.end_view(self.mark);
    }
}

/// A transaction. Its changes happen all together with `commit`, or not at all.
pub struct Tx {
    shared: Arc<Shared>,
    mark: Mark,
    before: Head,
    head: Head,
    /// shortcut: all changed pages are in memory. Write some into the log earlier if transactions get huge
    changed: BTreeMap<PageNo, Page>,
    /// Something went wrong in the middle of a change. So nobody knows what the tree looks like now.
    failed: Option<Error>,
}

impl Tx {
    pub fn get(&self, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
        tree::get(self, self.head.root, key)
    }

    /// Is there such a key? Cheaper than `get` if the value is long.
    pub fn has(&self, key: &[u8]) -> Result<bool, Error> {
        tree::has(self, self.head.root, key)
    }

    /// Like `range`, but without reading the values
    pub fn keys<'a>(&self, bounds: impl RangeBounds<&'a [u8]>) -> Keys<&Tx> {
        Keys::new(self.range(bounds))
    }

    pub fn range<'a>(&self, bounds: impl RangeBounds<&'a [u8]>) -> Range<&Tx> {
        let (from, to) = owned(bounds);
        Range::new(self, self.head.root, from, to)
    }

    pub fn len(&self) -> u64 {
        self.head.keys
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// `true`: the key is new.
    pub fn set(&mut self, key: &[u8], value: &[u8]) -> Result<bool, Error> {
        let new = self.change(|tx, root| tree::set(tx, root, key, value))?;
        self.count(|keys| keys.checked_add(new as u64))?;
        Ok(new)
    }

    /// Was there something?
    pub fn remove(&mut self, key: &[u8]) -> Result<bool, Error> {
        let gone = self.change(|tx, root| tree::remove(tx, root, key))?;
        self.count(|keys| keys.checked_sub(gone as u64))?;
        Ok(gone)
    }

    /// If the number of keys was wrong before, it may run over.
    fn count(&mut self, f: impl FnOnce(u64) -> Option<u64>) -> Result<(), Error> {
        let Some(keys) = f(self.head.keys) else {
            self.failed = Some(Error::Damaged(PageNo(0)));
            return Err(Error::Damaged(PageNo(0)));
        };
        self.head.keys = keys;
        Ok(())
    }

    fn change(&mut self, f: impl FnOnce(&mut Tx, &mut PageNo) -> Result<bool, Error>) -> Result<bool, Error> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let mut root = self.head.root;
        let result = f(self, &mut root);
        self.head.root = root;
        if let Err(error) = &result
            && *error != Error::TooLong
        {
            self.failed = Some(error.clone());
        }
        result
    }

    /// When it returns, the changes are on the disk, and everybody sees them.
    pub fn commit(self) -> Result<(), Error> {
        self.append()?.wait()
    }

    // ANCHOR: append
    /// Like `commit`, but without waiting for the disk. The next transaction may begin. No view sees the changes before the
    /// disk has them, and that's only sure after `wait`.
    pub fn append(mut self) -> Result<Saving, Error> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        if self.head != self.before {
            self.changed.insert(PageNo(0), self.head.write());
        }
        let mut mark = self.mark;
        if !self.changed.is_empty() {
            self.changed.iter_mut().for_each(|(no, page)| page.seal(*no));
            mark = self.shared.append(&self.changed, self.head)?;
        }
        Ok(Saving { shared: self.shared.clone(), mark })
    }
    // ANCHOR_END: append
}

impl Drop for Tx {
    fn drop(&mut self) {
        self.shared.end_write();
    }
}

impl Pages for Tx {
    fn page(&self, no: PageNo) -> Result<Arc<Page>, Error> {
        if no.0 >= self.head.total {
            return Err(Error::Damaged(no));
        }
        match self.changed.get(&no) {
            Some(page) => Ok(Arc::new(page.clone())),
            None => self.shared.page(self.mark, no),
        }
    }
}

impl Change for Tx {
    fn put(&mut self, no: PageNo, page: Page) -> Result<(), Error> {
        self.changed.insert(no, page);
        Ok(())
    }

    // ANCHOR: free
    /// The free pages are a chain: page 0 knows the first one, and each knows the next.
    fn take(&mut self) -> Result<PageNo, Error> {
        let no = self.head.free;
        if no == PageNo(0) {
            let no = PageNo(self.head.total);
            self.head.total =
                no.0.checked_add(1).ok_or(std::io::Error::from(std::io::ErrorKind::FileTooLarge))?;
            return Ok(no);
        }
        self.head.free = next_free(&*self.page(no)?, no)?;
        Ok(no)
    }

    /// shortcut: the file never gets shorter, its pages are only used again
    fn free(&mut self, no: PageNo) -> Result<(), Error> {
        let mut page = Page::default();
        page.bytes_mut()[4] = node::FREE;
        page.bytes_mut()[8..12].copy_from_slice(&self.head.free.0.to_le_bytes());
        self.head.free = no;
        self.put(no, page)
    }
    // ANCHOR_END: free
}

pub(crate) fn next_free(page: &Page, no: PageNo) -> Result<PageNo, Error> {
    let next = Bytes(&page.bytes()[8..]).u32().filter(|_| node::kind(page) == node::FREE);
    next.map(PageNo).ok_or(Error::Damaged(no))
}

/// A transaction that's in the log, but perhaps not on the disk. If it's dropped, it may be saved some time later, or not.
pub struct Saving {
    shared: Arc<Shared>,
    mark: Mark,
}

impl Saving {
    /// When it returns, it's on the disk, together with everything that was written before it.
    pub fn wait(self) -> Result<(), Error> {
        self.shared.wait_saved(self.mark)?;
        // shortcut: whoever makes the log too long clears it, and waits longer. Use a thread of its own if that hurts
        if self.shared.is_long() {
            let _ = self.shared.clear(); // an error is for the next one: this transaction is safe
        }
        Ok(())
    }
}
