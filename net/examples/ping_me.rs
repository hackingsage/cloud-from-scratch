//! Answers `ping`:  ./net-shell, and in there:  cargo run --example ping_me &   ping 10.7.0.2
use net::card::Card;
use net::host::{Config, Host};
use net::wire::Mac;
use std::time::{Duration, Instant};

fn main() -> std::io::Result<()> {
    let card = Card::open("cloud0")?;
    let mut host =
        Host::new(Config { mac: Mac::OURS, address: [10, 7, 0, 2].into(), prefix: 24, key: [0, 0] });
    let mut space = [0; 2000];
    loop {
        match card.receive(&mut space) {
            Ok(n) => {
                host.frame_in(Instant::now(), &space[..n]);
                while let Some(frame) = host.frame_out(Instant::now()) {
                    card.send(&frame)?;
                }
            }
            // It's only a first example. The real one waits with `epoll`.
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1))
            }
            Err(e) => return Err(e),
        }
    }
}
