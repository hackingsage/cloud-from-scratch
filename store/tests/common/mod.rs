#![allow(dead_code)] // each test file uses only some of these

use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

/// Not too short: a virtual disk may lose its "done", and then Linux looks for itself only after 30 seconds.
///
/// Two threads that wait for each other look like a program that hangs. So no test with threads may run without a limit.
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

/// An empty folder for this test. It stays afterwards, so that one can look at it.
pub fn fresh(name: &str) -> PathBuf {
    // STORE_TMP: to run the same test several times next to each other
    let all = std::env::var("STORE_TMP").unwrap_or(env!("CARGO_TARGET_TMPDIR").into());
    let path = PathBuf::from(all).join(name);
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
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
