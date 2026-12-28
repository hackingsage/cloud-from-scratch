mod common;

use common::{alone, processor_time, took, within};
use runtime::net::{Async, TcpListener, TcpStream};
use runtime::{Builder, block_on, sleep, spawn, timeout};
use std::io::{ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

const MS: Duration = Duration::from_millis(1);

async fn pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
    (client, listener.accept().await.unwrap().0)
}

fn data(n: usize, length: usize) -> Vec<u8> {
    (0..length).map(|i| (i / 5 * 31 + n) as u8).collect()
}

async fn echo(stream: TcpStream) -> std::io::Result<()> {
    let mut buffer = [0; 5000];
    loop {
        let n = stream.read(&mut buffer).await?;
        if n == 0 {
            return stream.shutdown(Shutdown::Write);
        }
        stream.write_all(&buffer[..n]).await?;
    }
}

async fn read_to_end(stream: &TcpStream) -> std::io::Result<Vec<u8>> {
    let (mut all, mut buffer) = (Vec::new(), [0; 7000]);
    loop {
        match stream.read(&mut buffer).await? {
            0 => return Ok(all),
            n => all.extend(&buffer[..n]),
        }
    }
}

#[test]
fn echo_big() {
    // Both directions at once, on each of 100 connections. The buffers in Linux are far too small for all of it.
    const SIZE: usize = 3 << 20;
    within(100, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let server = spawn(async move {
                loop {
                    spawn(echo(listener.accept().await.unwrap().0));
                }
            });
            let clients: Vec<_> = (0..100)
                .map(|n| {
                    spawn(async move {
                        let stream = Arc::new(TcpStream::connect(address).await.unwrap());
                        let writer = stream.clone();
                        let writing = spawn(async move {
                            writer.write_all(&data(n, SIZE)).await.unwrap();
                            writer.shutdown(Shutdown::Write).unwrap();
                        });
                        let back = read_to_end(&stream).await.unwrap();
                        writing.await.unwrap();
                        assert!(back == data(n, SIZE), "client {n}: {} bytes", back.len());
                    })
                })
                .collect();
            for client in clients {
                client.await.unwrap();
            }
            server.abort();
        })
    });
}

#[test]
fn addresses() {
    within(5, || {
        block_on(async {
            for host in ["127.0.0.1:0", "[::1]:0"] {
                let listener = TcpListener::bind(host).unwrap();
                let client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
                let (server, from) = listener.accept().await.unwrap();
                assert_eq!(from, client.local_addr().unwrap());
                assert_eq!(client.peer_addr().unwrap(), listener.local_addr().unwrap());
                server.set_nodelay(true).unwrap();
                server.write_all(b"hello").await.unwrap();
                drop(server);
                assert_eq!(read_to_end(&client).await.unwrap(), b"hello");
            }
        })
    });
}

#[test]
fn connect_refused() {
    within(5, || {
        block_on(async {
            let address = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap(); // closed again
            let error = TcpStream::connect(address).await.err().unwrap();
            assert_eq!(error.kind(), ErrorKind::ConnectionRefused);
        })
    });
}

#[test]
fn other_side_hangs_up() {
    within(20, || {
        block_on(async {
            // While we read
            let (a, b) = pair().await;
            let reading = spawn(async move { a.read(&mut [0; 10]).await });
            sleep(20 * MS).await;
            drop(b);
            assert_eq!(reading.await.unwrap().unwrap(), 0);

            // While we write, and it hasn't read what we sent
            let (a, b) = pair().await;
            let writing = spawn(async move {
                loop {
                    if let Err(e) = a.write_all(&[1; 100_000]).await {
                        return e.kind();
                    }
                }
            });
            sleep(50 * MS).await;
            drop(b);
            let kind = writing.await.unwrap();
            assert!([ErrorKind::ConnectionReset, ErrorKind::BrokenPipe].contains(&kind), "{kind:?}");
        })
    });
}

