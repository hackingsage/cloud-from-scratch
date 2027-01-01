//! Linux on the other side. Each test has a private network of its own.

mod common;
#[path = "../examples/hyper_on_net/io.rs"]
mod io;
#[path = "../examples/hyper_on_net/server.rs"]
mod server;

use common::{in_network, ok};
use net::Stack;
use net::card::Card;
use net::host::{Config, Host};
use net::wire::Mac;
use runtime::{block_on, sleep, spawn, timeout, unblock};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::{AsFd, AsRawFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::time::{Duration, Instant};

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
    // Linux asks for an address only three times. If all three get lost, that's not TCP's fault.
    ok("ip neigh replace 10.7.0.2 lladdr 02:00:00:00:00:02 dev cloud0 nud permanent");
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

// ---- The real one, on the runtime ----

const LINUX: Ipv4Addr = Ipv4Addr::new(10, 7, 0, 1);
const S: Duration = Duration::from_secs(1);
const MS: Duration = Duration::from_millis(1);

fn stack() -> Stack {
    Stack::open("cloud0", "10.7.0.2/24").unwrap()
}

/// `hyper` on our side, and `f` on a normal thread next to it.
fn with_hyper(f: impl FnOnce() + Send + 'static) {
    block_on(async {
        let stack = stack();
        spawn(server::serve(stack.listen(80).unwrap()));
        done(unblock(f)).await;
    });
}

/// Panics if that has panicked.
async fn done<T>(work: runtime::JoinHandle<T>) -> T {
    match work.await {
        Ok(result) => result,
        Err(runtime::JoinError::Panicked(why)) => std::panic::resume_unwind(why),
        Err(e) => panic!("{e}"),
    }
}

fn expected(count: u64) -> Vec<u8> {
    (0..count).map(server::byte).collect()
}

#[test]
fn curl_downloads() {
    in_network("curl_downloads", 60, || {
        with_hyper(|| {
            curl_gets("http://10.7.0.2/", b"Hello from a TCP made by hand.\n");
            curl_gets("http://10.7.0.2/bytes/100000000", &expected(100_000_000));
            curl_gets(
                "http://10.7.0.2/bytes/1 http://10.7.0.2/bytes/1",
                &[expected(1), expected(1)].concat(),
            );
        })
    });
}

#[test]
fn we_download() {
    in_network("we_download", 60, || {
        block_on(async {
            let listener = TcpListener::bind((LINUX, 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let theirs = std::thread::spawn(move || {
                let (mut stream, from) = listener.accept().unwrap();
                assert_eq!(from.ip(), Ipv4Addr::new(10, 7, 0, 2));
                let mut question = [0; 100];
                let n = stream.read(&mut question).unwrap();
                assert_eq!(&question[..n], b"please");
                stream.write_all(&expected(50_000_000)).unwrap();
            });
            let stack = stack();
            let stream = stack.connect(SocketAddrV4::new(LINUX, port)).await.unwrap();
            stream.write_all(b"please").await.unwrap();
            let (mut all, mut space) = (Vec::<u8>::new(), vec![0; 100_000]);
            loop {
                match stream.read(&mut space).await.unwrap() {
                    0 => break,
                    n => all.extend(&space[..n]),
                }
            }
            assert!(all == expected(50_000_000), "{} bytes", all.len());
            theirs.join().unwrap();
            drop(stream);
            stack.finish(5 * S).await;
        })
    });
}

#[test]
fn hundred_curls() {
    in_network("hundred_curls", 60, || {
        with_hyper(|| {
            std::fs::write("/tmp/net-expected", expected(300_000)).unwrap();
            let sum = ok("sha256sum < /tmp/net-expected; rm /tmp/net-expected");
            let command = "curl -sS --max-time 30 http://10.7.0.2/bytes/300000 | sha256sum";
            let all = ok(&format!("seq 100 | xargs -P 100 -I{{}} sh -c '{command}'"));
            assert_eq!(all, sum.repeat(100));
        })
    });
}

#[test]
fn hangs_up_in_the_middle() {
    in_network("hangs_up_in_the_middle", 60, || {
        with_hyper(|| {
            for _ in 0..20 {
                ok("timeout -s KILL 0.05 curl -s http://10.7.0.2/bytes/10000000000 > /dev/null; true");
            }
            curl_gets("http://10.7.0.2/bytes/1000000", &expected(1_000_000));
        })
    });
}

#[test]
fn never_reads() {
    in_network("never_reads", 60, || {
        with_hyper(|| {
            let lazy: Vec<_> = (0..20)
                .map(|_| {
                    let mut stream = TcpStream::connect("10.7.0.2:80").unwrap();
                    stream.write_all(b"GET /bytes/1000000000 HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                    stream
                })
                .collect();
            std::thread::sleep(S);
            curl_gets("http://10.7.0.2/bytes/3000000", &expected(3_000_000));
            // Whoever waits for space sleeps.
            let before = processor_time();
            std::thread::sleep(3 * S);
            let used = processor_time() - before;
            assert!(used < 50 * MS, "{used:?} in three seconds");
            // And now one of them reads after all.
            let mut last = lazy.into_iter().next_back().unwrap();
            let mut space = vec![0; 20_000_000];
            last.read_exact(&mut space).unwrap();
            let begin = space.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            assert!(space[begin..] == expected((space.len() - begin) as u64));
        })
    });
}

#[test]
fn dropped_after_write() {
    in_network("dropped_after_write", 60, || {
        bad_network("loss 5% delay 5ms");
        block_on(async {
            let stack = stack();
            let listener = stack.listen(80).unwrap();
            for _ in 0..5 {
                let theirs = std::thread::spawn(|| {
                    let mut stream = TcpStream::connect("10.7.0.2:80").unwrap();
                    let mut all = Vec::new();
                    stream.read_to_end(&mut all).unwrap();
                    all
                });
                let (stream, _) = listener.accept().await.unwrap();
                stream.write_all(&expected(200_000)).await.unwrap();
                drop(stream);
                let all = done(unblock(|| theirs.join().unwrap())).await;
                assert!(all == expected(200_000), "{} bytes", all.len());
            }
            drop(listener);
            stack.finish(10 * S).await;
        })
    });
}

#[test]
fn refused_by_linux() {
    in_network("refused_by_linux", 30, || {
        block_on(async {
            let stack = stack();
            let kind = |to: SocketAddrV4| {
                let stack = stack.clone();
                async move { stack.connect(to).await.err().unwrap().kind() }
            };
            assert_eq!(kind(SocketAddrV4::new(LINUX, 9)).await, std::io::ErrorKind::ConnectionRefused);
            let elsewhere = SocketAddrV4::new([8, 8, 8, 8].into(), 80);
            assert_eq!(kind(elsewhere).await, std::io::ErrorKind::HostUnreachable);
            // Nobody has this address, and nobody says so.
            let nobody = SocketAddrV4::new([10, 7, 0, 77].into(), 80);
            assert!(timeout(S, stack.connect(nobody)).await.is_err());
        })
    });
}

#[test]
fn idle_is_quiet() {
    in_network("idle_is_quiet", 90, || {
        block_on(async {
            let stack = stack();
            spawn(server::serve(stack.listen(80).unwrap()));
            let open = unblock(|| {
                (0..1000)
                    .map(|_| {
                        let mut stream = TcpStream::connect("10.7.0.2:80").unwrap();
                        stream.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                        assert!(stream.read(&mut [0; 1000]).unwrap() > 0);
                        stream
                    })
                    .collect::<Vec<_>>()
            });
            let open = done(open).await;
            sleep(12 * S).await; // the threads for blocking work are gone by then
            let before = processor_time();
            sleep(10 * S).await;
            let used = processor_time() - before;
            assert!(used < 50 * MS, "{used:?} in ten seconds");
            drop(open);
        })
    });
}

fn processor_time() -> Duration {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    let of = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    of(usage.ru_utime) + of(usage.ru_stime)
}

/// Downloads and uploads this much on a bad network.
fn both_ways(how: &'static str, count: u64) {
    bad_network(how);
    block_on(async {
        let stack = stack();
        spawn(server::serve(stack.listen(80).unwrap()));
        let listener = stack.listen(81).unwrap();
        let download =
            unblock(move || curl_gets(&format!("http://10.7.0.2/bytes/{count}"), &expected(count)));
        let upload = unblock(move || {
            let mut stream = TcpStream::connect("10.7.0.2:81").unwrap();
            stream.write_all(&expected(count)).unwrap();
            stream.shutdown(std::net::Shutdown::Write).unwrap();
            assert_eq!(stream.read(&mut [0; 9]).unwrap(), 2);
        });
        let (stream, _) = listener.accept().await.unwrap();
        let (mut all, mut space) = (Vec::<u8>::new(), vec![0; 100_000]);
        loop {
            match stream.read(&mut space).await.unwrap() {
                0 => break,
                n => all.extend(&space[..n]),
            }
        }
        assert!(all == expected(count), "{} bytes", all.len());
        stream.write_all(b"ok").await.unwrap();
        done(upload).await;
        done(download).await;
    });
}

#[test]
fn lossy_1() {
    in_network("lossy_1", 60, || both_ways("loss 1% delay 5ms", 10_000_000));
}

#[test]
fn lossy_5() {
    // Linux sends, too, and sometimes doubles its waiting time again and again (see below).
    in_network("lossy_5", 300, || both_ways("loss 5% delay 5ms", 500_000));
}

/// Only our side sends. Without timestamps, which we don't offer, nobody can measure any more if each group of segments has
/// a loss, and the doubled waiting times stay. With 20%, one of a hundred runs takes longer than a minute.
#[test]
fn lossy_10() {
    in_network("lossy_10", 100, || {
        bad_network("loss 10% delay 1ms");
        with_hyper(|| curl_gets("http://10.7.0.2/bytes/20000", &expected(20_000)));
    });
}

#[test]
fn reordered() {
    in_network("reordered", 60, || both_ways("delay 5ms reorder 75%", 5_000_000));
}

#[test]
fn doubled_and_damaged() {
    in_network("doubled_and_damaged", 60, || both_ways("delay 2ms duplicate 5% corrupt 1%", 5_000_000));
}

#[test]
fn far_away() {
    in_network("far_away", 60, || both_ways("delay 50ms", 10_000_000));
}

#[test]
fn ping_while_busy() {
    in_network("ping_while_busy", 60, || {
        with_hyper(|| {
            let busy = std::thread::spawn(|| {
                ok("curl -s --max-time 3 http://10.7.0.2/bytes/100000000000 > /dev/null; true")
            });
            let out = ok("ping -c 10 -i 0.2 -W 2 10.7.0.2");
            assert!(out.contains(" 0% packet loss"), "{out}");
            busy.join().unwrap();
        })
    });
}

#[test]
fn tcpdump_has_no_complaints() {
    in_network("tcpdump_has_no_complaints", 60, || {
        let dump = "tcpdump -Z root -i cloud0 -n -v -s 0 -w /tmp/net-dump tcp or icmp or arp";
        let mut dump = std::process::Command::new("sh")
            .args(["-c", &format!("exec {dump} 2>/dev/null")])
            .spawn()
            .unwrap();
        std::thread::sleep(S);
        with_hyper(|| {
            ok("ping -c 2 -i 0.2 10.7.0.2");
            curl_gets("http://10.7.0.2/bytes/2000000", &expected(2_000_000));
            assert!(!common::sh("curl -s http://10.7.0.2:81/").status.success());
        });
        std::thread::sleep(S);
        ok(&format!("kill {}", dump.id()));
        dump.wait().unwrap();
        let text = ok("tcpdump -Z root -r /tmp/net-dump -n -vv -S 2>&1; rm /tmp/net-dump");
        let ours = text.lines().filter(|l| l.trim_start().starts_with("10.7.0.2.")).count();
        assert!(ours > 1000 && text.contains("Flags [R.]"), "{ours} segments");
        for complaint in ["incorrect", " bad ", "[|tcp]", "truncated", "wrong", "invalid", "bogus"] {
            let lines: Vec<_> = text.lines().filter(|l| l.contains(complaint)).take(5).collect();
            assert!(lines.is_empty(), "{complaint}: {lines:#?}");
        }
    });
}

#[test]
fn answers_at_once() {
    // If the task that owns the card isn't woken, the next timer sends the answer. Everything works, only slowly.
    in_network("answers_at_once", 30, || {
        with_hyper(|| {
            let mut stream = TcpStream::connect("10.7.0.2:80").unwrap();
            stream.set_nodelay(true).unwrap();
            let mut times: Vec<_> = (0..101)
                .map(|_| {
                    let start = Instant::now();
                    stream.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
                    assert!(stream.read(&mut [0; 1000]).unwrap() > 0);
                    start.elapsed()
                })
                .collect();
            times.sort();
            assert!(times[50] < 5 * MS, "half of the answers took more than {:?}", times[50]);
        })
    });
}
