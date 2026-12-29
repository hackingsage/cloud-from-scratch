//! Sequence numbers: each byte of a connection has one. They begin anywhere, and after 4,294,967,295 comes 0.

// ANCHOR: seq
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub struct Seq(pub u32);

impl Seq {
    /// How far we are behind `earlier`. Negative if we're before it. Right as long as they're less than 2 GiB apart.
    pub fn since(self, earlier: Seq) -> i32 {
        self.0.wrapping_sub(earlier.0) as i32
    }

    /// There's no `<` on purpose: it would be wrong once in 4 GiB.
    pub fn before(self, other: Seq) -> bool {
        self.since(other) < 0
    }

    pub fn in_window(self, start: Seq, length: u32) -> bool {
        self.0.wrapping_sub(start.0) < length
    }

    pub fn later(self, other: Seq) -> Seq {
        if self.before(other) { other } else { self }
    }
}
// ANCHOR_END: seq

impl std::ops::Add<usize> for Seq {
    type Output = Seq;
    fn add(self, count: usize) -> Seq {
        Seq(self.0.wrapping_add(count as u32))
    }
}
