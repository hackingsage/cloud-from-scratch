//! Fetches something from a web server on Linux's side. Inside of ./net-shell:
//!
//!     python3 -m http.server --bind 10.7.0.1 8000 &
//!     cargo run --release --example download -- /Cargo.toml
use std::io::Write;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let path = std::env::args().nth(1).unwrap_or("/".into());
    runtime::block_on(async {
        let stack = net::Stack::open("cloud0", "10.7.0.2/24")?;
        let stream = stack.connect("10.7.0.1:8000".parse().expect("an address")).await?;
        let start = Instant::now();
        stream.write_all(format!("GET {path} HTTP/1.0\r\n\r\n").as_bytes()).await?;
        let (mut space, mut count) = (vec![0; 65536], 0);
        loop {
            let n = stream.read(&mut space).await?;
            if n == 0 {
                break;
            }
            std::io::stdout().write_all(&space[..n])?;
            count += n;
        }
        eprintln!("{count} bytes in {:?}", start.elapsed());
        drop(stream);
        stack.finish(Duration::from_secs(5)).await; // or our goodbye would get lost with us
        Ok(())
    })
}
