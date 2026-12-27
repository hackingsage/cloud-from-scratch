#![allow(dead_code)] // each test file uses only some of these

use std::io::Write;
use std::process::Command;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// A runtime that forgets a task hangs. So nothing that uses one may run without a limit.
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

/// Runs this test in a process of its own, because it looks at the whole process. `name` is the test's.
pub fn alone(name: &str, f: impl FnOnce()) {
    if std::env::var("ALONE").as_deref() == Ok(name) {
        return within(60, f);
    }
    let out = Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env("ALONE", name)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout) + String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && text.contains("1 passed"), "{text}");
}

/// What the whole process has used so far.
pub fn processor_time() -> Duration {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) }, 0);
    let of = |t: libc::timeval| Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000);
    of(usage.ru_utime) + of(usage.ru_stime)
}

pub fn open_files() -> usize {
    std::fs::read_dir("/proc/self/fd").unwrap().count()
}

pub fn threads() -> usize {
    std::fs::read_dir("/proc/self/task").unwrap().count()
}

pub fn took<T>(f: impl FnOnce() -> T) -> (Duration, T) {
    let start = Instant::now();
    let result = f();
    (start.elapsed(), result)
}
