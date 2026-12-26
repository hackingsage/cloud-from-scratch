mod common;
use common::*;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
fn runs_to_the_end() {
    let out = session(&program("hello", &[]), &[], &["run"]);
    out.has("hello from the program");
    out.has("exited with code 3");
}

#[test]
fn shows_registers_and_memory() {
    let path = program("hello", &["-no-pie"]);
    let out = session(&path, &[], &["start", "registers", "memory $rip 16"]);
    let registers = out.lines_with("  0x");
    assert_eq!(registers.len(), 17, "{}", out.all());
    let rip = registers.iter().find(|l| l.starts_with("rip")).unwrap();
    let rip =
        u64::from_str_radix(rip.rsplit("0x").next().unwrap().split_whitespace().next().unwrap(), 16).unwrap();
    // This program isn't movable, so its code is in the file at (address - 0x400000).
    let file = std::fs::read(&path).unwrap();
    let want: Vec<String> =
        file[(rip - 0x400000) as usize..][..16].iter().map(|b| format!("{b:02x}")).collect();
    out.has(&want.join(" "));
}

#[test]
fn stops_at_a_crash() {
    let out = session(&program("crash", &[]), &[], &["run", "continue"]);
    out.has("thread 1 got SIGSEGV at 0x8");
    out.has("killed by SIGSEGV");
}

#[test]
fn interrupts_a_sleep() {
    let mut child = debug().arg(program("sleeper", &[])).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"run\ncontinue\n").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    // Only the debugger gets it, as if somebody had pressed Ctrl+C in a terminal that the program doesn't share.
    unsafe { nix::libc::kill(child.id() as i32, nix::libc::SIGINT) };
    drop(stdin);
    let out = finish(child);
    out.has("interrupted");
    out.has("exited with code 0");
}

fn sleeper() -> std::process::Child {
    let mut child = Command::new(program("sleeper", &[])).stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    child
}

#[test]
fn joins_and_leaves() {
    for commands in ["registers\ndetach\n", "registers\n", "registers\nquit\n"] {
        let mut target = sleeper();
        let mut child = debug().args(["-p", &target.id().to_string()]).spawn().unwrap();
        child.stdin.take().unwrap().write_all(commands.as_bytes()).unwrap();
        let out = finish(child);
        out.has("rip");
        assert_eq!(target.wait().unwrap().code(), Some(0), "after {commands:?}: {}", out.all());
    }
}

#[test]
fn a_started_program_ends_with_us() {
    let mut child = debug().arg(program("sleeper", &[])).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"start\nprocess\n").unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let pid: u32 = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0, "debug ended too early");
        if let Some(pid) = line.strip_prefix("process ") {
            break pid.trim().parse().unwrap();
        }
    };
    assert!(alive(pid));
    child.kill().unwrap();
    child.wait().unwrap();
    wait_until("the program ends with the debugger", || !alive(pid));
}

#[test]
fn cannot_join() {
    let root = unsafe { nix::libc::geteuid() } == 0; // who may join everybody
    for (pid, reason) in
        [("999999999", "no process"), ("1", "not permitted")].into_iter().take(2 - root as usize)
    {
        let mut child = debug().args(["-p", pid]).spawn().unwrap();
        drop(child.stdin.take());
        let out = finish(child);
        out.has(reason);
        assert_eq!(out.code, Some(1), "{}", out.all());
    }
}

#[test]
fn bad_programs_and_commands() {
    let out = session(std::path::Path::new("/does/not/exist"), &[], &["run"]);
    out.has("error: ");
    let out = session(
        &program("hello", &[]),
        &[],
        &["registers", "nonsense", "memory", "memory 1 16", "start", "memory 1 16", "run"],
    );
    out.has("isn't running");
    out.has("nonsense");
    out.has("0x1");
    out.has("exited with code 3"); // none of that ended the session
}
