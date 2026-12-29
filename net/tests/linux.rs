//! Linux on the other side. Each test has a private network of its own.

mod common;

use common::{in_network, ok};
use net::card::Card;
use net::host::{Config, Host};
use net::wire::Mac;
use std::net::Ipv4Addr;
use std::os::fd::{AsFd, AsRawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::Instant;

/// Runs our side next to `f`, on a thread of its own and without the runtime.
fn with_host(f: impl FnOnce()) {
    let card = Card::open("cloud0").unwrap();
    let over = Arc::new(AtomicBool::new(false));
    let stop = over.clone();
    let ours = std::thread::spawn(move || {
        let address = Ipv4Addr::new(10, 7, 0, 2);
        let mut host = Host::new(Config { mac: Mac::OURS, address, prefix: 24, key: [3, 4] });
        let mut space = [0; 2000];
        while !stop.load(SeqCst) {
            let mut wait = libc::pollfd { fd: card.as_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut wait, 1, 10) };
            while let Ok(n) = card.receive(&mut space) {
                host.frame_in(Instant::now(), &space[..n]);
            }
            while let Some(frame) = host.frame_out(Instant::now()) {
                card.send(&frame).unwrap();
            }
        }
    });
    f();
    over.store(true, SeqCst);
    ours.join().unwrap();
}

#[test]
fn linux_asks_who_we_are() {
    in_network("linux_asks_who_we_are", 20, || {
        with_host(|| {
            ok("ping -c 1 -W 5 10.7.0.2");
            let known = ok("ip neigh show 10.7.0.2");
            assert!(known.contains("02:00:00:00:00:02"), "{known}");
        })
    });
}

#[test]
fn ping_from_linux() {
    in_network("ping_from_linux", 30, || {
        with_host(|| {
            for options in ["-c 3 -i 0.2", "-c 2 -i 0.2 -s 1400", "-c 2 -i 0.2 -s 0"] {
                let out = ok(&format!("ping -W 5 {options} 10.7.0.2"));
                assert!(out.contains(" 0% packet loss"), "{out}");
            }
        })
    });
}
