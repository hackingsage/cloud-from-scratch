//! What waits to be sent or confirmed, and what has arrived, with gaps.

use crate::seq::Seq;
use std::collections::VecDeque;

/// For each connection and direction.
pub(crate) const SPACE: usize = 256 * 1024;
/// Pieces behind a gap. Each costs memory of its own, so nobody may send us thousands of tiny ones.
const MOST_PIECES: usize = 32;

/// Everything that the program has written and the other side hasn't confirmed.
pub(crate) struct Outbox {
    /// The number of the first byte
    start: Seq,
    bytes: VecDeque<u8>,
}

impl Outbox {
    pub fn new(start: Seq) -> Outbox {
        Outbox { start, bytes: VecDeque::new() }
    }

    pub fn end(&self) -> Seq {
        self.start + self.bytes.len()
    }

    /// Takes as much as there's space for.
    pub fn push(&mut self, data: &[u8]) -> usize {
        let count = data.len().min(SPACE - self.bytes.len());
        self.bytes.extend(&data[..count]);
        count
    }

    pub fn has_space(&self) -> bool {
        self.bytes.len() < SPACE
    }

    /// Copies up to `count` bytes, beginning with this number.
    pub fn copy(&self, from: Seq, count: usize, out: &mut Vec<u8>) {
        out.clear();
        let skip = from.since(self.start).max(0) as usize;
        let (a, b) = self.bytes.as_slices();
        let first = a.get(skip..).unwrap_or(&[]);
        out.extend(&first[..count.min(first.len())]);
        let second = b.get(skip.saturating_sub(a.len())..).unwrap_or(&[]);
        out.extend(&second[..(count - out.len()).min(second.len())]);
    }

    /// The other side has everything before this number.
    pub fn confirmed(&mut self, until: Seq) {
        let count = (until.since(self.start).max(0) as usize).min(self.bytes.len());
        self.bytes.drain(..count);
        self.start = self.start + count;
    }

    pub fn clear(&mut self) {
        self.bytes = VecDeque::new();
    }
}

/// What has arrived.
#[derive(Default)]
pub(crate) struct Inbox {
    /// In order, for the program
    ready: VecDeque<u8>,
    /// Behind a gap: how far from the next byte that's missing. In order, and they never touch each other.
    pieces: Vec<(usize, Vec<u8>)>,
}

impl Inbox {
    pub fn space(&self) -> usize {
        SPACE.saturating_sub(self.ready.len())
    }

    pub fn is_empty(&self) -> bool {
        self.ready.is_empty()
    }

    pub fn has_gaps(&self) -> bool {
        !self.pieces.is_empty()
    }

    // ANCHOR: arrived
    /// This has arrived, so many bytes behind the next one that's missing. Says how many can be read in addition now.
    pub fn arrived(&mut self, offset: usize, data: &[u8]) -> usize {
        if offset == 0 && self.pieces.is_empty() {
            self.ready.extend(data); // nearly always
            return data.len();
        }
        self.keep(offset, data);
        let Some((0, _)) = self.pieces.first() else { return 0 };
        let (_, first) = self.pieces.remove(0);
        self.ready.extend(&first);
        self.pieces.iter_mut().for_each(|(at, _)| *at -= first.len());
        first.len()
    }
    // ANCHOR_END: arrived

    // ANCHOR: keep
    /// Puts it between the other pieces. What's there already stays: the same number always means the same byte.
    fn keep(&mut self, mut start: usize, mut data: &[u8]) {
        // The first piece that isn't completely in front of it
        let i = self.pieces.iter().take_while(|(at, bytes)| at + bytes.len() < start).count();
        while !data.is_empty() {
            let touches = self.pieces.get(i).is_some_and(|(at, _)| *at <= start);
            if !touches {
                if self.pieces.len() >= MOST_PIECES && start > 0 {
                    return; // it will be sent again. But never refuse what everything else is waiting for
                }
                self.pieces.insert(i, (start, Vec::new()));
            }
            let next = self.pieces.get(i + 1).map_or(usize::MAX, |(at, _)| *at);
            let (at, bytes) = &mut self.pieces[i];
            // First skip what this piece has already, and then fill it up to the next one.
            let known = (*at + bytes.len() - start).min(data.len());
            (start, data) = (start + known, &data[known..]);
            let count = data.len().min(next - start);
            bytes.extend(&data[..count]);
            (start, data) = (start + count, &data[count..]);
            if start == next {
                let (_, more) = self.pieces.remove(i + 1);
                self.pieces[i].1.extend(more);
            }
        }
    }
    // ANCHOR_END: keep

    pub fn read(&mut self, space: &mut [u8]) -> usize {
        let count = space.len().min(self.ready.len());
        for (to, from) in space.iter_mut().zip(self.ready.drain(..count)) {
            *to = from;
        }
        count
    }

    pub fn clear(&mut self) {
        *self = Inbox::default();
    }
}
