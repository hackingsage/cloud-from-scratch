//! `sleep` and `timeout`.

use crate::scheduler::{Shared, current};
use crate::turns::poll_budget;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

/// Done as soon as its time has come. Dropping it is fine at any moment.
pub struct Sleep {
    /// `None`: so far away that it never comes.
    at: Option<Instant>,
    waiting: Option<Waiting>,
}

/// An entry among the reactor's timers. It goes away together with this.
struct Waiting {
    shared: Arc<Shared>,
    key: (Instant, u64),
}

impl Drop for Waiting {
    fn drop(&mut self) {
        self.shared.reactor.remove_timer(self.key);
    }
}

pub fn sleep(time: Duration) -> Sleep {
    Sleep { at: Instant::now().checked_add(time), waiting: None }
}

pub fn sleep_until(at: Instant) -> Sleep {
    Sleep { at: Some(at), waiting: None }
}

impl Sleep {
    /// From now on it waits for another moment, even if it was done already.
    pub fn reset(&mut self, at: Instant) {
        self.at = Some(at);
        self.waiting = None;
    }
}

impl Future for Sleep {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<()> {
        ready!(self.poll_time(cx));
        poll_budget(cx) // a loop that sleeps for no time at all must let others run, too
    }
}

impl Sleep {
    // ANCHOR: poll
    fn poll_time(&mut self, cx: &mut Context) -> Poll<()> {
        let Some(at) = self.at else { return Poll::Pending };
        if at <= Instant::now() {
            self.waiting = None;
            return Poll::Ready(());
        }
        let shared = current();
        match &self.waiting {
            // Another task may ask than the last time. The last one who asks is woken.
            Some(w) if Arc::ptr_eq(&w.shared, &shared) => shared.reactor.set_timer(w.key, cx.waker()),
            _ => {
                let key = shared.reactor.new_timer(at);
                shared.reactor.set_timer(key, cx.waker());
                self.waiting = Some(Waiting { shared, key }); // drops one that belonged to another runtime
            }
        }
        Poll::Pending
    }
    // ANCHOR_END: poll
}

/// The time was over before the future was done. The future is gone.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub struct Elapsed;

impl std::fmt::Display for Elapsed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("it took too long")
    }
}

impl std::error::Error for Elapsed {}

// ANCHOR: timeout
/// Gives the future only this long. If both are ready, the future wins, unless this task has used up its turn: then the
/// future says "not yet" although it's ready. Otherwise, one that never waits could switch off its own timeout.
pub async fn timeout<F: Future>(time: Duration, future: F) -> Result<F::Output, Elapsed> {
    let mut future = pin!(future);
    let mut sleep = sleep(time);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(result) = future.as_mut().poll(cx) {
            return Poll::Ready(Ok(result));
        }
        sleep.poll_time(cx).map(|()| Err(Elapsed)) // without a budget, for the same reason
    })
    .await
}
// ANCHOR_END: timeout
