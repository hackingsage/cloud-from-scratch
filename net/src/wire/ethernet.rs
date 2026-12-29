//! What travels over a cable: from one card to another one in the same network.

use super::{Mac, Reader};

pub const IPV4: u16 = 0x0800;
pub const ARP: u16 = 0x0806;

// ANCHOR: frame
#[derive(Clone, PartialEq, Debug)]
pub struct Frame<'a> {
    pub to: Mac,
    pub from: Mac,
    /// What's inside
    pub kind: u16,
    /// Small frames are filled up with rubbish to 60 bytes, so this can be longer than what's really inside.
    pub payload: &'a [u8],
}

impl<'a> Frame<'a> {
    pub fn parse(bytes: &'a [u8]) -> Option<Frame<'a>> {
        let mut r = Reader::new(bytes);
        Some(Frame { to: r.mac()?, from: r.mac()?, kind: r.u16()?, payload: r.rest() })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(self.to.0);
        out.extend(self.from.0);
        out.extend(self.kind.to_be_bytes());
        out.extend(self.payload);
    }
}
// ANCHOR_END: frame
