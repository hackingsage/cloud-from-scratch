//! Does anything stay in the reactor that nobody waits for any more?

use crate::net::{TcpListener, TcpStream};
use crate::scheduler::current;
use crate::{sleep, spawn, timeout};
use std::time::Duration;

const LONG: Duration = Duration::from_secs(1000);

#[path = "../../tests/common/mod.rs"]
mod common;

fn run(future: impl Future) {
    common::within(20, || crate::block_on(future));
}

#[test]
fn dropped_timers_are_gone() {
    run(async {
        for i in 0..100_000 {
            let mut first = true;
            let twice = std::future::poll_fn(|cx| {
                if !std::mem::replace(&mut first, false) {
                    return std::task::Poll::Ready(i);
                }
                cx.waker().wake_by_ref();
                std::task::Poll::Pending
            });
            assert_eq!(timeout(LONG, twice).await, Ok(i));
        }
        assert_eq!(current().reactor.left(), (0, 0));
        let task = spawn(sleep(LONG));
        while current().reactor.left().1 == 0 {
            std::thread::yield_now();
        }
        task.abort();
        assert!(task.await.is_err());
        assert_eq!(current().reactor.left(), (0, 0));
    });
}

#[test]
fn closed_files_are_gone() {
    run(async {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        for _ in 0..100 {
            let client = TcpStream::connect(address).await.unwrap();
            let (server, _) = listener.accept().await.unwrap();
            let short = Duration::from_millis(1);
            assert!(timeout(short, server.read(&mut [0; 10])).await.is_err());
            drop((client, server));
        }
        assert_eq!(current().reactor.left(), (1, 0));
        drop(listener);
        assert_eq!(current().reactor.left(), (0, 0));
    });
}

#[test]
fn loser_leaves_nothing() {
    run(async {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (_server, _) = listener.accept().await.unwrap();
        for _ in 0..1000 {
            let mut buffer = [0; 10];
            crate::race(client.read(&mut buffer), crate::yield_now()).await;
        }
        assert_eq!(current().reactor.waiting(), 0);
        crate::race(sleep(LONG), crate::yield_now()).await;
        assert_eq!(current().reactor.left(), (3, 0));
    });
}

#[test]
fn a_short_read_that_says_nothing() {
    use crate::net::was_all;
    assert!(was_all(64, 4096));
    assert!(!was_all(4096, 4096));
    assert!(!was_all(0, 4096), "the end");
    let most = 0x7fff_f000; // MAX_RW_COUNT in Linux
    assert!(!was_all(most, 1 << 32), "it was Linux that stopped there, and not the other side");
}
