use net::seq::Seq;
use net::wire::tcp::{Options, Segment};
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

#[test]
fn seq_runs_over() {
    for start in [0u32, 1, 1 << 31, u32::MAX - 5, u32::MAX] {
        let a = Seq(start);
        let b = a + 10;
        assert!(a.before(b) && !b.before(a) && !a.before(a));
        assert_eq!((b.since(a), a.since(b)), (10, -10));
        assert!(a.in_window(a, 1) && !a.in_window(a, 0) && b.in_window(a, 11) && !b.in_window(a, 10));
        assert!(!a.in_window(b, 1000), "it's before the window");
    }
}

/// The packets of a conversation between two Linux programs.
fn recorded() -> Vec<Vec<u8>> {
    let bytes = |line: &str| {
        (0..line.len() / 2).map(|i| u8::from_str_radix(&line[2 * i..2 * i + 2], 16).unwrap()).collect()
    };
    include_str!("recorded.txt").lines().skip(1).map(bytes).collect()
}

#[test]
fn real_segments() {
    let all = recorded();
    let segments: Vec<Segment> = all
        .iter()
        .map(|packet| {
            let packet = ipv4::Packet::parse(packet).unwrap();
            Segment::parse(packet.from, packet.to, packet.payload).unwrap()
        })
        .collect();
    let hello = &segments[0];
    assert_eq!((hello.from, hello.to, hello.seq, hello.ack), (48138, 80, Seq(1530857093), None));
    assert!(hello.syn && !hello.fin && !hello.rst && hello.data.is_empty() && hello.length() == 1);
    assert_eq!((hello.window, &hello.options), (64240, &Options { mss: Some(1460), scale: Some(10) }));
    assert_eq!(segments[1].ack, Some(hello.seq + 1));
    assert_eq!((segments[3].data, segments[3].push, segments[3].length()), (&b"hello"[..], true, 5));
    assert_eq!(segments[5].data, b"hello back");
    assert!(segments[7].fin && segments[7].length() == 1);
    assert_eq!(segments[9].ack, Some(segments[8].seq + 1));
}

#[test]
fn segments_there_and_back() {
    let options = Options { mss: Some(1460), scale: Some(3) };
    let mut all = Vec::new();
    for flags in 0..32 {
        let bit = |n: u32| flags >> n & 1 == 1;
        all.push(Segment {
            from: 1234,
            to: 80,
            seq: Seq(77),
            ack: bit(0).then_some(Seq(99)),
            syn: bit(1),
            fin: bit(2),
            rst: bit(3),
            push: bit(4),
            window: 5000,
            options: if bit(1) { options } else { Options::default() },
            data: if bit(2) { b"data" } else { b"" },
        });
    }
    for segment in all {
        let mut bytes = Vec::new();
        segment.write(OUR_IP, THEIR_IP, &mut bytes);
        assert_eq!(Segment::parse(OUR_IP, THEIR_IP, &bytes), Some(segment));
        cut_off(&bytes, |b| Segment::parse(OUR_IP, THEIR_IP, b).is_some());
        assert!(
            Segment::parse(Ipv4Addr::new(10, 7, 0, 3), THEIR_IP, &bytes).is_none(),
            "the addresses count, too"
        );
    }
}

/// A hello with these bytes as options.
fn with_options(options: &[u8]) -> Option<Options> {
    let mut bytes = Vec::new();
    let segment = Segment { syn: true, ..Segment::empty(1, 2, Seq(3)) };
    segment.write(OUR_IP, THEIR_IP, &mut bytes);
    bytes.extend(options);
    bytes[12] = (((20 + options.len()) / 4) << 4) as u8;
    bytes[16..18].fill(0);
    let length = (bytes.len() as u16).to_be_bytes();
    let sum = checksum(&[&OUR_IP.octets(), &THEIR_IP.octets(), &[0, 6], &length, &bytes]);
    bytes[16..18].copy_from_slice(&sum.to_be_bytes());
    Segment::parse(OUR_IP, THEIR_IP, &bytes).map(|s| s.options)
}

#[test]
fn strange_options() {
    let mss = |n| Some(Options { mss: Some(n), scale: None });
    assert_eq!(with_options(&[2, 4, 5, 180]), mss(1460));
    assert_eq!(with_options(&[1, 1, 1, 1, 2, 4, 5, 180]), mss(1460), "placeholders");
    assert_eq!(with_options(&[99, 4, 7, 7, 2, 4, 5, 180]), mss(1460), "an unknown one is skipped");
    assert_eq!(
        with_options(&[0, 0, 0, 0, 2, 4, 5, 180]),
        Some(Options::default()),
        "nothing counts after the end"
    );
    assert_eq!(with_options(&[3, 3, 200, 0]), Some(Options { mss: None, scale: Some(14) }));
    assert_eq!(with_options(&[99, 0, 2, 4, 5, 180, 0, 0]), None, "a length of 0 would never end");
    assert_eq!(with_options(&[99, 1, 2, 4]), None);
    assert_eq!(with_options(&[1, 1, 99, 40]), None, "longer than there's space");
    assert_eq!(with_options(&[2, 3, 5, 0]), None, "a wrong length");
}
