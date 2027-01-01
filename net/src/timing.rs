//! How long to wait for a confirmation before we send again (RFC 6298).

use std::time::Duration;

const FIRST: Duration = Duration::from_secs(1);
/// Longer than any confirmation waits for company, or that would look like a loss. Linux has the same.
const SHORTEST: Duration = Duration::from_millis(200);
const LONGEST: Duration = Duration::from_secs(60);

pub struct Timing {
    /// The average time there and back, and how much it varies
    average: Option<(Duration, Duration)>,
    /// How often the time was over since the last good news
    expired: u32,
}

impl Default for Timing {
    fn default() -> Timing {
        Timing::new()
    }
}

impl Timing {
    pub fn new() -> Timing {
        Timing { average: None, expired: 0 }
    }

    // ANCHOR: measured
    /// A segment and its confirmation took this long. Only for segments that were sent once: otherwise nobody knows which
    /// of the two was confirmed.
    pub fn measured(&mut self, time: Duration) {
        self.average = Some(match self.average {
            None => (time, time / 2),
            // New values count for a quarter and an eighth. So a single strange one doesn't change much.
            Some((average, spread)) => {
                (average * 7 / 8 + time / 8, spread * 3 / 4 + average.abs_diff(time) / 4)
            }
        });
        self.expired = 0;
    }

    pub fn wait(&self) -> Duration {
        let once = self.average.map_or(FIRST, |(average, spread)| average + spread * 4).max(SHORTEST);
        once.saturating_mul(1 << self.expired.min(16)).min(LONGEST)
    }
    // ANCHOR_END: measured

    /// Nothing came in time. Next time we wait twice as long: perhaps there are just too many packets on the way.
    pub fn expired(&mut self) {
        self.expired = self.expired.saturating_add(1);
    }

    /// It wasn't the network: they only had no space. Nothing else ends the doubling but a new measurement. A confirmation
    /// isn't enough: if the way has become longer, we'd send too soon again, forever.
    pub fn good_news(&mut self) {
        self.expired = 0;
    }
}
