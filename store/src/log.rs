//! The log's format. All changed pages of a transaction go to its end, and the last one says "commit".
//!
//! ```text
//! header: magic 8, name of the store 8, salt 8, version 2, has begun again 2, checksum 4
//! entry:  page number 4, pages of the store 4 (only in the last of a commit, otherwise 0), salt 8, entry 4, checksum 4, page 4096
//! ```
//!
//! An entry's checksum goes on from the one before. So each depends on all before it, and the first one on the header.

use crate::crc::crc32c;
use crate::disk::File;
use crate::page::{Bytes, PAGE, Page, PageNo};
use std::collections::HashMap;
use std::io;

const MAGIC: [u8; 8] = *b"storelog";
pub const VERSION: u16 = 1;
pub const HEADER: u64 = 32;
const ENTRY: usize = 24;
/// So much is written at once.
const AT_ONCE: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Header {
    /// Which store does it belong to?
    pub name: u64,
    /// Another one each time when the log begins again. So nobody takes leftovers from before for new entries.
    pub salt: u64,
    /// It has begun again at least once. So there must be something in the tree's file.
    pub again: bool,
}

impl Header {
    /// For the next time when the log begins from the front
    pub fn next(&self) -> Header {
        Header { salt: self.salt.wrapping_add(1), again: true, ..*self }
    }

    fn bytes(&self) -> [u8; HEADER as usize] {
        let mut bytes = [0; HEADER as usize];
        bytes[..8].copy_from_slice(&MAGIC);
        bytes[8..16].copy_from_slice(&self.name.to_le_bytes());
        bytes[16..24].copy_from_slice(&self.salt.to_le_bytes());
        bytes[24..26].copy_from_slice(&VERSION.to_le_bytes());
        bytes[26..28].copy_from_slice(&(self.again as u16).to_le_bytes());
        let sum = crc32c(0, &bytes[..28]);
        bytes[28..].copy_from_slice(&sum.to_le_bytes());
        bytes
    }

    /// Where the chain of checksums begins
    pub fn sum(&self) -> u32 {
        crc32c(0, &self.bytes()[..28])
    }

    pub fn read(file: &dyn File) -> io::Result<Option<Header>> {
        let mut bytes = [0; HEADER as usize];
        file.read_at(&mut bytes, 0)?;
        let mut numbers = Bytes(&bytes[8..]);
        let header = numbers.u64().zip(numbers.u64()).zip(numbers.u32());
        let header = header.map(|((name, salt), rest)| Header { name, salt, again: rest >> 16 != 0 });
        Ok(header.filter(|h| h.bytes() == bytes))
    }

    /// Not before this is saved may the first new entry be written. Otherwise, a power cut could leave the old header
    /// together with the first old entries, and an old state would be copied over a newer one.
    pub fn write(&self, file: &dyn File) -> io::Result<()> {
        file.write_at(&self.bytes(), 0)?;
        file.save()
    }
}

/// Entries are counted from 1.
fn place(entry: u64) -> u64 {
    HEADER + (entry - 1) * (ENTRY + PAGE) as u64
}

// ANCHOR: entry
fn entry_header(
    header: &Header,
    entry: u64,
    no: PageNo,
    total: u32,
    page: &Page,
    before: u32,
) -> [u8; ENTRY] {
    let mut bytes = [0; ENTRY];
    bytes[..4].copy_from_slice(&no.0.to_le_bytes());
    bytes[4..8].copy_from_slice(&total.to_le_bytes());
    bytes[8..16].copy_from_slice(&header.salt.to_le_bytes());
    bytes[16..20].copy_from_slice(&(entry as u32).to_le_bytes());
    // The page has a checksum of its own, so that one is enough here.
    let sum = crc32c(crc32c(before, &bytes[..20]), &page.seal_found().to_le_bytes());
    bytes[20..].copy_from_slice(&sum.to_le_bytes());
    bytes
}

/// Writes one transaction behind the entry `end`. Returns the last checksum. Nothing is saved yet.
pub fn append(
    file: &dyn File,
    header: &Header,
    end: u64,
    mut sum: u32,
    pages: &[(PageNo, &Page)],
    total: u32,
) -> io::Result<u32> {
    let mut entry = end;
    for some in pages.chunks(AT_ONCE) {
        let (first, mut bytes) = (entry + 1, Vec::with_capacity(some.len() * (ENTRY + PAGE)));
        for (no, page) in some {
            entry += 1;
            let last = entry == end + pages.len() as u64;
            let head = entry_header(header, entry, *no, if last { total } else { 0 }, page, sum);
            sum = u32::from_le_bytes([head[20], head[21], head[22], head[23]]);
            bytes.extend(head);
            bytes.extend(page.bytes());
        }
        file.write_at(&bytes, place(first))?;
    }
    Ok(sum)
}
// ANCHOR_END: entry

/// The page in this entry, if it's whole
pub fn page(file: &dyn File, entry: u64, no: PageNo) -> io::Result<Option<Page>> {
    let mut page = Page::default();
    let count = file.read_at(page.bytes_mut(), place(entry) + ENTRY as u64)?;
    Ok(Some(page).filter(|p| count == PAGE && p.is_whole(no)))
}

/// What's in the log after the last commit
#[derive(Default)]
pub struct Found {
    /// The newest entry for each page
    pub pages: HashMap<PageNo, u64>,
    /// How many pages the store has. 0: there's no commit.
    pub total: u32,
    /// The entry with the last commit
    pub end: u64,
}

// ANCHOR: recover
/// Reads from the front up to the first entry that isn't right, and forgets what's behind the last commit.
pub fn recover(file: &dyn File, header: &Header) -> io::Result<Found> {
    let (mut found, mut open) = (Found::default(), Vec::new());
    let mut sum = header.sum();
    let mut bytes = vec![0; ENTRY + PAGE];
    for entry in 1.. {
        if file.read_at(&mut bytes, place(entry))? < bytes.len() {
            break;
        }
        let mut page = Page::default();
        page.bytes_mut().copy_from_slice(&bytes[ENTRY..]);
        let mut numbers = Bytes(&bytes);
        let (Some(no), Some(total)) = (numbers.u32().map(PageNo), numbers.u32()) else { break };
        let right = entry_header(header, entry, no, total, &page, sum);
        if right != bytes[..ENTRY] || !page.is_whole(no) {
            break;
        }
        sum = u32::from_le_bytes([right[20], right[21], right[22], right[23]]);
        open.push((no, entry));
        if total != 0 {
            found.pages.extend(open.drain(..)); // now it has really happened
            (found.total, found.end) = (total, entry);
        }
    }
    Ok(found)
}
// ANCHOR_END: recover

// ANCHOR: again
/// Writes everything up to this entry once more, just as it is, and saves it. Saving alone isn't enough: if that has failed
/// for the program before us, Linux believes that it's done, and would say "saved" without doing anything.
pub fn write_again(file: &dyn File, end: u64) -> io::Result<()> {
    let (mut at, end) = (0, place(end + 1));
    let mut bytes = vec![0; AT_ONCE * PAGE];
    while at < end {
        let most = bytes.len().min((end - at) as usize);
        let count = file.read_at(&mut bytes[..most], at)?;
        if count == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        file.write_at(&bytes[..count], at)?;
        at += count as u64;
    }
    file.save()
}
// ANCHOR_END: again
