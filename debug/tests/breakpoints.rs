mod common;
use common::*;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::process::{Command, Stdio};

/// The address of a function in the file.
fn address(path: &Path, name: &str) -> u64 {
    let out = Command::new("nm").arg(path).output().unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    let line = text.lines().find(|l| l.ends_with(&format!(" {name}"))).unwrap();
    u64::from_str_radix(line.split(' ').next().unwrap(), 16).unwrap()
}

fn fixed(name: &str) -> (std::path::PathBuf, u64) {
    let path = program(name, &["-no-pie"]);
    let add = address(&path, "add");
    (path, add)
}

#[test]
fn stops_every_time() {
    let (path, add) = fixed("loop");
    let out = session(&path, &[], &[&format!("break *{add:#x}"), "run", "c", "c", "c", "c", "c"]);
    assert_eq!(out.lines_with("stopped at breakpoint 1").len(), 5, "{}", out.all());
    out.has("sum 15");
    out.has("exited with code 0");
}

#[test]
fn hidden() {
    let (path, add) = fixed("loop");
    let look = [format!("memory {add:#x} 8"), format!("disassemble {add:#x}")];
    let out = session(
        &path,
        &[],
        &["start", &look[0], &look[1], &format!("break *{add:#x}"), &look[0], &look[1], "delete 1"],
    );
    let with_address = format!("{add:#x}:");
    let bytes = out.lines_with(&with_address);
    assert_eq!(bytes.len(), 2, "{}", out.all());
    assert_eq!(bytes[0], bytes[1]);
    // The first instruction depends on the compiler, but it must be the same one both times.
    let instruction = format!("{add:#x}  ");
    let first = out.lines_with(&instruction);
    assert!(first.len() == 2 && first[0] == first[1], "{}", out.all());
    out.lacks("int3");
}

#[test]
fn delete_where_it_stands() {
    let (path, add) = fixed("loop");
    let out = session(&path, &[], &[&format!("break *{add:#x}"), "run", "delete 1", "c"]);
    out.has("sum 15");
}

#[test]
fn two_at_one_place() {
    let (path, add) = fixed("loop");
    let b = format!("break *{add:#x}");
    let out = session(&path, &[], &[&b, &b, "run", "delete 1", "c", "delete 2", "c"]);
    assert_eq!(out.lines_with("breakpoint 1 and 2").len(), 1, "{}", out.all());
    assert_eq!(out.lines_with("stopped at breakpoint 2").len(), 1, "{}", out.all());
    out.has("sum 15");
}

/// A breakpoint that's set where the program stands doesn't count for this visit, but for the next.
#[test]
fn set_where_it_stands() {
    let (path, add) = fixed("loop");
    let b = format!("break *{add:#x}");
    let out = session(&path, &[], &[&b, "run", "delete 1", &b, "c", "c", "c", "c", "c"]);
    assert_eq!(out.lines_with("stopped at breakpoint 2").len(), 4, "{}", out.all());
    out.has("sum 15");
}

#[test]
fn stepping_onto_one_counts_as_a_hit() {
    let (path, add) = fixed("loop");
    let next = format!("break *{:#x}", add + 1); // after `push %rbp`, which has one byte
    let out = session(&path, &[], &[&format!("break *{add:#x}"), &next, "run", "stepi", "c", "c"]);
    let stops = out.lines_with("thread 1 stopped");
    assert_eq!(stops.len(), 4, "{}", out.all());
    for (stop, number) in stops.iter().zip([1, 2, 1, 2]) {
        assert!(stop.contains(&format!("breakpoint {number}")), "{}", out.all());
    }
}

#[test]
fn its_own_trap() {
    let out = session(&program("own_trap", &[]), &[], &["run", "c", "c"]);
    assert_eq!(out.lines_with("got SIGTRAP").len(), 2, "{}", out.all());
    out.has("handled 2");
}

#[test]
fn code_is_restored() {
    let (path, add) = fixed("loop");
    let mut target = Command::new(&path).arg("wait").stdout(Stdio::piped()).spawn().unwrap();
    let mut line = String::new();
    BufReader::new(target.stdout.take().unwrap()).read_line(&mut line).unwrap();
    let code = |pid: u32| {
        let mut mem = std::fs::File::open(format!("/proc/{pid}/mem")).unwrap();
        mem.seek(SeekFrom::Start(add)).unwrap();
        let mut bytes = [0; 64];
        mem.read_exact(&mut bytes).unwrap();
        bytes
    };
    let before = code(target.id());

    let mut child = debug().args(["-p", &target.id().to_string()]).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    for i in 0..20 {
        writeln!(stdin, "break *{:#x}", add + i).unwrap();
    }
    writeln!(stdin, "process").unwrap();
    let mut out = BufReader::new(child.stdout.take().unwrap());
    loop {
        line.clear();
        assert!(out.read_line(&mut line).unwrap() > 0);
        if line.starts_with("process ") {
            break;
        }
    }
    assert_ne!(code(target.id()), before, "the breakpoints must really be there");
    writeln!(stdin, "detach").unwrap();
    drop(stdin);
    child.wait().unwrap();
    assert_eq!(code(target.id()), before);
    assert_eq!(target.wait().unwrap().code(), Some(0));
}

#[test]
fn bad_places() {
    let (path, add) = fixed("loop");
    let out = session(
        &path,
        &[],
        &[
            "start",
            "break *0x10",
            "break *zzz",
            "break",
            "delete 7",
            "breakpoints",
            &format!("break *{add:#x}"),
            "c",
        ],
    );
    assert_eq!(out.stderr.matches("error: ").count(), 4, "{}", out.all());
    out.has("stopped at breakpoint 1");
}
