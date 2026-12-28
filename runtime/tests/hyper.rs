//! `hyper` on our runtime. The large tests, with `curl`, are in real.sh.

mod common;
#[path = "../examples/hyper_server/io.rs"]
mod io;
#[path = "../examples/hyper_server/server.rs"]
mod server;

use common::{took, within};
use runtime::{block_on, net::TcpListener, spawn};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

/// Starts the server, and runs this next to it on a normal thread.
fn with_server(patience: Duration, f: impl FnOnce(SocketAddr) + Send + 'static) {
    within(30, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            spawn(server::serve(listener, env!("CARGO_MANIFEST_DIR").into(), patience));
            if let Err(runtime::JoinError::Panicked(why)) = runtime::unblock(move || f(address)).await {
                std::panic::resume_unwind(why);
            }
        })
    })
}

fn ask(stream: &mut TcpStream, path: &str) -> String {
    write!(stream, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    String::from_utf8(answer).unwrap()
}

#[test]
fn answers() {
    with_server(Duration::from_secs(9), |address| {
        let ask = |path| ask(&mut TcpStream::connect(address).unwrap(), path);
        assert!(ask("/").ends_with("\r\n\r\nHello from a runtime made by hand.\n"));
        assert!(ask("/file/Cargo.toml").ends_with(include_str!("../Cargo.toml")));
        for path in
            ["/file/", "/file/src", "/file/../Cargo.toml", "/file/.hidden", "/file/src/lib.rs", "/nothing"]
        {
            assert!(ask(path).starts_with("HTTP/1.1 404"), "{path}");
        }
        let (time, answer) = took(|| ask("/slow"));
        assert!(answer.contains("one second") && time >= Duration::from_secs(1));
    });
}

#[test]
fn panic_only_ends_its_connection() {
    with_server(Duration::from_secs(9), |address| {
        let mut other = TcpStream::connect(address).unwrap();
        for _ in 0..20 {
            assert_eq!(ask(&mut TcpStream::connect(address).unwrap(), "/panic"), "");
        }
        assert!(ask(&mut other, "/").starts_with("HTTP/1.1 200"));
    });
}

#[test]
fn header_timeout() {
    // A client that sends its question one byte at a time keeps a connection busy for as long as it likes. Not with us.
    with_server(Duration::from_millis(500), |address| {
        let mut slow = TcpStream::connect(address).unwrap();
        let (time, _) = took(|| {
            for byte in b"GET / HTTP/1.1\r\nHost: a-very-long-name-that-never-ends".iter().cycle() {
                if slow.write_all(&[*byte]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        assert!((400..3000).contains(&time.as_millis()), "{time:?}");
    });
}

#[test]
fn no_tokio_inside() {
    use hyper::{Response, server::conn::http1, service::service_fn};
    within(10, || {
        block_on(async {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let client = runtime::unblock(move || ask(&mut TcpStream::connect(address).unwrap(), "/"));
            let (stream, _) = listener.accept().await.unwrap();
            let look = service_fn(|_| async {
                let tokio = tokio::runtime::Handle::try_current().is_ok();
                let thread = std::thread::current().name().unwrap_or("?").to_string();
                Ok::<_, std::convert::Infallible>(Response::new(format!("tokio {tokio}, {thread}")))
            });
            spawn(async move { http1::Builder::new().serve_connection(io::Io(stream), look).await.unwrap() });
            let answer = client.await.unwrap();
            assert!(answer.contains("\r\n\r\ntokio false, worker "), "{answer}");
        })
    });
}
