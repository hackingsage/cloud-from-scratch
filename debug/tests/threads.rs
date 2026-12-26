mod common;
use common::*;
use std::io::{BufRead, BufReader, Write};
use std::time::Duration;

#[test]
fn no_hit_is_lost() {
    let mut commands = vec!["break tick", "run"];
    commands.extend(vec!["c"; 1600]);
    let out = session(&program("crowd", &[]), &[], &commands);
    assert_eq!(
        out.lines_with("stopped at breakpoint 1").len(),
        1600,
        "{}",
        &out.stdout[out.stdout.len().saturating_sub(2000)..]
    );
    out.has("hits 1600");
    out.has("exited with code 0");
    // Each thread must have come by 100 times.
    for who in 0..16 {
        assert_eq!(out.lines_with(&format!("tick (who={who})")).len(), 100, "thread {who}");
    }
}

/// Deleting the breakpoint while others have already run into it must not hurt them.
#[test]
fn deleted_in_the_crowd() {
    for _ in 0..40 {
        let out = session(&program("crowd", &[]), &[], &["break tick", "run", "c", "c", "delete 1", "c"]);
        out.has("hits 1600");
    }
}

/// The same for letting go. A thread that has hit an `int3` which nobody will explain any more would be killed.
#[test]
fn leaves_a_crowd() {
    for _ in 0..40 {
        let out = session(&program("crowd", &[]), &[], &["break tick", "run", "c", "c", "detach"]);
        out.has("hits 1600");
    }
}

#[test]
fn next_in_the_crowd() {
    let mut commands = vec!["break many", "run", "delete 1"];
    commands.extend(vec!["next"; 50]);
    commands.push("c");
    let out = session(&program("crowd", &[]), &[], &commands);
    out.has("hits 1600");
    // One thread was followed all the time.
    let first = out.lines_with("stopped at breakpoint 1")[0].split(' ').nth(1).unwrap().to_string();
    assert_eq!(
        out.lines_with(" stopped: ").iter().filter(|l| l.starts_with(&format!("thread {first} "))).count(),
        50,
        "{}",
        out.all()
    );
}

#[test]
fn all_stand_still() {
    let mut child = debug().arg(program("crowd", &[])).arg("busy").spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"break tick\nrun\nprint busy\n").unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut next_list = || loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0);
        if line.starts_with('[') {
            break line;
        }
    };
    let before = next_list();
    std::thread::sleep(Duration::from_millis(100));
    stdin.write_all(b"print busy\n").unwrap();
    assert_eq!(before, next_list());
    assert!(!before.contains("[0, 0, 0, 0]"), "they must have run at all");
    drop(stdin);
    child.wait().unwrap();
}

#[test]
fn threads_come_and_go() {
    let mut commands = vec!["break tick", "run"];
    for _ in 0..200 {
        commands.extend(["threads", "backtrace", "c"]);
    }
    let out = session(&program("crowd", &[]), &["short"], &commands);
    assert_eq!(out.lines_with("stopped at breakpoint 1").len(), 200);
    assert_eq!(out.lines_with("#1  once (who=").len(), 200, "{}", &out.stdout[..3000]);
    out.has("hits 200");
}

#[test]
fn looks_at_another_thread() {
    let out = session(
        &program("crowd", &[]),
        &[],
        &["break tick", "run", "threads", "thread 1", "backtrace", "thread 99"],
    );
    out.has("* ");
    out.has("main (argc=1, argv=");
    out.has("no thread 99");
}

#[test]
fn main_ends_first() {
    let out = session(&program("crowd", &[]), &["alone"], &["break tick", "run", "threads", "c"]);
    out.has("stopped at breakpoint 1");
    out.has("still here, 1");
    out.has("exited with code 0");
}

#[test]
fn children_survive() {
    for how in ["fork", "system", "vfork"] {
        let out = session(&program("children", &[]), &[how], &["break visit", "run", "c", "c"]);
        out.has("child said 0");
        // The parent stops before and after its child, and the child never does.
        assert_eq!(out.lines_with("stopped at breakpoint 1").len(), 2, "{how}\n{}", out.all());
        out.has("exited with code 0");
    }
}

#[test]
fn becomes_another_program() {
    let hello = program("hello", &[]);
    let out = session(
        &program("becomes", &["-fPIE", "-pie"]),
        &[hello.to_str().unwrap()],
        &["break main", "break becomes.c:7", "break *0x10101010", "run", "c", "c", "backtrace", "c"],
    );
    out.has("main (argc=2, argv=");
    out.has("the process is now ");
    out.has("main () at hello.c:4");
    out.has("exited with code 3");
}

#[test]
fn killed_from_outside() {
    let mut child = debug().arg(program("crowd", &[])).arg("busy").spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(b"break tick\nrun\nprocess\n").unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let pid = loop {
        let mut line = String::new();
        assert!(out.read_line(&mut line).unwrap() > 0);
        if let Some(pid) = line.strip_prefix("process ") {
            break pid.trim().parse().unwrap();
        }
    };
    unsafe { nix::libc::kill(pid, nix::libc::SIGKILL) };
    wait_until("it dies", || !alive(pid as u32));
    stdin.write_all(b"registers\nbacktrace\nprint busy\nc\nquit\n").unwrap();
    drop(stdin);
    let mut rest = String::new();
    std::io::Read::read_to_string(&mut out, &mut rest).unwrap();
    assert!(rest.contains("killed by SIGKILL"), "{rest}");
    assert_eq!(child.wait().unwrap().code(), Some(0));
}

#[test]
fn joins_a_crowd() {
    let mut target = std::process::Command::new(program("crowd", &[])).arg("busy").spawn().unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let mut child = debug().args(["-p", &target.id().to_string()]).spawn().unwrap();
    child.stdin.take().unwrap().write_all(b"threads\ndetach\n").unwrap();
    let out = finish(child);
    out.has("5 threads");
    assert_eq!(target.wait().unwrap().code(), Some(0));
}
