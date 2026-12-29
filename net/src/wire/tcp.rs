//! One segment of TCP: a piece of the stream, and what the sender knows about the other direction.

use super::{Reader, checksum};
use crate::seq::Seq;
use std::net::Ipv4Addr;

// ANCHOR: segment
#[derive(Clone, PartialEq, Debug)]
pub struct Segment<'a> {
    pub from: u16,
    pub to: u16,
    /// The number of the first byte in here. SYN and FIN count as one byte each.
    pub seq: Seq,
    /// "I have everything before this number."
    pub ack: Option<Seq>,
    /// Hello
    pub syn: bool,
    /// That was my last byte
    pub fin: bool,
    /// This connection doesn't exist (any more)
    pub rst: bool,
    /// Don't wait for more, give it to the program
    pub push: bool,
    /// How much more I can take
    pub window: u16,
    pub options: Options,
    pub data: &'a [u8],
}
// ANCHOR_END: segment

/// Only in a hello
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Options {
    /// The largest piece that I can take
    pub mss: Option<u16>,
    /// My windows are to be shifted to the left by this many bits.
    pub scale: Option<u8>,
}

const HEADER: usize = 20;
const FIN: u8 = 1;
const SYN: u8 = 2;
const RST: u8 = 4;
const PSH: u8 = 8;
const ACK: u8 = 16;

impl<'a> Segment<'a> {
    pub fn empty(from: u16, to: u16, seq: Seq) -> Segment<'static> {
        Segment {
            from,
            to,
            seq,
            ack: None,
            syn: false,
            fin: false,
            rst: false,
            push: false,
            window: 0,
            options: Options::default(),
            data: &[],
        }
    }

    /// How many numbers it takes up.
    pub fn length(&self) -> u32 {
        self.data.len() as u32 + self.syn as u32 + self.fin as u32
    }

    /// The checksum covers the addresses, too. So a segment that was brought to the wrong machine is noticed.
    pub fn parse(source: Ipv4Addr, target: Ipv4Addr, bytes: &'a [u8]) -> Option<Segment<'a>> {
        let mut r = Reader::new(bytes);
        let (from, to, seq, ack) = (r.u16()?, r.u16()?, Seq(r.u32()?), Seq(r.u32()?));
        let header = (r.u8()? >> 4) as usize * 4;
        let flags = r.u8()?;
        let window = r.u16()?;
        let (_checksum, _urgent) = (r.u16()?, r.u16()?);
        let options = Options::parse(bytes.get(HEADER..header)?)?;
        let data = bytes.get(header..)?;
        if checksum(&[&for_checksum(source, target, bytes.len()), bytes]) != 0 {
            return None;
        }
        let is = |flag| flags & flag != 0;
        let ack = is(ACK).then_some(ack);
        Some(Segment {
            from,
            to,
            seq,
            ack,
            syn: is(SYN),
            fin: is(FIN),
            rst: is(RST),
            push: is(PSH),
            window,
            options,
            data,
        })
    }

    pub fn write(&self, source: Ipv4Addr, target: Ipv4Addr, out: &mut Vec<u8>) {
        let start = out.len();
        let flag = |on: bool, flag| if on { flag } else { 0 };
        let flags = flag(self.fin, FIN)
            | flag(self.syn, SYN)
            | flag(self.rst, RST)
            | flag(self.push, PSH)
            | flag(self.ack.is_some(), ACK);
        out.extend(self.from.to_be_bytes());
        out.extend(self.to.to_be_bytes());
        out.extend(self.seq.0.to_be_bytes());
        out.extend(self.ack.map_or(0, |a| a.0).to_be_bytes());
        let options = self.options.length();
        out.extend([(((HEADER + options) / 4) << 4) as u8, flags]);
        out.extend(self.window.to_be_bytes());
        out.extend([0; 4]); // the checksum comes later, and nothing is urgent
        self.options.write(out);
        out.extend(self.data);
        let segment = &mut out[start..];
        let sum = checksum(&[&for_checksum(source, target, segment.len()), segment]);
        segment[16..18].copy_from_slice(&sum.to_be_bytes());
    }
}

/// What the checksum covers in addition: the addresses, the protocol, and the length.
fn for_checksum(source: Ipv4Addr, target: Ipv4Addr, length: usize) -> [u8; 12] {
    let ([a, b, c, d], [e, f, g, h], [i, j]) =
        (source.octets(), target.octets(), (length as u16).to_be_bytes());
    [a, b, c, d, e, f, g, h, 0, super::ipv4::TCP, i, j]
}

impl Options {
    // ANCHOR: options
    fn parse(bytes: &[u8]) -> Option<Options> {
        let mut options = Options::default();
        let mut r = Reader::new(bytes);
        while let Some(kind) = r.u8() {
            match kind {
                0 => break,    // the end
                1 => continue, // only a placeholder
                _ => {}
            }
            // The length counts the two bytes that we've read already. A 0 here has caused endless loops elsewhere.
            let value = r.u8().and_then(|length| r.take((length as usize).checked_sub(2)?))?;
            match (kind, value) {
                (2, &[a, b]) => options.mss = Some(u16::from_be_bytes([a, b])),
                (3, &[scale]) => options.scale = Some(scale.min(14)),
                (2 | 3, _) => return None,
                _ => {} // nobody has to know all of them
            }
        }
        Some(options)
    }
    // ANCHOR_END: options

    fn length(&self) -> usize {
        self.mss.map_or(0, |_| 4) + self.scale.map_or(0, |_| 4)
    }

    fn write(&self, out: &mut Vec<u8>) {
        if let Some(mss) = self.mss {
            let [a, b] = mss.to_be_bytes();
            out.extend([2, 4, a, b]);
        }
        if let Some(scale) = self.scale {
            out.extend([1, 3, 3, scale]); // the placeholder makes it four bytes
        }
    }
}
