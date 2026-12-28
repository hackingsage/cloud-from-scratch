//! Futures that share: `race`, `yield_now`, and how much a task may do before it's somebody else's turn.

use std::cell::Cell;
use std::pin::pin;
use std::task::{Context, Poll};

const BUDGET: u32 = 128;
/// Outside of a turn, there's nobody else to let run: on a thread that isn't ours, or in `simple::block_on`.
const NO_LIMIT: u32 = u32::MAX;

thread_local! {
    static LEFT: Cell<u32> = const { Cell::new(NO_LIMIT) };
}

/// A task's turn begins.
pub(crate) fn begin() {
    LEFT.set(BUDGET);
}

/// The turn is over. Has the task done everything that it may do in one?
pub(crate) fn end() -> bool {
    LEFT.replace(NO_LIMIT) == 0
}

// ANCHOR: budget
/// Every operation that could go on forever asks here first. A socket that always has data would otherwise never let go
/// of its thread, because it never has to wait.
///
/// Whoever then has to wait after all calls `give_back`. Waiting isn't doing: a task may wait for a thousand things.
pub(crate) fn poll_budget(cx: &mut Context) -> Poll<()> {
    if cfg!(every_order) {
        return Poll::Ready(()); // in a model, all threads are really one, and would share it
    }
    match LEFT.get() {
        0 => {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
        NO_LIMIT => Poll::Ready(()),
        left => {
            LEFT.set(left - 1);
            Poll::Ready(())
        }
    }
}
// ANCHOR_END: budget

// ANCHOR: give_back
pub(crate) fn give_back() {
    let left = LEFT.get();
    if left != NO_LIMIT {
        LEFT.set(left + 1);
    }
}
// ANCHOR_END: give_back

/// Lets others run first. Good for long calculations.
pub async fn yield_now() {
    let mut first = true;
    std::future::poll_fn(|cx| {
        if !std::mem::replace(&mut first, false) {
            return Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    })
    .await
}

/// Which of two was done first.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Either<A, B> {
    First(A),
    Second(B),
}

/// Runs both until one is done, and drops the other one. If both are ready, the first one wins.
///
/// So the loser stops wherever it's waiting. Each function that may lose something that way says so.
///
/// A task that has done a lot in its turn has to let others run, and then even something that's ready says "not yet". So
/// now and then, the second one wins although the first one could have.
pub async fn race<A: Future, B: Future>(a: A, b: B) -> Either<A::Output, B::Output> {
    let (mut a, mut b) = (pin!(a), pin!(b));
    std::future::poll_fn(|cx| {
        if let Poll::Ready(result) = a.as_mut().poll(cx) {
            return Poll::Ready(Either::First(result));
        }
        b.as_mut().poll(cx).map(Either::Second)
    })
    .await
}
