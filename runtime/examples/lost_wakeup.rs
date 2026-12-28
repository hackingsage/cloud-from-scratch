//! Hangs, sooner or later:  cargo run --release --example lost_wakeup          ... -- right        doesn't
use runtime::simple::block_on;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

#[derive(Default)]
struct Letterbox {
    full: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Letterbox {
    /// Another thread brings a letter, and rings.
    fn deliver(&self) {
        self.full.store(true, SeqCst);
        if let Some(waker) = self.waker.lock().unwrap().take() {
            waker.wake();
        }
    }

    // ANCHOR: wrong
    async fn wrong(&self) {
        std::future::poll_fn(|cx| {
            if self.full.load(SeqCst) {
                return Poll::Ready(());
            }
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            Poll::Pending
        })
        .await
    }
    // ANCHOR_END: wrong

    // ANCHOR: right
    async fn right(&self) {
        std::future::poll_fn(|cx| {
            *self.waker.lock().unwrap() = Some(cx.waker().clone());
            if self.full.load(SeqCst) { Poll::Ready(()) } else { Poll::Pending }
        })
        .await
    }
    // ANCHOR_END: right
}

fn main() {
    let right = std::env::args().nth(1).is_some_and(|a| a == "right");
    for round in 1..=200_000 {
        if round % 20_000 == 0 {
            println!("{round} letters");
        }
        block_on(async {
            let letterbox = Arc::new(Letterbox::default());
            let other = letterbox.clone();
            let postman = std::thread::spawn(move || other.deliver());
            if right {
                letterbox.right().await
            } else {
                letterbox.wrong().await
            }
            postman.join().unwrap();
        });
    }
    println!("all have arrived");
}
