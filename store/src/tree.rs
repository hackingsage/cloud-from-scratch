//! A B+tree in pages: finding, inserting, splitting, deleting, merging, and walking through a range.
//!
//! Each change writes its page anew. That's simple, and the whole page has to go into the log anyway.

use crate::error::Error;
use crate::node::{self, Node, Value};
use crate::page::{Page, PageNo};
use std::ops::Bound;
use std::sync::Arc;

pub use crate::node::FULL;

pub const MAX_KEY: usize = 1024;
pub const MAX_VALUE: usize = 16 << 20;
/// If key and value together are longer, the value gets pages of its own. So three entries fit into each page for sure.
const MAX_HERE: usize = 1000;
/// Nobody has so many keys. Deeper than that, a damaged page leads in a circle.
const MAX_DEPTH: usize = 32;

pub trait Pages {
    fn page(&self, no: PageNo) -> Result<Arc<Page>, Error>;
}

impl<P: Pages> Pages for &P {
    fn page(&self, no: PageNo) -> Result<Arc<Page>, Error> {
        (*self).page(no)
    }
}

pub trait Change: Pages {
    /// From now on, this is in the page.
    fn put(&mut self, no: PageNo, page: Page) -> Result<(), Error>;
    /// A page that nobody uses. What's in there is rubbish.
    fn take(&mut self) -> Result<PageNo, Error>;
    fn free(&mut self, no: PageNo) -> Result<(), Error>;
}

/// An empty tree
pub fn new(pages: &mut impl Change) -> Result<PageNo, Error> {
    let root = pages.take()?;
    pages.put(root, node::write(true, PageNo(0), &[]))?;
    Ok(root)
}

// ANCHOR: get
pub fn get(pages: &impl Pages, root: PageNo, key: &[u8]) -> Result<Option<Vec<u8>>, Error> {
    let mut no = root;
    for _ in 0..MAX_DEPTH {
        let page = pages.page(no)?;
        let node = Node::read(&page, no)?;
        if node.leaf {
            return node.find(key)?.ok().map(|at| load(pages, node.value(at)?)).transpose();
        }
        no = node.child(node.child_with(key)?)?;
    }
    Err(Error::Damaged(no))
}
// ANCHOR_END: get

/// Is there such a key? The value stays where it is, however long it is.
pub fn has(pages: &impl Pages, root: PageNo, key: &[u8]) -> Result<bool, Error> {
    let (_, no, page) = way_to(pages, root, key)?;
    Ok(Node::read(&page, no)?.find(key)?.is_ok())
}

// ---- Long values ----

fn load(pages: &impl Pages, value: Value) -> Result<Vec<u8>, Error> {
    let (first, length) = match value {
        Value::Here(value) => return Ok(value.to_vec()),
        Value::Long { first, length } => (first, length),
    };
    let (mut all, mut no) = (Vec::new(), first);
    while all.len() < length {
        let page = pages.page(no)?;
        let (data, next) = node::read_piece(&page, no, FULL.min(length - all.len()))?;
        all.extend(data);
        no = next;
    }
    Ok(all)
}

fn store_long(pages: &mut impl Change, value: &[u8]) -> Result<PageNo, Error> {
    // From behind, because each piece knows where it goes on
    let mut next = PageNo(0);
    for piece in value.chunks(FULL).rev() {
        let no = pages.take()?;
        pages.put(no, node::write_piece(piece, next))?;
        next = no;
    }
    Ok(next)
}

fn free_long(pages: &mut impl Change, value: Value) -> Result<(), Error> {
    if let Value::Long { first: mut no, mut length } = value {
        while length > 0 {
            let page = pages.page(no)?;
            let (data, next) = node::read_piece(&page, no, FULL.min(length))?;
            length -= data.len();
            pages.free(no)?;
            no = next;
        }
    }
    Ok(())
}

// ---- Inserting ----

/// The way from the root to a leaf: page number, page, and which child we took
type Path = Vec<(PageNo, Arc<Page>, usize)>;

fn way_to(pages: &impl Pages, root: PageNo, key: &[u8]) -> Result<(Path, PageNo, Arc<Page>), Error> {
    let (mut path, mut no) = (Path::new(), root);
    while path.len() < MAX_DEPTH {
        let page = pages.page(no)?;
        let node = Node::read(&page, no)?;
        if node.leaf {
            return Ok((path, no, page));
        }
        let at = node.child_with(key)?;
        let child = node.child(at)?;
        path.push((no, page, at));
        no = child;
    }
    Err(Error::Damaged(no))
}

