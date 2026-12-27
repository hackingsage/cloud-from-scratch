mod common;

use common::{alone, processor_time, took, within};
use runtime::simple::{Listener, block_on, sleep, spawn};
use std::cell::Cell;
use std::io::{Read, Write};
use std::rc::Rc;
use std::time::Duration;

#[test]
fn returns_a_value() {
    assert_eq!(within(5, || block_on(async { 6 * 7 })), 42);
}

#[test]
fn spawned_tasks_run() {
    let count = Rc::new(Cell::new(0));
    within(5, || {
        block_on(async {
            for _ in 0..1000 {
                let count = count.clone();
                spawn(async move { count.set(count.get() + 1) });
            }
            while count.get() < 1000 {
                sleep(Duration::from_millis(1)).await;
            }
        })
    });
}

#[test]
fn sleeps_together() {
    let (time, count) = took(|| {
        within(20, || {
            block_on(async {
                let count = Rc::new(Cell::new(0));
                for _ in 0..100 {
                    let count = count.clone();
                    spawn(async move {
                        sleep(Duration::from_millis(100)).await;
                        count.set(count.get() + 1);
                    });
                }
                while count.get() < 100 {
                    sleep(Duration::from_millis(5)).await;
                }
                count.get()
            })
        })
    });
    assert_eq!(count, 100);
    assert!((100..300).contains(&time.as_millis()), "{time:?}");
}

#[test]
fn echoes() {
    within(60, || {
        block_on(async {
            let listener = Listener::bind("127.0.0.1:0").unwrap();
            let address = listener.address().unwrap();
            let clients: Vec<_> = (0..50u8).map(|n| std::thread::spawn(move || client(address, n))).collect();
            let open = Rc::new(Cell::new(0));
            for _ in 0..50 {
                let stream = listener.accept().await.unwrap();
                let open = open.clone();
                open.set(open.get() + 1);
                spawn(async move {
                    let mut buffer = [0; 8192];
                    loop {
                        let n = stream.read(&mut buffer).await.unwrap();
                        if n == 0 {
                            break;
                        }
                        stream.write_all(&buffer[..n]).await.unwrap();
                    }
                    open.set(open.get() - 1);
                });
            }
            while open.get() > 0 {
                sleep(Duration::from_millis(5)).await;
            }
            clients.into_iter().for_each(|c| c.join().unwrap());
        })
    });
}

fn client(address: std::net::SocketAddr, n: u8) {
    let data: Vec<u8> = (0..1 << 20).map(|i: usize| (i / 7) as u8 ^ n).collect();
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    let mut writer = stream.try_clone().unwrap();
    let sent = data.clone();
    let writing = std::thread::spawn(move || {
        writer.write_all(&sent).unwrap();
        writer.shutdown(std::net::Shutdown::Write).unwrap();
    });
    let mut back = Vec::new();
    stream.read_to_end(&mut back).unwrap();
    writing.join().unwrap();
    assert!(back == data, "client {n} got something else back");
}

#[test]
fn idle_is_quiet() {
    alone("idle_is_quiet", || {
        let before = processor_time();
        block_on(async {
            let listener = Listener::bind("127.0.0.1:0").unwrap();
            spawn(async move { drop(listener.accept().await) });
            sleep(Duration::from_secs(1)).await;
        });
        let used = processor_time() - before;
        assert!(used < Duration::from_millis(10), "{used:?}");
    });
}

#[test]
fn woken_by_a_thread() {
    // The runtime sleeps in epoll_wait, and the waker is called from outside.
    let (time, _) = took(|| {
        within(5, || {
            block_on(async {
                let mut started = false;
                std::future::poll_fn(|cx| {
                    if started {
                        return std::task::Poll::Ready(());
                    }
                    started = true;
                    let waker = cx.waker().clone();
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(50));
                        waker.wake();
                    });
                    std::task::Poll::Pending
                })
                .await
            })
        })
    });
    assert!(time >= Duration::from_millis(50), "{time:?}");
}
