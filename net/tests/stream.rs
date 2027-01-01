mod common;
#[path = "common/world.rs"]
mod world;

use common::Dice;
use net::connection::{Connection, State::*};
use net::seq::Seq;
use net::wire::tcp::Segment;
use std::time::{Duration, Instant};
use world::{World, ends, look};

const S: Duration = Duration::from_secs(1);

fn connected(first: [u32; 2]) -> World<Connection> {
    let now = Instant::now();
    let mut a = Connection::connect(ends(1), Seq(first[0]), now);
    let b = Connection::accept(ends(2), Seq(first[1]), &a.next_segment(now).unwrap(), now);
    let mut world = World::new(1, a, b, now);
    world.run(S, |w| w.sides.iter().all(|s| s.state() == Established));
    world
}

/// Both sides send this, read everything, and say goodbye.
fn exchange(world: &mut World<Connection>, data: [&[u8]; 2], limit: Duration) {
    let (mut sent, mut got, mut over) = ([0, 0], [Vec::<u8>::new(), Vec::<u8>::new()], [false; 2]);
    let mut space = vec![0; 50_000];
    world.run(limit, |w| {
        for i in [0, 1] {
            let side = &mut w.sides[i];
            if sent[i] < data[i].len() {
                sent[i] += side.write(&data[i][sent[i]..]).unwrap();
            }
            if sent[i] == data[i].len() {
                side.close();
            }
            while !over[i] {
                match side.read(&mut space).unwrap() {
                    Some(0) => over[i] = true,
                    Some(n) => got[i].extend(&space[..n]),
                    None => break,
                }
            }
        }
        over == [true; 2]
    });
    assert!(got[0] == data[1] && got[1] == data[0], "{} and {} bytes", got[0].len(), got[1].len());
}

#[test]
fn megabytes_in_both_directions() {
    let (a, b) = (Dice::new(1).bytes(3 << 20), Dice::new(2).bytes(1 << 20));
    exchange(&mut connected([1, 2]), [&a, &b], 60 * S);
}

#[test]
fn runs_over() {
    let data = Dice::new(1).bytes(300_000);
    for before in [1, 1460, 100_000] {
        exchange(&mut connected([u32::MAX - before, (1 << 31) - before]), [&data, &data], 60 * S);
    }
}

/// One side that we feed by hand. It expects number 1000.
fn by_hand() -> (Connection, Instant) {
    let now = Instant::now();
    let hello = Segment { syn: true, window: 60_000, ..Segment::empty(1001, 1002, Seq(999)) };
    let mut b = Connection::accept(ends(2), Seq(0), &hello, now);
    b.next_segment(now).unwrap();
    b.arrived(now, &piece(0, b"", false));
    assert_eq!(b.state(), Established);
    (b, now)
}

fn piece(offset: usize, data: &[u8], fin: bool) -> Segment<'_> {
    Segment { ack: Some(Seq(1)), window: 60_000, fin, data, ..Segment::empty(1001, 1002, Seq(1000) + offset) }
}

fn read_all(b: &mut Connection) -> (Vec<u8>, bool) {
    let (mut all, mut space) = (Vec::<u8>::new(), [0; 7]);
    loop {
        match b.read(&mut space).unwrap() {
            Some(0) => return (all, true),
            Some(n) => all.extend(&space[..n]),
            None => return (all, false),
        }
    }
}

#[test]
fn any_order() {
    // Six pieces, some of which overlap, in all 720 orders, and the end in one of them
    let text = b"the quick brown fox jumps over the lazy dog";
    let pieces = [(0, 9), (5, 12), (12, 20), (18, 30), (30, 35), (33, 43)];
    let mut order = [0, 1, 2, 3, 4, 5];
    let mut count = 0;
    permute(&mut order, 0, &mut |order| {
        let (mut b, now) = by_hand();
        for (done, &i) in order.iter().enumerate() {
            let (from, to) = pieces[i];
            assert!(!read_all(&mut b).1 || done == 6);
            b.arrived(now, &piece(from, &text[from..to], to == 43));
        }
        // What was read in between is gone, so only the end is compared here, and the rest below.
        assert_eq!(b.state(), CloseWait);
        let (mut b, now) = by_hand();
        order.iter().for_each(|&i| {
            b.arrived(now, &piece(pieces[i].0, &text[pieces[i].0..pieces[i].1], pieces[i].1 == 43))
        });
        assert_eq!(read_all(&mut b), (text.to_vec(), true));
        assert_eq!(b.next_segment(now).unwrap().ack, Some(Seq(1000 + 43 + 1)));
        count += 1;
    });
    assert_eq!(count, 720);
}

fn permute(order: &mut [usize; 6], at: usize, f: &mut impl FnMut(&[usize; 6])) {
    if at == 6 {
        return f(order);
    }
    for i in at..6 {
        order.swap(at, i);
        permute(order, at + 1, f);
        order.swap(at, i);
    }
}