// ANCHOR: set
/// `true`: the key is new.
pub fn set(pages: &mut impl Change, root: &mut PageNo, key: &[u8], value: &[u8]) -> Result<bool, Error> {
    if key.len() > MAX_KEY || value.len() > MAX_VALUE {
        return Err(Error::TooLong);
    }
    let (mut path, no, page) = way_to(pages, *root, key)?;
    let node = Node::read(&page, no)?;
    let value = match key.len() + value.len() > MAX_HERE {
        true => Value::Long { first: store_long(pages, value)?, length: value.len() },
        false => Value::Here(value),
    };
    let cell = node::leaf_cell(key, &value);
    let mut cells = node.cells()?;
    let found = node.find(key)?;
    match found {
        Ok(at) => {
            free_long(pages, node.value(at)?)?;
            cells[at] = &cell;
        }
        Err(at) => cells.insert(at, &cell),
    }
    // Is it the last one of the whole tree? Then there will probably be more behind it.
    let mut last = found == Err(node.count);
    for (no, page, at) in &path {
        last &= *at == Node::read(page, *no)?.count;
    }
    let mut more = put_or_split(pages, no, true, PageNo(0), &cells, last)?;
    // The page above gets to know about the new one. Then that may be too full, and so on, up to the root.
    while let Some((key, right)) = more {
        let cell = node::branch_cell(&key, right);
        let Some((no, page, at)) = path.pop() else {
            let old = std::mem::replace(root, pages.take()?);
            pages.put(*root, node::write(false, old, &[&cell]))?;
            break;
        };
        let node = Node::read(&page, no)?;
        let mut cells = node.cells()?;
        cells.insert(at, &cell);
        more = put_or_split(pages, no, false, node.child(0)?, &cells, last)?;
    }
    Ok(found.is_err())
}
// ANCHOR_END: set

// ANCHOR: split
/// Writes these entries. If they don't fit, the right half gets a new page: its first key, and its number.
fn put_or_split(
    pages: &mut impl Change,
    no: PageNo,
    leaf: bool,
    first: PageNo,
    cells: &[&[u8]],
    last: bool,
) -> Result<Option<(Vec<u8>, PageNo)>, Error> {
    if node::size(cells) <= FULL {
        pages.put(no, node::write(leaf, first, cells))?;
        return Ok(None);
    }
    // In the middle, by bytes. But whoever fills the tree in order never comes back to the left half, so leave that full.
    let larger = |at: &usize| node::size(&cells[..*at]).max(node::size(&cells[*at..]));
    let at = match last {
        true => cells.len() - if leaf { 1 } else { 2 },
        // (A branch needs one more, because its key in the middle moves up.)
        false => (1..cells.len() - !leaf as usize).min_by_key(larger).unwrap_or(1),
    };
    let right = pages.take()?;
    pages.put(no, node::write(leaf, first, &cells[..at]))?;
    let key = |cell: &[u8]| {
        let length = u16::from_le_bytes([cell[0], cell[1]]) as usize;
        cell[6..6 + length].to_vec()
    };
    let (before, mut up) = (key(cells[at - 1]), key(cells[at]));
    if leaf {
        pages.put(right, node::write(true, PageNo(0), &cells[at..]))?;
        // The page above only needs as much of the key as tells the two halves apart.
        let same = before.iter().zip(&up).take_while(|(a, b)| a == b).count();
        up.truncate(same + 1);
    } else {
        // A branch's key in the middle moves up. Its child becomes the first one on the right.
        let first = PageNo(u32::from_le_bytes([cells[at][2], cells[at][3], cells[at][4], cells[at][5]]));
        pages.put(right, node::write(false, first, &cells[at + 1..]))?;
    }
    Ok(Some((up, right)))
}
// ANCHOR_END: split

// ---- Deleting ----

// ANCHOR: remove
/// Was there something?
pub fn remove(pages: &mut impl Change, root: &mut PageNo, key: &[u8]) -> Result<bool, Error> {
    let (mut path, mut no, page) = way_to(pages, *root, key)?;
    let node = Node::read(&page, no)?;
    let Ok(at) = node.find(key)? else { return Ok(false) };
    free_long(pages, node.value(at)?)?;
    let mut cells = node.cells()?;
    cells.remove(at);
    pages.put(no, node::write(true, PageNo(0), &cells))?;
    let (mut empty, mut small) = (cells.is_empty(), node::size(&cells) < FULL / 4);
    // From here upwards: does the page above lose a child?
    while let Some((above, page, at)) = path.pop() {
        let node = Node::read(&page, above)?;
        let (mut first, mut cells) = (node.child(0)?, node.cells()?);
        if empty {
            pages.free(no)?;
            if at > 0 {
                cells.remove(at - 1);
            } else if node.count > 0 {
                first = node.child(1)?;
                cells.remove(0);
            } else {
                no = above; // that was the only child, so this one goes as well
                continue;
            }
        } else if small && let Some(left) = merge(pages, &node, at)? {
            cells.remove(left);
        } else {
            return Ok(true);
        }
        pages.put(above, node::write(false, first, &cells))?;
        (no, empty, small) = (above, false, node::size(&cells) < FULL / 4);
    }
    if empty {
        pages.put(no, node::write(true, PageNo(0), &[]))?; // nothing is left
    }
    // A root with a single child isn't needed.
    loop {
        let page = pages.page(*root)?;
        let node = Node::read(&page, *root)?;
        if node.leaf || node.count > 0 {
            return Ok(true);
        }
        pages.free(std::mem::replace(root, node.child(0)?))?;
    }
}
// ANCHOR_END: remove

