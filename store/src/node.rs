//! What's in one page of the tree.
//!
//! ```text
//! checksum  kind  -  count  first child  -  places of the entries →      ← entries
//! 4         1     1  2      4            4  2 each
//! ```
//!
//! The entries are in any order, only their places are sorted. An entry of a *leaf* has the lengths of key and value
//! (2 and 4 bytes) and both of them. One of a *branch* has the key's length, a child (4 bytes), and the key. This child has
//! the keys from this one on. Those before the first key are in the first child.

use crate::error::Error;
use crate::page::{Bytes, PAGE, Page, PageNo};
use crate::tree::{MAX_KEY, MAX_VALUE};

const LEAF: u8 = 1;
const BRANCH: u8 = 2;
/// A piece of a long value
const PIECE: u8 = 3;
/// Nobody uses it.
pub const FREE: u8 = 4;
/// The first page of a store
pub const HEAD: u8 = 5;

const HEADER: usize = 16;
/// So many bytes are there for entries and their places.
pub const FULL: usize = PAGE - HEADER;
/// In the value's length: the value itself is in pages of its own, and here's only the number of the first.
const LONG: u32 = 1 << 31;

pub struct Node<'a> {
    bytes: &'a [u8; PAGE],
    no: PageNo,
    pub count: usize,
    pub leaf: bool,
}

pub enum Value<'a> {
    Here(&'a [u8]),
    Long { first: PageNo, length: usize },
}

/// One entry of a leaf or a branch
struct Entry<'a> {
    /// Everything that belongs to it
    all: &'a [u8],
    key: &'a [u8],
    /// The value's length, or the child
    number: u32,
    value: &'a [u8],
}

pub fn kind(page: &Page) -> u8 {
    page.bytes()[4]
}

impl<'a> Node<'a> {
    pub fn read(page: &'a Page, no: PageNo) -> Result<Node<'a>, Error> {
        let bytes = page.bytes();
        let count = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
        if ![LEAF, BRANCH].contains(&kind(page)) || count * 2 > FULL {
            return Err(Error::Damaged(no));
        }
        Ok(Node { bytes, no, count, leaf: kind(page) == LEAF })
    }

    // ANCHOR: cell
    /// Nothing here trusts the page: somebody may have written it by hand.
    fn entry(&self, at: usize) -> Option<Entry<'a>> {
        let place = Bytes(self.bytes.get(HEADER + 2 * at..)?).u16().filter(|_| at < self.count)?;
        let all = self.bytes.get(place as usize..)?;
        let mut bytes = Bytes(all);
        let key_length = bytes.u16().filter(|l| *l as usize <= MAX_KEY)?;
        let number = bytes.u32()?;
        let key = bytes.take(key_length as usize)?;
        let value = match self.leaf {
            true if number & LONG != 0 => bytes.take(4)?,
            true => bytes.take(number as usize)?,
            false => &[],
        };
        Some(Entry { all: &all[..all.len() - bytes.0.len()], key, number, value })
    }
    // ANCHOR_END: cell

    fn damaged(&self) -> Error {
        Error::Damaged(self.no)
    }

