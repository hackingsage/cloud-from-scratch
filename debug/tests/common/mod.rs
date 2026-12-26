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

/// Without the random addresses that Linux gives each process, like GDB. Then addresses can be compared, except on the
/// stack: it begins behind the environment variables, and GDB adds some.
pub fn session_like_gdb(program: &Path, commands: &[&str]) -> Output {
    let mut c = Command::new("setarch");
    c.args(["-R", env!("CARGO_BIN_EXE_debug")])
        .arg(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let _ = child.stdin.take().unwrap().write_all((commands.join("\n") + "\n").as_bytes());
    finish(child)
}

pub fn session(program: &Path, args: &[&str], commands: &[&str]) -> Output {
    session_with(&[], program, args, commands)
}

/// Runs a Python script inside of GDB. It has the program loaded, and `go(command)`, which runs a command that lets the
/// program go on, and returns False when the program has ended.
pub fn gdb(program: &Path, args: &[&str], script: &str) -> String {
    let start = r#"
import gdb, os
for option in ("pagination off", "confirm off", "print inferior-events off", "print thread-events off", "debuginfod enabled off", "debug-file-directory /does/not/exist",
               "print elements unlimited", "print repeats unlimited", "print null-stop on", "print symbol off", "width 0", "breakpoint pending on"):
    gdb.execute("set " + option)
def go(command):
    # Its output would land in the middle of ours.
    gdb.execute("run >/dev/null" if command == "run" else command, to_string=True)
    return gdb.selected_inferior().pid != 0
def place(frame):
    line = frame.find_sal()
    return "%s %s:%d" % (frame.name(), os.path.basename(line.symtab.filename) if line.symtab else "", line.line)
def say(*what):
    print("GDB:", *what)
"#;
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(std::process::id().to_string());
    let file = folder.join(format!("{:?}.py", std::thread::current().id()));
    std::fs::write(&file, format!("{start}{script}")).unwrap();
    let mut command = Command::new("gdb");
    command.args(["-q", "-nx", "-batch", "-x"]).arg(&file).arg("--args").arg(program).args(args);
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("these tests need GDB");
    let out = finish(child);
    assert!(!out.stderr.contains("Traceback") && !out.stderr.contains("Error"), "{}", out.all());
    out.stdout.lines().filter_map(|l| l.strip_prefix("GDB: ")).map(|l| format!("{l}\n")).collect()
}

/// "function file:line" of each stop in our output. The arguments are left out.
pub fn stops(out: &Output) -> Vec<String> {
    let mut found = Vec::new();
    for line in out.stdout.lines().filter(|l| l.starts_with("thread ") && l.contains(" at ")) {
        let Some((_, place)) = line.split_once(": ") else { continue };
        let Some((function, at)) = place.rsplit_once(" at ") else { continue };
        found.push(format!("{} {at}", function.split(" (").next().unwrap()));
    }
    found
}

/// A debugger that we talk to step by step.
pub struct Live {
    child: Child,
    input: Option<std::process::ChildStdin>,
    lines: std::sync::mpsc::Receiver<String>,
    pub seen: String,
}

impl Live {
    pub fn new(mut command: Command) -> Live {
        let mut child = command.stderr(Stdio::inherit()).spawn().unwrap();
        let out = std::io::BufReader::new(child.stdout.take().unwrap());
        let (send, lines) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for line in std::io::BufRead::lines(out).map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Live { input: child.stdin.take(), child, lines, seen: String::new() }
    }

    pub fn say(&mut self, commands: &str) {
        writeln!(self.input.as_mut().unwrap(), "{commands}").unwrap();
    }

    /// The next line with this text.
    #[track_caller]
    pub fn hear(&mut self, text: &str) -> String {
        loop {
            match self.lines.recv_timeout(Duration::from_secs(10)) {
                Ok(line) => {
                    self.seen += &format!("{line}\n");
                    if line.contains(text) {
                        return line;
                    }
                }
                Err(_) => {
                    let _ = self.child.kill();
                    panic!("no {text:?} in\n{}", self.seen);
                }
            }
        }
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// The process that's being debugged.
    pub fn target(&mut self) -> i32 {
        self.say("process");
        loop {
            // The greeting has this word, too.
            if let Some(number) = self.hear("process ").strip_prefix("process ") {
                return number.parse().unwrap();
            }
        }
    }

    pub fn end(mut self) {
        drop(self.input.take());
        let start = Instant::now();
        while self.child.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(10) {
                let _ = self.child.kill();
                panic!("debug doesn't end\n{}", self.seen);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// A program that isn't started by the debugger. Whatever happens in the test, it doesn't stay behind.
pub struct Target(pub Child);

impl Drop for Target {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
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