#[test]
fn half_closed() {
    within(5, || {
        block_on(async {
            let (a, b) = pair().await;
            a.write_all(b"question").await.unwrap();
            a.shutdown(Shutdown::Write).unwrap();
            assert_eq!(read_to_end(&b).await.unwrap(), b"question");
            b.write_all(b"answer").await.unwrap();
            drop(b);
            assert_eq!(read_to_end(&a).await.unwrap(), b"answer");
        })
    });
}

#[test]
fn data_and_the_end_together() {
    // Linux tells us about both at once, before we read. After the data, nothing new will ever happen here.
    within(5, || {
        block_on(async {
            let (a, b) = pair().await;
            b.write_all(b"bye").await.unwrap();
            drop(b);
            sleep(50 * MS).await;
            let mut buffer = [0; 10];
            assert_eq!(a.read(&mut buffer).await.unwrap(), 3);
            assert_eq!(a.read(&mut buffer).await.unwrap(), 0);
            assert_eq!(a.read(&mut buffer).await.unwrap(), 0);
        })
    });
}

#[test]
fn edge_between_try_and_wait() {
    // Single bytes, there and back. Each one arrives at some moment around "nothing here, so I'll wait".
    within(40, || {
        Builder::new().threads(4).block_on(async {
            let mut tasks = Vec::new();
            for _ in 0..8 {
                let (a, b) = pair().await;
                a.set_nodelay(true).unwrap();
                b.set_nodelay(true).unwrap();
                tasks.push(spawn(async move { echo(b).await.unwrap() }));
                tasks.push(spawn(async move {
                    for i in 0..12_500u32 {
                        a.write_all(&[i as u8]).await.unwrap();
                        let mut back = [0];
                        assert_eq!(a.read(&mut back).await.unwrap(), 1);
                        assert_eq!(back[0], i as u8);
                    }
                }));
            }
            for task in tasks {
                task.await.unwrap();
            }
        })
    });
}

#[test]
fn two_wait_for_one() {
    within(10, || {
        block_on(async {
            let listener = Arc::new(TcpListener::bind("127.0.0.1:0").unwrap());
            let address = listener.local_addr().unwrap();
            let accept = |listener: Arc<TcpListener>| spawn(async move { listener.accept().await.unwrap() });
            let tasks = [accept(listener.clone()), accept(listener.clone()), accept(listener)];
            sleep(20 * MS).await;
            let _clients = [connect(address), connect(address), connect(address)];
            for task in tasks {
                task.await.unwrap();
            }
        })
    });
}

fn connect(address: SocketAddr) -> std::net::TcpStream {
    std::net::TcpStream::connect(address).unwrap()
}

#[test]
fn number_is_not_reused() {
    // The files get the same descriptor again and again. News about an old one mustn't confuse a new one.
    within(30, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            for i in 0..3000u32 {
                let client = TcpStream::connect(address).await.unwrap();
                let (server, _) = listener.accept().await.unwrap();
                client.write_all(&i.to_ne_bytes()).await.unwrap();
                let mut got = [0; 4];
                assert_eq!(server.read(&mut got).await.unwrap(), 4);
                assert_eq!(u32::from_ne_bytes(got), i);
            }
        })
    });
}

#[test]
fn a_pipe() {
    within(5, || {
        block_on(async {
            let (reader, mut writer) = std::io::pipe().unwrap();
            let reader = Async::new(reader).unwrap();
            let reading = spawn(async move {
                let mut buffer = [0; 10];
                let n = reader.read_with(|mut r| r.read(&mut buffer)).await.unwrap();
                buffer[..n].to_vec()
            });
            sleep(20 * MS).await;
            writer.write_all(b"pipe").unwrap();
            assert_eq!(reading.await.unwrap(), b"pipe");
        })
    });
}

#[test]
fn a_file_says_no() {
    within(5, || {
        block_on(async {
            let error = Async::new(std::fs::File::open("/etc/passwd").unwrap()).err().unwrap();
            assert_eq!(error.kind(), ErrorKind::PermissionDenied);
        })
    });
}

