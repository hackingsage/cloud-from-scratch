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

// ---- The simple TCP ----

/// Answers each HTTP question with this content, one segment at a time.
fn with_simple_server(content: Vec<u8>, f: impl FnOnce()) {
    std::thread::spawn(move || {
        let card = Card::open("cloud0").unwrap();
        net::simple::serve(&card, Ipv4Addr::new(10, 7, 0, 2), 80, |question| {
            question.ends_with(b"\r\n\r\n").then(|| {
                let head = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    content.len()
                );
                [head.as_bytes(), &content].concat()
            })
        })
        .unwrap();
    });
    f();
}

/// Loses, delays or reorders in both directions, with the words of `tc netem`.
fn bad_network(how: &str) {
    ok(&format!(
        "tc qdisc add dev cloud0 root netem {how} &&
         ip link add ifb0 type ifb && ip link set ifb0 up && tc qdisc add dev cloud0 handle ffff: ingress &&
         tc filter add dev cloud0 parent ffff: protocol all u32 match u32 0 0 action mirred egress redirect dev ifb0 &&
         tc qdisc add dev ifb0 root netem {how}"
    ));
}

fn curl_gets(url: &str, expected: &[u8]) {
    let out = common::sh(&format!("curl -sS --max-time 60 {url}"));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout == expected, "{} bytes instead of {}", out.stdout.len(), expected.len());
}

#[test]
fn curl_from_the_simple_one() {
    in_network("curl_from_the_simple_one", 60, || {
        let content = common::Dice::new(5).bytes(1 << 20);
        with_simple_server(content.clone(), || {
            curl_gets("http://10.7.0.2/", &content);
            curl_gets("http://10.7.0.2/", &content);
            ok("ping -c 1 -W 5 10.7.0.2");
        })
    });
}

#[test]
fn curl_from_the_simple_one_badly() {
    in_network("curl_from_the_simple_one_badly", 120, || {
        let content = common::Dice::new(5).bytes(200_000);
        with_simple_server(content.clone(), || {
            bad_network("loss 5% delay 2ms");
            curl_gets("http://10.7.0.2/", &content);
        })
    });
}
