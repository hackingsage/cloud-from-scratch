//! How much may be under way at once, so that the network isn't flooded: NewReno (RFC 5681 and 6582).

use crate::buffers::SPACE;

pub(crate) struct Congestion {
    mss: usize,
    window: usize,
    /// Below, the window doubles in each round trip. Above, it grows by one segment.
    slow_until: usize,
    /// Confirmed since it has grown for the last time
    collected: usize,
}

impl Congestion {
    pub fn new(mss: usize) -> Congestion {
        Congestion { mss, window: 10 * mss, slow_until: usize::MAX, collected: 0 }
    }

    pub fn window(&self) -> usize {
        self.window
    }

    // ANCHOR: confirmed
    /// So many new bytes have arrived over there. The network can take that, and perhaps more.
    pub fn confirmed(&mut self, bytes: usize) {
        if self.window < self.slow_until {
            self.window += bytes;
        } else {
            self.collected += bytes;
            if self.collected >= self.window {
                self.collected -= self.window;
                self.window += self.mss;
            }
        }
        self.window = self.window.min(2 * SPACE); // more is never under way
    }

    /// One segment is missing, but others have arrived. So the network still works, but it's full.
    pub fn lost_one(&mut self, under_way: usize) {
        self.slow_until = (under_way / 2).max(2 * self.mss);
        self.collected = 0;
        // Three have left the network: they've caused the three equal confirmations.
        self.window = self.slow_until + 3 * self.mss;
    }

    /// Nothing comes back at all. Begin again, carefully.
    pub fn expired(&mut self, under_way: usize) {
        self.slow_until = (under_way / 2).max(2 * self.mss);
        self.collected = 0;
        self.window = self.mss;
    }
    // ANCHOR_END: confirmed

    /// While we wait for the missing one: another segment has left the network.
    pub fn another_arrived(&mut self) {
        self.window = (self.window + self.mss).min(2 * SPACE);
    }

    /// The missing one has arrived, but there's another gap behind it.
    pub fn partly_recovered(&mut self, bytes: usize) {
        self.window = self.window.saturating_sub(bytes).max(self.mss);
        if bytes >= self.mss {
            self.window += self.mss;
        }
    }

    pub fn recovered(&mut self) {
        self.window = self.slow_until;
    }

    /// Nothing was sent for a while. What we knew about the network is old.
    pub fn rested(&mut self) {
        self.window = self.window.min(10 * self.mss);
    }
}