    pub fn cell(&self, at: usize) -> Result<&'a [u8], Error> {
        self.entry(at).map(|e| e.all).ok_or(self.damaged())
    }

    pub fn cells(&self) -> Result<Vec<&'a [u8]>, Error> {
        let cells = (0..self.count).map(|i| self.cell(i)).collect::<Result<Vec<_>, _>>()?;
        // If they lie over each other, they're larger than the page, and wouldn't fit when it's written again.
        if size(&cells) <= FULL { Ok(cells) } else { Err(self.damaged()) }
    }

    pub fn key(&self, at: usize) -> Result<&'a [u8], Error> {
        self.entry(at).map(|e| e.key).ok_or(self.damaged())
    }

    pub fn value(&self, at: usize) -> Result<Value<'a>, Error> {
        let Entry { number, value, .. } = self.entry(at).filter(|_| self.leaf).ok_or(self.damaged())?;
        if number & LONG == 0 {
            return Ok(Value::Here(value));
        }
        let length = (number & !LONG) as usize;
        let first = Bytes(value).u32().filter(|_| length <= MAX_VALUE).ok_or(self.damaged())?;
        Ok(Value::Long { first: PageNo(first), length })
    }

    /// There's one more child than there are keys.
    pub fn child(&self, at: usize) -> Result<PageNo, Error> {
        if self.leaf {
            return Err(self.damaged());
        }
        match at.checked_sub(1) {
            None => {
                Ok(PageNo(u32::from_le_bytes([self.bytes[8], self.bytes[9], self.bytes[10], self.bytes[11]])))
            }
            Some(at) => self.entry(at).map(|e| PageNo(e.number)).ok_or(self.damaged()),
        }
    }

    // ANCHOR: find
    /// `Ok`: it's there. `Err`: it isn't, but it would belong there.
    pub fn find(&self, key: &[u8]) -> Result<Result<usize, usize>, Error> {
        let (mut low, mut high) = (0, self.count);
        while low < high {
            let middle = (low + high) / 2;
            match self.key(middle)?.cmp(key) {
                std::cmp::Ordering::Less => low = middle + 1,
                std::cmp::Ordering::Equal => return Ok(Ok(middle)),
                std::cmp::Ordering::Greater => high = middle,
            }
        }
        Ok(Err(low))
    }

    /// In which child is this key, if anywhere?
    pub fn child_with(&self, key: &[u8]) -> Result<usize, Error> {
        Ok(self.find(key)?.map_or_else(|at| at, |at| at + 1))
    }
    // ANCHOR_END: find
}

pub fn leaf_cell(key: &[u8], value: &Value) -> Vec<u8> {
    let (number, value) = match value {
        Value::Here(value) => (value.len() as u32, value.to_vec()),
        Value::Long { first, length } => (*length as u32 | LONG, first.0.to_le_bytes().to_vec()),
    };
    [&(key.len() as u16).to_le_bytes()[..], &number.to_le_bytes(), key, &value].concat()
}

pub fn branch_cell(key: &[u8], child: PageNo) -> Vec<u8> {
    [&(key.len() as u16).to_le_bytes()[..], &child.0.to_le_bytes(), key].concat()
}

/// How much space these entries need, with their places
pub fn size(cells: &[&[u8]]) -> usize {
    cells.iter().map(|c| c.len() + 2).sum()
}

/// A page with these entries. They must fit. `first` only matters for a branch.
pub fn write(leaf: bool, first: PageNo, cells: &[&[u8]]) -> Page {
    let mut page = Page::default();
    let bytes = page.bytes_mut();
    bytes[4] = if leaf { LEAF } else { BRANCH };
    bytes[6..8].copy_from_slice(&(cells.len() as u16).to_le_bytes());
    bytes[8..12].copy_from_slice(&first.0.to_le_bytes());
    let mut end = PAGE;
    for (i, cell) in cells.iter().enumerate() {
        end -= cell.len();
        bytes[end..end + cell.len()].copy_from_slice(cell);
        bytes[HEADER + 2 * i..][..2].copy_from_slice(&(end as u16).to_le_bytes());
    }
    page
}

/// A piece of a long value, and where it goes on. Page 0 stands for the end.
pub fn write_piece(data: &[u8], next: PageNo) -> Page {
    let mut page = Page::default();
    let bytes = page.bytes_mut();
    bytes[4] = PIECE;
    bytes[6..8].copy_from_slice(&(data.len() as u16).to_le_bytes());
    bytes[8..12].copy_from_slice(&next.0.to_le_bytes());
    bytes[HEADER..HEADER + data.len()].copy_from_slice(data);
    page
}

/// `length`: so much must be in there.
pub fn read_piece(page: &Page, no: PageNo, length: usize) -> Result<(&[u8], PageNo), Error> {
    let mut header = Bytes(&page.bytes()[6..]);
    let (Some(found), Some(next)) = (header.u16(), header.u32()) else { return Err(Error::Damaged(no)) };
    let data = page.bytes()[HEADER..].get(..length);
    match data {
        Some(data) if kind(page) == PIECE && found as usize == length => Ok((data, PageNo(next))),
        _ => Err(Error::Damaged(no)),
    }
}
