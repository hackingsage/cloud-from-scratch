// What all test files share: compiling small C programs, and talking to `debug` and to GDB.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct Output {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<i32>,
}

impl Output {
    /// Both outputs, for messages of failed tests.
    pub fn all(&self) -> String {
        format!("--- stdout\n{}--- stderr\n{}--- code {:?}", self.stdout, self.stderr, self.code)
    }

    #[track_caller]
    pub fn has(&self, text: &str) {
        assert!(self.stdout.contains(text) || self.stderr.contains(text), "no {text:?} in\n{}", self.all());
    }

    #[track_caller]
    pub fn lacks(&self, text: &str) {
        assert!(!self.stdout.contains(text) && !self.stderr.contains(text), "{text:?} in\n{}", self.all());
    }

    pub fn lines_with<'a>(&'a self, text: &str) -> Vec<&'a str> {
        self.stdout.lines().filter(|l| l.contains(text)).collect()
    }
}

/// Compiles tests/programs/NAME.c, and returns the path of the program. Each test process has its own folder.
pub fn program(name: &str, flags: &[&str]) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs").join(format!("{name}.c"));
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(std::process::id().to_string());
    std::fs::create_dir_all(&folder).unwrap();
    let mut key = format!("{name}{}", flags.concat());
    key.retain(|c| c.is_ascii_alphanumeric() || c == '_');
    let out = folder.join(key);
    // Two tests may want the same program at once. So each writes its own file, and renames it.
    let part = out.with_extension(format!("{:?}", std::thread::current().id()).replace(['(', ')'], ""));
    let done = Command::new("gcc")
        .args(["-g", "-pthread", "-o"])
        .arg(&part)
        .args(flags)
        .arg(&source)
        .output()
        .expect("these tests need GCC");
    assert!(done.status.success(), "{}", String::from_utf8_lossy(&done.stderr));
    std::fs::rename(&part, &out).unwrap();
    out
}

pub fn debug() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_debug"));
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c
}

/// Waits for the end, but at most 30 seconds. A debugger that hangs must fail its test, not stop all tests.
pub fn finish(mut child: Child) -> Output {
    let readers = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let read = |mut from: Box<dyn std::io::Read + Send>| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = from.read_to_end(&mut bytes);
            String::from_utf8_lossy(&bytes).into_owned()
        })
    };
    let (out, err) = (read(Box::new(readers.0)), read(Box::new(readers.1)));
    let start = Instant::now();
    let mut late = false;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if start.elapsed() > Duration::from_secs(30) {
            late = true;
            child.kill().unwrap();
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let output = Output { stdout: out.join().unwrap(), stderr: err.join().unwrap(), code: status.code() };
    assert!(!late, "debug hangs\n{}", output.all());
    output
}

pub fn session_with(options: &[&str], program: &Path, args: &[&str], commands: &[&str]) -> Output {
    let mut child = debug().args(options).arg(program).args(args).spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all((commands.join("\n") + "\n").as_bytes());
    finish(child)
}

pub fn session(program: &Path, args: &[&str], commands: &[&str]) -> Output {
    session_with(&[], program, args, commands)
}

pub fn alive(pid: u32) -> bool {
    // A process that has ended, but that nobody has asked about yet, is in state Z.
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| !s.rsplit(')').next().unwrap_or("").trim_start().starts_with('Z'))
}

pub fn wait_until(what: &str, mut ready: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ready() {
        assert!(start.elapsed() < Duration::from_secs(10), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}