// ANCHOR: merge
/// Puts the child `at` and one of its neighbours into one page, if they fit. Then the key between them, which is returned,
/// isn't needed any more.
fn merge(pages: &mut impl Change, above: &Node, at: usize) -> Result<Option<usize>, Error> {
    for left in [Some(at), at.checked_sub(1)].into_iter().flatten().filter(|l| *l < above.count) {
        let (a, b) = (above.child(left)?, above.child(left + 1)?);
        let (page_a, page_b) = (pages.page(a)?, pages.page(b)?);
        let (node_a, node_b) = (Node::read(&page_a, a)?, Node::read(&page_b, b)?);
        if node_a.leaf != node_b.leaf {
            return Err(Error::Damaged(b));
        }
        let between;
        let mut cells = node_a.cells()?;
        if !node_a.leaf {
            // The first child on the right has no key of its own. The one between them comes down for it.
            between = node::branch_cell(above.key(left)?, node_b.child(0)?);
            cells.push(&between);
        }
        cells.extend(node_b.cells()?);
        if node::size(&cells) <= FULL {
            let first = if node_a.leaf { PageNo(0) } else { node_a.child(0)? };
            pages.put(a, node::write(node_a.leaf, first, &cells))?;
            pages.free(b)?;
            return Ok(Some(left));
        }
    }
    Ok(None)
}
// ANCHOR_END: merge

// ---- Walking through a range ----

/// Key and value
pub type Entry = (Vec<u8>, Vec<u8>);

/// All entries between two bounds, in the order of their keys
pub struct Range<P> {
    pages: P,
    /// The way to where we are: page, and what comes next in there
    path: Path,
    to: Bound<Vec<u8>>,
    /// Otherwise, they're empty.
    values: bool,
    before: Option<Vec<u8>>,
    /// Where it begins, until the first step
    start: Option<(PageNo, Bound<Vec<u8>>)>,
}

impl<P: Pages> Range<P> {
    pub fn new(pages: P, root: PageNo, from: Bound<Vec<u8>>, to: Bound<Vec<u8>>) -> Range<P> {
        Range { pages, path: Path::new(), to, values: true, before: None, start: Some((root, from)) }
    }

    fn begin(&mut self, root: PageNo, from: Bound<Vec<u8>>) -> Result<(), Error> {
        let key = match &from {
            Bound::Included(key) | Bound::Excluded(key) => &key[..],
            Bound::Unbounded => &[],
        };
        let (path, no, page) = way_to(&self.pages, root, key)?;
        let at = match Node::read(&page, no)?.find(key)? {
            Ok(at) => at + matches!(from, Bound::Excluded(_)) as usize,
            Err(at) => at,
        };
        self.path = path.into_iter().map(|(no, page, at)| (no, page, at + 1)).collect();
        self.path.push((no, page, at));
        Ok(())
    }

    // ANCHOR: step
    fn step(&mut self) -> Result<Option<Entry>, Error> {
        if let Some((root, from)) = self.start.take() {
            self.begin(root, from)?;
        }
        while let Some((no, page, at)) = self.path.last_mut() {
            let node = Node::read(page, *no)?;
            if node.leaf && *at < node.count {
                let key = node.key(*at)?;
                let over = match &self.to {
                    Bound::Included(to) => key > &to[..],
                    Bound::Excluded(to) => key >= &to[..],
                    Bound::Unbounded => false,
                };
                if over {
                    break;
                }
                // If the keys don't get larger, a damaged page may lead in circles.
                if self.before.as_ref().is_some_and(|before| key <= &before[..]) {
                    return Err(Error::Damaged(*no));
                }
                let value = if self.values { load(&self.pages, node.value(*at)?)? } else { Vec::new() };
                *at += 1;
                self.before = Some(key.to_vec());
                return Ok(Some((key.to_vec(), value)));
            }
            if node.leaf || *at > node.count {
                self.path.pop();
                continue;
            }
            let child = node.child(*at)?;
            *at += 1;
            let page = self.pages.page(child)?;
            // Only a tree without any keys has an empty leaf.
            let node = Node::read(&page, child)?;
            if self.path.len() >= MAX_DEPTH || node.leaf && node.count == 0 {
                return Err(Error::Damaged(child));
            }
            self.path.push((child, page, 0));
        }
        self.path.clear();
        Ok(None)
    }
    // ANCHOR_END: step
}

impl<P: Pages> Iterator for Range<P> {
    type Item = Result<Entry, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let result = self.step().transpose();
        if matches!(result, Some(Err(_))) {
            self.path.clear(); // nothing comes after an error
        }
        result
    }
}

/// Only the keys. Long values aren't read.
pub struct Keys<P>(Range<P>);

impl<P: Pages> Keys<P> {
    pub fn new(mut range: Range<P>) -> Keys<P> {
        range.values = false;
        Keys(range)
    }
}

impl<P: Pages> Iterator for Keys<P> {
    type Item = Result<Vec<u8>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.0.next().map(|entry| entry.map(|(key, _)| key))
    }
}
