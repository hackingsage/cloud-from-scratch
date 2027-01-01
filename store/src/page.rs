//! One page: 4 KiB that are read and written together, with a checksum in front.

use crate::crc::crc32c;

pub const PAGE: usize = 4096;

/// Where it is in the file: at this times 4096.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct PageNo(pub u32);

impl PageNo {
    pub fn place(self) -> u64 {
        self.0 as u64 * PAGE as u64
    }
}

#[derive(Clone)]
pub struct Page(Box<[u8; PAGE]>);

impl Default for Page {
    fn default() -> Page {
        Page(Box::new([0; PAGE]))
    }
}

impl Page {
    pub fn bytes(&self) -> &[u8; PAGE] {
        &self.0
    }

    pub fn bytes_mut(&mut self) -> &mut [u8; PAGE] {
        &mut self.0
    }

    // ANCHOR: seal
    /// The number is part of it. Otherwise, nobody would notice a good page at the wrong place.
    fn sum(&self, no: PageNo) -> u32 {
        crc32c(crc32c(0, &no.0.to_le_bytes()), &self.0[4..])
    }

    /// Before it's written
    pub fn seal(&mut self, no: PageNo) {
        let sum = self.sum(no);
        self.0[..4].copy_from_slice(&sum.to_le_bytes());
    }

    /// After it was read
    pub fn is_whole(&self, no: PageNo) -> bool {
        self.seal_found() == self.sum(no)
    }
    // ANCHOR_END: seal

    pub fn seal_found(&self) -> u32 {
        u32::from_le_bytes([self.0[0], self.0[1], self.0[2], self.0[3]])
    }
}

/// Reads numbers and pieces one after the other, and gives `None` instead of reading behind the end.
pub struct Bytes<'a>(pub &'a [u8]);

impl<'a> Bytes<'a> {
    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (front, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(front)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (front, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*front)
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array::<1>().map(|[b]| b)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub fn u64(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }
}
