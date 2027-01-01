//! `kill -9` in the middle of writing. That isn't a power cut: Linux still has everything that was written, and saves it some
//! time later. So this tests the real files and the real server, and `power.rs` tests the power cuts.

mod common;

use common::{Dice, fresh, within};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

/// Ends with the test, also if that fails.
struct Server(Child);

impl Server {
    fn kill(&mut self) {
        let _ = self.0.kill(); // that's `kill -9`
        let _ = self.0.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.kill();
    }
}

fn start(file: &std::path::Path) -> (Server, TcpStream) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_stored"))
        .args(["--port", "0"])
        .arg(file)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let port: u16 = line.trim().rsplit(':').next().unwrap().parse().unwrap();
    (Server(child), TcpStream::connect(("127.0.0.1", port)).unwrap())
}

#[test]
fn killed_while_writing() {
    within(900, || {
        let file = fresh("killed_while_writing").join("s");
        let (mut dice, mut confirmed, mut killed_busy) = (Dice::new(1), 0i64, 0);
        // In each round, one more may have been saved without an answer.
        let mut possible = 1;
        for round in 0..200 {
            let (mut server, stream) = start(&file);
            let wait = Duration::from_micros(dice.below(30_000) as u64);
            let killer = thread::spawn(move || {
                thread::sleep(wait);
                server.kill();
            });
            // Each time, a counter and a long value with the same number
            let mut stream = BufReader::new(stream);
            let mut first = true;
            loop {
                let n = possible.to_string();
                let long = n.repeat(3000 / n.len());
                let all = format!(
                    "*1\r\n$5\r\nMULTI\r\n*2\r\n$4\r\nINCR\r\n$1\r\nn\r\n*3\r\n$3\r\nSET\r\n$4\r\nlong\r\n${}\r\n{long}\r\n*1\r\n$4\r\nEXEC\r\n",
                    long.len()
                );
                let _ = stream.get_mut().write_all(all.as_bytes());
                // +OK, +QUEUED, +QUEUED, *2, :n, +OK
                let lines: Vec<String> = stream.by_ref().lines().take(6).map_while(Result::ok).collect();
                let Some(answer) = lines.get(4) else { break };
                let n: i64 = answer.strip_prefix(':').unwrap().parse().unwrap();
                let most = if first { possible } else { confirmed + 1 };
                assert!((confirmed + 1..=most).contains(&n), "round {round}: {n} after {confirmed}");
                (confirmed, possible, first) = (n, n + 1, false);
            }
            possible += 1;
            killed_busy += !first as u32;
            killer.join().unwrap();
        }
        println!("{confirmed} confirmed, killed {killed_busy} times while it was working");
        assert!(killed_busy > 100);
        let store = store::Store::open(&file).unwrap();
        let view = store.read().unwrap();
        store::check::store(&view).unwrap();
        let n: i64 = String::from_utf8(view.get(b"n").unwrap().unwrap()).unwrap().parse().unwrap();
        assert!((confirmed..=possible).contains(&n));
    })
}
