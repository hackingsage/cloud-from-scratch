//! What the compiler makes of an `async fn`:  cargo run --example by_hand
use runtime::{Sleep, block_on, sleep};
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

const SHORT: Duration = Duration::from_millis(100);

// ANCHOR: async
async fn twice(name: &str) -> usize {
    println!("{name}: begins");
    sleep(SHORT).await;
    println!("{name}: in the middle");
    sleep(SHORT).await;
    name.len()
}
// ANCHOR_END: async

// ANCHOR: by_hand
/// The same function. Each `.await` is a place where it can stop, so each needs a state.
enum Twice<'a> {
    Start { name: &'a str },
    First { name: &'a str, sleep: Sleep },
    Second { name: &'a str, sleep: Sleep },
    Done,
}

impl Future for Twice<'_> {
    type Output = usize;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context) -> Poll<usize> {
        loop {
            match &mut *self {
                Twice::Start { name } => {
                    println!("{name}: begins");
                    *self = Twice::First { name, sleep: sleep(SHORT) };
                }
                Twice::First { name, sleep: first } => {
                    if Pin::new(first).poll(cx).is_pending() {
                        return Poll::Pending; // the next call comes back to exactly this place
                    }
                    println!("{name}: in the middle");
                    *self = Twice::Second { name, sleep: sleep(SHORT) };
                }
                Twice::Second { name, sleep: second } => {
                    if Pin::new(second).poll(cx).is_pending() {
                        return Poll::Pending;
                    }
                    let result = name.len();
                    *self = Twice::Done;
                    return Poll::Ready(result);
                }
                Twice::Done => panic!("polled after it was done"),
            }
        }
    }
}
// ANCHOR_END: by_hand

fn main() {
    let future = twice("nobody");
    println!("we have a future of {} bytes, and nothing has happened", size_of_val(&future));
    drop(future);
    println!("{}", block_on(twice("async")));
    println!("{}", block_on(Twice::Start { name: "by hand" }));
    println!("by hand: {} bytes", size_of::<Twice>());
}