#[test]
fn outlives_its_runtime() {
    within(5, || {
        let (a, b) = block_on(pair());
        b_writes(&b);
        // What needs no waiting still works. Waiting would be forever, so it's an error.
        block_on(async {
            let mut buffer = [0; 10];
            assert_eq!(a.read(&mut buffer).await.unwrap(), 2);
            let error = a.read(&mut buffer).await.unwrap_err();
            assert_eq!(error.to_string(), "the runtime of this file has ended");
        });
    });
}

fn b_writes(b: &TcpStream) {
    block_on(async { b.write_all(b"hi").await.unwrap() });
}

#[test]
fn long_task_does_not_block_others() {
    // One task computes for a second, right after an event has woken it. Everybody else sleeps at that moment.
    within(20, || {
        Builder::new().threads(2).block_on(async {
            let (a, b) = pair().await;
            let _computes = spawn(async move {
                a.read(&mut [0; 1]).await.unwrap();
                let start = Instant::now();
                while start.elapsed() < Duration::from_secs(1) {
                    std::hint::spin_loop();
                }
            });
            let ticks = spawn(async {
                let mut worst = Duration::ZERO;
                for _ in 0..20 {
                    let start = Instant::now();
                    sleep(20 * MS).await;
                    worst = worst.max(start.elapsed() - 20 * MS);
                }
                worst
            });
            sleep(50 * MS).await;
            b.write_all(&[1]).await.unwrap();
            let worst = ticks.await.unwrap();
            assert!(worst < 100 * MS, "a timer was {worst:?} late");
        })
    });
}

#[test]
fn idle_connections_are_quiet() {
    alone("idle_connections_are_quiet", || {
        block_on(async {
            let mut pairs = Vec::new();
            for _ in 0..400 {
                let (a, b) = pair().await;
                spawn(echo(b));
                pairs.push(a);
            }
            sleep(100 * MS).await;
            let (before, start) = (processor_time(), Instant::now());
            sleep(Duration::from_secs(2)).await;
            let used = processor_time() - before;
            assert!(used < 10 * MS, "{used:?} in {:?}", start.elapsed());
            drop(pairs);
        })
    });
}

#[test]
fn out_of_files() {
    alone("out_of_files", || {
        let limit = libc::rlimit { rlim_cur: 64, rlim_max: 64 };
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) }, 0);
            // As in examples/echo.rs
            spawn(async move {
                loop {
                    match listener.accept().await {
                        Ok((stream, _)) => drop(spawn(echo(stream))),
                        Err(_) => sleep(100 * MS).await,
                    }
                }
            });
            // Client and server share the limit. In the end, connections are open that the server can't accept.
            let mut clients: Vec<_> =
                std::iter::from_fn(|| std::net::TcpStream::connect(address).ok()).collect();
            assert!(clients.len() > 20);
            sleep(200 * MS).await;
            let before = processor_time();
            sleep(Duration::from_secs(1)).await;
            let used = processor_time() - before;
            assert!(used < 50 * MS, "{used:?} for one second of waiting");
            // Some hang up, and the others are served.
            clients.truncate(10);
            sleep(300 * MS).await;
            let (time, _) = took(|| {
                for client in &mut clients {
                    client.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                    client.write_all(b"x").unwrap();
                    client.read_exact(&mut [0]).unwrap();
                }
                let mut late = std::net::TcpStream::connect(address).unwrap();
                late.write_all(b"x").unwrap();
                late.read_exact(&mut [0]).unwrap();
            });
            assert!(time < Duration::from_secs(1), "{time:?}");
        });
    });
}

#[test]
fn accept_with_a_timeout() {
    within(5, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            assert!(timeout(10 * MS, listener.accept()).await.is_err());
            let _client = connect(listener.local_addr().unwrap());
            assert!(timeout(1000 * MS, listener.accept()).await.unwrap().is_ok());
        })
    });
}
