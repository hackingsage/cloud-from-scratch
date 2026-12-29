#![allow(dead_code)] // each test file uses only some of these

use std::io::Write;
use std::process::{Command, Output};
use std::sync::mpsc;
use std::time::Duration;

/// A lost packet looks like a program that hangs. So nothing that uses the network may run without a limit.
pub fn within<T>(seconds: u64, f: impl FnOnce() -> T) -> T {
    let (done, wait) = mpsc::channel::<()>();
    let name = std::thread::current().name().unwrap_or("?").to_string();
    std::thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(seconds)) == Err(mpsc::RecvTimeoutError::Timeout) {
            // Not with `eprintln!`: the test program would keep that for later, and there's no later.
            let _ = writeln!(std::io::stderr(), "\n{name} HANGS: not done after {seconds} seconds");
            std::process::abort();
        }
    });
    let result = f();
    drop(done);
    result
}

/// Runs this test again as a process of its own, in a private network with the card `cloud0`. `name` is the test's.
pub fn in_network(name: &str, seconds: u64, f: impl FnOnce()) {
    if std::env::var("IN_NETWORK").as_deref() == Ok(name) {
        return within(seconds, f);
    }
    let out = Command::new(concat!(env!("CARGO_MANIFEST_DIR"), "/net-shell"))
        .arg(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env("IN_NETWORK", name)
        .output()
        .expect("net-shell");
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

pub fn sh(command: &str) -> Output {
    Command::new("sh").args(["-c", command]).output().unwrap()
}

/// The output of a command that must work.
pub fn ok(command: &str) -> String {
    let out = sh(command);
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(out.status.success(), "{command}\n{text}{}", String::from_utf8_lossy(&out.stderr));
    text
}

/// xorshift, so that a seed always gives the same decisions.
#[derive(Clone)]
pub struct Dice(u64);

impl Dice {
    pub fn new(seed: u64) -> Dice {
        Dice((seed + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % n.max(1) as u64) as usize
    }

    pub fn chance(&mut self, of: f64) -> bool {
        (self.below(1 << 30) as f64) < of * (1u64 << 30) as f64
    }

    pub fn bytes(&mut self, length: usize) -> Vec<u8> {
        (0..length).map(|_| self.below(256) as u8).collect()
    }
}
