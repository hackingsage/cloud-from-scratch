//! From one machine to another, over any number of networks. Without any promise that it arrives.

use super::{Reader, checksum};
use std::net::Ipv4Addr;

pub const ICMP: u8 = 1;
pub const TCP: u8 = 6;

#[derive(Clone, PartialEq, Debug)]
pub struct Packet<'a> {
    pub from: Ipv4Addr,
    pub to: Ipv4Addr,
    pub protocol: u8,
    /// How many routers may still pass it on
    pub ttl: u8,
    pub payload: &'a [u8],
}

/// Without options
const HEADER: usize = 20;
/// "Don't cut this packet into pieces"
const DONT_FRAGMENT: u16 = 0x4000;

impl<'a> Packet<'a> {
    // ANCHOR: parse
    pub fn parse(bytes: &'a [u8]) -> Option<Packet<'a>> {
        let mut r = Reader::new(bytes);
        let first = r.u8()?;
        let header = (first & 15) as usize * 4;
        let _service = r.u8()?;
        let length = r.u16()? as usize;
        if first >> 4 != 4 || header < HEADER || length < header {
            return None;
        }
        // What's behind `length` is only there to fill up the frame.
        let bytes = bytes.get(..length)?;
        if checksum(&[bytes.get(..header)?]) != 0 {
            return None;
        }
        let _id = r.u16()?;
        if r.u16()? & !DONT_FRAGMENT != 0 {
            return None; // shortcut: a piece of a larger packet, put them together if somebody really sends any
        }
        let (ttl, protocol, _checksum) = (r.u8()?, r.u8()?, r.u16()?);
        Some(Packet { from: r.ip()?, to: r.ip()?, protocol, ttl, payload: bytes.get(header..)? })
    }
    // ANCHOR_END: parse

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.header(self.payload.len()));
        out.extend(self.payload);
    }

    /// Only the header, for a payload of this length.
    pub fn header(&self, length: usize) -> [u8; HEADER] {
        let mut header = [0; HEADER];
        header[0] = 4 << 4 | (HEADER / 4) as u8;
        header[2..4].copy_from_slice(&((HEADER + length) as u16).to_be_bytes());
        header[6..8].copy_from_slice(&DONT_FRAGMENT.to_be_bytes());
        header[8] = self.ttl;
        header[9] = self.protocol;
        header[12..16].copy_from_slice(&self.from.octets());
        header[16..20].copy_from_slice(&self.to.octets());
        let sum = checksum(&[&header]);
        header[10..12].copy_from_slice(&sum.to_be_bytes());
        header
    }
}
