//! "Who has this IP address?" "I do, and this is my card."

use super::{Mac, Reader};
use std::net::Ipv4Addr;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Op {
    Ask,
    Answer,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Packet {
    pub op: Op,
    pub sender: (Mac, Ipv4Addr),
    pub target: (Mac, Ipv4Addr),
}

/// Addresses of Ethernet cards for addresses of IPv4, with 6 and 4 bytes. ARP was made for others, too.
const KIND: [u8; 6] = [0, 1, 8, 0, 6, 4];

impl Packet {
    pub fn parse(bytes: &[u8]) -> Option<Packet> {
        let mut r = Reader::new(bytes);
        if r.array()? != KIND {
            return None;
        }
        let op = match r.u16()? {
            1 => Op::Ask,
            2 => Op::Answer,
            _ => return None,
        };
        Some(Packet { op, sender: (r.mac()?, r.ip()?), target: (r.mac()?, r.ip()?) })
    }

    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend(KIND);
        out.extend(if self.op == Op::Ask { [0, 1] } else { [0, 2] });
        for (mac, ip) in [self.sender, self.target] {
            out.extend(mac.0);
            out.extend(ip.octets());
        }
    }
}