#[test]
fn the_end_in_every_way() {
    // With data, before missing data, and twice. The program sees every byte first, and then the end, once.
    let (mut b, now) = by_hand();
    b.arrived(now, &piece(5, b" world", true));
    assert_eq!((read_all(&mut b), b.state()), ((vec![], false), Established));
    b.arrived(now, &piece(5, b" world", true));
    b.arrived(now, &piece(0, b"hello", false));
    assert_eq!((read_all(&mut b), b.state()), ((b"hello world".to_vec(), true), CloseWait));
    let ack = |b: &mut Connection| b.next_segment(now).map(|s| s.ack.unwrap());
    assert_eq!(ack(&mut b), Some(Seq(1012)));
    b.arrived(now, &piece(5, b" world", true)); // our confirmation got lost
    assert_eq!(ack(&mut b), Some(Seq(1012)));
    assert_eq!((read_all(&mut b), b.state()), ((vec![], true), CloseWait));
    b.arrived(now, &piece(12, b"after the end", false));
    assert_eq!(read_all(&mut b), (vec![], true));
}

#[test]
fn too_many_gaps() {
    let (mut b, now) = by_hand();
    for i in 0..5000 {
        b.arrived(now, &piece(2 * i + 1, b"x", false)); // every second byte
    }
    b.arrived(now, &piece(0, b"y", false));
    let kept = read_all(&mut b).0;
    assert!((2..=66).contains(&kept.len()), "{}", kept.len());
    // And what was dropped may come again.
    let rest = vec![b'z'; 9999 - kept.len()];
    b.arrived(now, &piece(kept.len(), &rest, false));
    assert_eq!(read_all(&mut b).0.len(), 9999 - kept.len());
}

#[test]
fn more_than_we_announced() {
    let (mut b, now) = by_hand();
    let window = 65535; // from the hello, where it can't be scaled
    let mut at = 0;
    while at < 400_000 {
        b.arrived(now, &piece(at, &[1; 1460], false));
        at += 1460;
    }
    let kept = read_all(&mut b).0.len();
    assert_eq!(kept, window, "not one byte more than we've promised");
}

#[test]
fn no_space_and_a_lost_answer() {
    // Nobody reads. Then somebody does, but the message "I have space again" gets lost.
    let mut world = connected([1, 2]);
    let data = Dice::new(3).bytes(600_000);
    let mut sent = 0;
    world.run(600 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        w.time() > 300 * S
    });
    let asked = world.sent.iter().filter(|(time, from, _)| *from == 0 && *time > 100 * S).count();
    assert!((3..10).contains(&asked), "it must go on asking, but seldom: {asked} times in 200 seconds");
    world.cut = true;
    let (mut got, mut space) = (Vec::<u8>::new(), vec![0; 400_000]);
    got.extend(&space[..0]);
    let n = world.sides[1].read(&mut space).unwrap().unwrap();
    got.extend(&space[..n]);
    world.wait(Duration::from_millis(1)); // the message is sent, and lost
    world.cut = false;
    world.run(200 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        while let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got.extend(&space[..n]);
        }
        got.len() == data.len()
    });
    assert!(got == data);
}

#[test]
fn reads_again_after_a_minute() {
    let mut world = connected([1, 2]);
    let data = Dice::new(3).bytes(600_000);
    let (mut sent, mut got, mut space) = (0, Vec::<u8>::new(), vec![0; 5000]);
    world.run(600 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        w.time() > 60 * S
    });
    let before = world.time();
    world.run(600 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        while let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got.extend(&space[..n]);
        }
        got.len() == data.len()
    });
    assert!(got == data);
    assert!(world.time() - before < S, "it must tell the other side at once: {:?}", world.time() - before);
}

#[test]
fn one_byte_at_a_time() {
    // A slow reader must not make the other side send tiny segments.
    let mut world = connected([1, 2]);
    let data = Dice::new(3).bytes(400_000);
    let (mut sent, mut got, mut space) = (0, Vec::<u8>::new(), [0; 100]);
    world.every = Some(Duration::from_millis(1));
    world.run(6000 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        if let Some(n) = w.sides[1].read(&mut space).unwrap() {
            got.extend(&space[..n]);
        }
        got.len() == data.len()
    });
    assert!(got == data);
    let segments = world.sent.iter().filter(|(_, from, _)| *from == 0).count();
    assert!(segments < 600, "{segments} segments for 400,000 bytes");
    let answers = world.sent.len() - segments;
    assert!(answers < 600, "{answers} times it has said how much space there is");
}

