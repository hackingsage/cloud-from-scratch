use net::wire::{Mac, arp, checksum, ethernet, icmp, ipv4};
use std::net::Ipv4Addr;

const US: Mac = Mac([2, 0, 0, 0, 0, 2]);
const THEM: Mac = Mac([2, 0, 0, 0, 0, 1]);
const OUR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 2);
const THEIR_IP: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 1);

/// Nothing that was cut off may be understood, or cause a panic.
fn cut_off(bytes: &[u8], understood: impl Fn(&[u8]) -> bool) {
    assert!(understood(bytes));
    for length in 0..bytes.len() {
        assert!(!understood(&bytes[..length]), "{length} of {} bytes", bytes.len());
    }
}

#[test]
fn arp_there_and_back() {
    let question = arp::Packet { op: arp::Op::Ask, sender: (US, OUR_IP), target: (Mac::UNKNOWN, THEIR_IP) };
    let mut bytes = Vec::new();
    question.write(&mut bytes);
    // As Linux has written it on the card, only with other addresses
    let expected = "0001080006040001 020000000002 0a070002 000000000000 0a070001".replace(' ', "");
    assert_eq!(hex(&bytes), expected);
    assert_eq!(arp::Packet::parse(&bytes), Some(question));
    cut_off(&bytes, |b| arp::Packet::parse(b).is_some());
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn frame_there_and_back() {
    let mut bytes = Vec::new();
    ethernet::Frame { to: THEM, from: US, kind: ethernet::ARP, payload: b"hello" }.write(&mut bytes);
    let frame = ethernet::Frame::parse(&bytes).unwrap();
    assert_eq!((frame.to, frame.from, frame.kind, frame.payload), (THEM, US, 0x0806, &b"hello"[..]));
    assert!(ethernet::Frame::parse(&bytes[..13]).is_none());
}

#[test]
fn checksum_of_the_rfc() {
    // RFC 1071, section 3: the sum is ddf2, and the checksum is its opposite.
    let bytes = [0x00, 0x01, 0xf2, 0x03, 0xf4, 0xf5, 0xf6, 0xf7];
    assert_eq!(checksum(&[&bytes]), !0xddf2);
    assert_eq!(checksum(&[&bytes[..4], &bytes[4..]]), !0xddf2);
}

#[test]
fn checksum_of_an_odd_length() {
    assert_eq!(checksum(&[&[0x12, 0x34, 0x56]]), checksum(&[&[0x12, 0x34, 0x56, 0x00]]));
    assert_eq!(checksum(&[&[0xff; 100_000]]), 0, "many carries");
}

#[test]
fn ip_there_and_back() {
    let packet = ipv4::Packet { from: OUR_IP, to: THEIR_IP, protocol: 6, ttl: 64, payload: b"some data" };
    let mut bytes = Vec::new();
    packet.write(&mut bytes);
    assert_eq!(ipv4::Packet::parse(&bytes), Some(packet));
    cut_off(&bytes, |b| ipv4::Packet::parse(b).is_some());
    // Each single bit of the header counts
    for bit in 0..160 {
        let mut damaged = bytes.clone();
        damaged[bit / 8] ^= 1 << (bit % 8);
        assert!(ipv4::Packet::parse(&damaged).is_none(), "bit {bit}");
    }
}

#[test]
fn echo_there_and_back() {
    let echo = icmp::Echo { reply: false, id: 7, number: 3, data: b"abc" };
    let mut bytes = Vec::new();
    echo.write(&mut bytes);
    assert_eq!(icmp::Echo::parse(&bytes), Some(echo));
    cut_off(&bytes, |b| icmp::Echo::parse(b).is_some());
}
