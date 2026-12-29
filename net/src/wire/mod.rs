//! Bytes to values, and back. Whatever is wrong gives `None`, and nothing here can panic.

pub mod arp;
pub mod ethernet;
pub mod icmp;
pub mod ipv4;
pub mod tcp;

use std::net::Ipv4Addr;

/// The address of a network card.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    pub const ALL: Mac = Mac([0xff; 6]);
    pub const UNKNOWN: Mac = Mac([0; 6]);
    /// Ours. The 2 at the beginning means "made up here", and not by a manufacturer.
    pub const OURS: Mac = Mac([2, 0, 0, 0, 0, 2]);

    /// Meant for one card, and not for a group.
    pub fn is_single(self) -> bool {
        self.0[0] & 1 == 0 && self != Mac::UNKNOWN
    }
}

// ANCHOR: reader
/// Takes piece after piece from the front, as long as there's enough.
pub(crate) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Reader<'a> {
        Reader(bytes)
    }

    pub fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(part)
    }

    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub fn u8(&mut self) -> Option<u8> {
        self.array().map(u8::from_be_bytes)
    }

    pub fn u16(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub fn u32(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub fn mac(&mut self) -> Option<Mac> {
        self.array().map(Mac)
    }

    pub fn ip(&mut self) -> Option<Ipv4Addr> {
        self.array::<4>().map(Ipv4Addr::from)
    }

    pub fn rest(self) -> &'a [u8] {
        self.0
    }
}
// ANCHOR_END: reader

// ANCHOR: checksum
/// The checksum of the internet (RFC 1071): add up all pairs of bytes, add the carries, and turn all bits around. If the
/// right checksum is among the bytes already, the result is 0. Only the last part may have an odd length.
pub fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u64;
    for part in parts {
        let mut pairs = part.chunks_exact(2);
        for pair in &mut pairs {
            sum += u16::from_be_bytes([pair[0], pair[1]]) as u64;
        }
        if let [last] = pairs.remainder() {
            sum += (*last as u64) << 8;
        }
    }
    while sum > 0xffff {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}
// ANCHOR_END: checksum