#[test]
fn the_window_never_shrinks() {
    let mut world = connected([1, 2]);
    let data = Dice::new(3).bytes(1_000_000);
    let (mut sent, mut got, mut space) = (0, 0, vec![0; 9000]);
    world.every = Some(Duration::from_micros(300));
    world.run(600 * S, |w| {
        sent += w.sides[0].write(&data[sent..]).unwrap();
        let some = w.dice.below(space.len());
        got += w.sides[1].read(&mut space[..some.max(1)]).unwrap().unwrap_or(0);
        got == data.len()
    });
    let mut edge = None::<Seq>;
    for (_, from, bytes) in world.sent.iter().filter(|s| s.1 == 1) {
        let s = look(*from, bytes);
        let scale = if s.syn { 0 } else { 3 };
        let new = s.ack.unwrap() + ((s.window as usize) << scale);
        // The window is announced in steps of 8 bytes, so it may look up to 7 smaller.
        assert!(edge.is_none_or(|e| new.since(e) > -8), "from {edge:?} to {new:?}");
        edge = Some(edge.map_or(new, |e| e.later(new)));
    }
}

#[test]
fn both_are_full() {
    // Both write, and nobody reads for a while. Then one side does. It must get everything at once, although the other one
    // still has no space: what it says about the bytes that have arrived still counts.
    let mut world = connected([1, 2]);
    let data = Dice::new(3).bytes(2_000_000);
    let (mut sent, mut got, mut space) = (0, Vec::<u8>::new(), vec![0; 50_000]);
    let mut write = move |w: &mut World<Connection>, data: &[u8]| {
        w.sides[0].write(data).unwrap();
        sent += w.sides[1].write(&data[sent..]).unwrap();
    };
    world.run(100 * S, |w| {
        write(w, &data);
        w.time() > 30 * S
    });
    let before = world.time();
    world.run(2000 * S, |w| {
        write(w, &data);
        while let Some(n) = w.sides[0].read(&mut space).unwrap() {
            got.extend(&space[..n]);
        }
        got.len() == data.len()
    });
    assert!(got == data);
    assert!(world.time() - before < S, "{:?}", world.time() - before);
}

#[test]
fn confirms_at_the_edge() {
    // They've used all the space that we gave them, and their first segment got lost. So their next number is the first one
    // that we don't allow. What they say about our bytes still counts.
    let (mut b, now) = by_hand();
    b.write(b"hello").unwrap();
    assert_eq!(b.next_segment(now).unwrap().data, b"hello");
    b.arrived(now, &Segment { ack: Some(Seq(6)), ..piece(256 * 1024, b"", false) });
    assert_eq!(b.unconfirmed(), 0);
}

#[test]
fn a_gap_is_filled_and_space_runs_out() {
    // The segment that fills the gap has a lower number than one that came before. But its confirmation is new, so what it
    // says about space is, too. Otherwise, we'd add the old window to the new place, and send more than they allow.
    let (mut b, now) = by_hand();
    b.write(&[7; 50_000]).unwrap();
    let mut sent = 0;
    while let Some(s) = b.next_segment(now) {
        sent += s.data.len();
    }
    b.arrived(now, &piece(10, b"later", false));
    b.arrived(now, &Segment { ack: Some(Seq(1) + sent), window: 0, ..piece(0, b"0123456789", false) });
    assert_eq!((b.unconfirmed(), read_all(&mut b).0.len()), (0, 15));
    while let Some(s) = b.next_segment(now) {
        assert_eq!(s.data.len(), 0, "they have no space");
    }
}

#[test]
fn sends_again_only_what_was_sent() {
    // 200 bytes are allowed, and sent. Three equal confirmations: it goes out again, but without any byte more.
    let (mut b, now) = by_hand();
    let little = Segment { window: 200, ..piece(0, b"", false) };
    b.arrived(now, &little);
    b.write(&[7; 5000]).unwrap();
    b.close();
    let sizes = |b: &mut Connection| {
        std::iter::from_fn(|| b.next_segment(now).map(|s| (s.seq, s.data.len(), s.fin))).collect::<Vec<_>>()
    };
    assert_eq!(sizes(&mut b), [(Seq(1), 200, false)]);
    (0..3).for_each(|_| b.arrived(now, &little));
    assert_eq!(sizes(&mut b), [(Seq(1), 200, false)]);
}

#[test]
fn goes_on_after_a_loss() {
    // One confirmation says that there's another gap, and the next one, right behind it, that there's none any more. Then
    // there's nothing to send again, but still something new.
    let (mut b, now) = by_hand();
    b.write(&[7; 20_000]).unwrap();
    let mut sent = 0;
    while let Some(s) = b.next_segment(now) {
        sent += s.data.len();
    }
    let confirm = |bytes| Segment { ack: Some(Seq(1) + bytes), ..piece(0, b"", false) };
    (0..3).for_each(|_| b.arrived(now, &confirm(0)));
    assert_eq!(b.next_segment(now).unwrap().seq, Seq(1));
    while b.next_segment(now).is_some_and(|s| !s.data.is_empty()) {
        sent += 536;
    }
    b.arrived(now, &confirm(536));
    b.arrived(now, &confirm(sent));
    assert_eq!(b.next_segment(now).map(|s| s.seq), Some(Seq(1) + sent));
}
