//! Sends a megabyte to everybody who asks, one segment at a time. Inside of ./net-shell:
//!
//!     cargo run --release --example simple_server &     curl -o /dev/null http://10.7.0.2/
use net::{card::Card, simple};

fn main() -> std::io::Result<()> {
    let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 1000000\r\n\r\n";
    let content = [head.as_bytes(), &[b'.'; 1_000_000]].concat();
    simple::serve(&Card::open("cloud0")?, [10, 7, 0, 2].into(), 80, |question| {
        question.ends_with(b"\r\n\r\n").then(|| content.clone())
    })
}
