// What an independent review found. Each of these failed at first.
mod common;
use common::*;
use nix::libc;
use std::process::Command;
use std::time::Duration;

// ---- Signals ----

#[test]
fn signals_are_not_lost() {
    let mut command = debug();
    command.arg(program("signals", &[])).arg("two");
    let mut d = Live::new(command);
    d.say("break here\nrun");
    d.hear("stopped at breakpoint 1");
    let pid = d.target();
    unsafe {
        libc::kill(pid, libc::SIGUSR1);
        libc::kill(pid, libc::SIGUSR2);
        libc::sigqueue(pid, libc::SIGRTMIN(), libc::sigval { sival_ptr: 42 as *mut _ });
    }
    d.say("c\nc");
    // Each one arrives, and the one with a value still has it.
    d.hear("first 1 second 1 value 42 sender 1");
    d.end();
}

#[test]
fn signals_survive_detach() {
    // As many as possible are on their way when we let go. The program must get them, and must not stand still.
    for round in 0..40 {
        let mut target = Target(
            Command::new(program("signals", &[]))
                .arg("wait")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        std::thread::sleep(Duration::from_millis(20));
        let pid = target.0.id() as i32;
        let mut command = debug();
        command.args(["-p", &pid.to_string()]);
        let mut d = Live::new(command);
        d.target();
        unsafe {
            libc::kill(pid, libc::SIGUSR1);
            libc::kill(pid, libc::SIGUSR2);
        }
        d.say(
            [
                "detach",
                "stepi\ndetach",
                "stepi\nstepi\ndetach",
                "stepi\nstepi\nbreak on_first\nc\nc\ndelete 1\ndetach",
                "stepi\nstepi",
            ][round % 5],
        );
        if round % 5 == 4 {
            // The debugger has sent a signal of its own, and before that one arrives, a third one comes in between.
            d.target();
            // To the thread, as if it came from an instruction: Linux takes those first.
            unsafe { libc::syscall(libc::SYS_tgkill, pid, pid, libc::SIGBUS) };
            d.say("stepi");
            d.hear("got SIGBUS");
            d.say("detach");
        }
        d.end();
        let start = std::time::Instant::now();
        while target.0.try_wait().unwrap().is_none() {
            if start.elapsed() > Duration::from_secs(5) {
                let state = std::fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
                panic!("it doesn't go on: {:?}", state.lines().find(|l| l.starts_with("State")));
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut out = String::new();
        std::io::Read::read_to_string(&mut target.0.stdout.take().unwrap(), &mut out).unwrap();
        assert!(out.contains("first 1 second 1"), "{out}");
    }
}

#[test]
fn signals_survive_steps() {
    for how in ["next", "step", "stepi"] {
        let mut command = debug();
        command.arg(program("signals", &[])).arg("two");
        let mut d = Live::new(command);
        d.say("break here\nrun");
        d.hear("stopped at breakpoint 1");
        let pid = d.target();
        unsafe { libc::sigqueue(pid, libc::SIGRTMIN(), libc::sigval { sival_ptr: 42 as *mut _ }) };
        d.say(&format!("{how}\n{how}\n{how}\ndelete 1\nc"));
        d.hear("value 42 sender 1");
        assert!(!d.seen.contains("SIGTRAP"), "{how}: {}", d.seen);
        d.end();
    }
}

#[test]
fn a_timer_does_not_disturb_next() {
    let mut commands = vec!["break lines", "run", "delete 1"];
    commands.extend(["next"; 5]);
    commands.push("c");
    for flags in [&["-O0"][..], &["-O0", "-fPIE", "-pie"]] {
        for _ in 0..10 {
            let out = session(&program("signals", flags), &["timer"], &commands);
            let lines: Vec<String> = stops(&out).iter().map(|s| s.replace(" signals.c:", ":")).collect();
            assert_eq!(
                lines,
                ["lines:26", "lines:27", "lines:28", "lines:29", "lines:30", "lines:31"],
                "{}",
                out.all()
            );
            out.has("exited with code 0");
        }
    }
}

#[test]
fn a_breakpoint_in_a_handler() {
    // At its very first instruction, which is where Linux reports the end of a step into a handler.
    let mut commands = vec!["break tick", "break here", "run", "c", "c"];
    commands.extend(["stepi"; 200]);
    commands.extend(["delete 1", "delete 2", "c"]);
    let out = session(&program("signals", &["-O2"]), &["timer"], &commands);
    out.lacks("SIGTRAP");
    out.has("exited with code 0");
}

/// Linux reports the end of a step over a system call in the same words as a breakpoint.
#[test]
fn steps_over_system_calls() {
    let mut commands = vec!["break write", "run", "delete 1"];
    commands.extend(["stepi"; 60]);
    commands.push("c");
    let out = session(&program("hello", &[]), &[], &commands);
    out.has("stopped at breakpoint 1");
    out.lacks("SIGTRAP");
    out.has("exited with code 3");
}

// ---- Threads ----

#[test]
fn the_first_thread_leaves() {
    let path = program("leaves", &[]);
    for _ in 0..100 {
        let mut commands = vec!["break tick", "run"];
        commands.extend(["c"; 60]);
        commands.extend(["delete 1", "c"]);
        let out = session(&path, &[], &commands);
        out.has("all done");
    }
}

#[test]
fn ctrl_c_after_the_first_thread_left() {
    let mut command = debug();
    command.arg(program("leaves", &[])).arg("long");
    let mut d = Live::new(command);
    d.say("break tick\nrun\ndelete 1\nc");
    d.hear("stopped at breakpoint 1");
    std::thread::sleep(Duration::from_millis(300));
    unsafe { libc::kill(d.id() as i32, libc::SIGINT) };
    d.hear("interrupted");
    d.say("threads\nc");
    d.hear("all done");
    d.end();
}

#[test]
fn joins_while_threads_are_born() {
    let mut target = Target(Command::new(program("spawner", &[])).spawn().unwrap());
    std::thread::sleep(Duration::from_millis(50));
    for n in 0..25 {
        let mut child = debug().args(["-p", &target.0.id().to_string()]).spawn().unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), b"threads\ndetach\n").unwrap();
        let out = finish(child);
        assert_eq!(out.code, Some(0), "join number {n}: {}", out.all());
    }
    assert!(target.0.try_wait().unwrap().is_none(), "it must have survived all of that");
}

#[test]
fn joins_without_the_first_thread() {
    let mut target =
        Command::new(program("leaves", &[])).arg("long").stdout(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let mut child = debug().args(["-p", &target.id().to_string()]).spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"break tick\nc\nbacktrace\ndelete 1\ndetach\n",
    )
    .unwrap();
    let out = finish(child);
    out.has("stopped at breakpoint 1: tick () at leaves.c:7");
    assert_eq!(target.wait().unwrap().code(), Some(0));
}

/// A thread has hit a breakpoint, but the user hears about another one first, looks at this one, and steps with it.
#[test]
fn steps_a_thread_with_waiting_news() {
    let path = program("crowd", &[]);
    for _ in 0..10 {
        let mut commands = vec!["break tick", "run", "thread 3", "stepi", "stepi", "stepi", "stepi"];
        commands.extend(["c"; 1650]);
        let out = session(&path, &[], &commands);
        out.has("hits 1600");
        // Thread 3's first hit may have been shown by `thread 3` only. All others are told exactly once.
        let told = out.lines_with("stopped at breakpoint 1").len();
        assert!((1599..=1600).contains(&told), "{told}");
        assert!(
            !out.lines_with("stopped at breakpoint 1").iter().any(|l| !l.contains("at crowd.c:13")),
            "{}",
            out.all()
        );
    }
}

// ---- Programs that become others ----

#[test]
fn addresses_do_not_survive_exec() {
    let path = program("again", &["-no-pie"]);
    let nm = Command::new("nm").arg(&path).output().unwrap();
    let nm = String::from_utf8(nm.stdout).unwrap();
    let at = u64::from_str_radix(
        nm.lines().find(|l| l.ends_with(" T where")).unwrap().split(' ').next().unwrap(),
        16,
    )
    .unwrap();
    // In the same program built differently, this address is in the middle of something else.
    let other = program("again", &["-no-pie", "-O2"]);
    {
        let out =
            session(&path, &[other.to_str().unwrap()], &[&format!("break *{:#x}", at), "run", "c", "c", "c"]);
        out.has("big 1122334455667788");
        out.has("meant a place in the old program");
        out.has("exited with code 0");
    }
}

#[test]
fn next_over_exec_keeps_breakpoints() {
    let path = program("again", &["-no-pie"]);
    // `next` runs over the exec, with a hidden breakpoint behind the call. In the new program, the user's own breakpoint is
    // at the same address, and must still be there when it comes by.
    let out = session(&path, &[], &["break again.c:13", "break again.c:15", "run", "next", "c", "c"]);
    assert_eq!(out.lines_with("stopped at breakpoint 2: main (argc=3").len(), 2, "{}", out.all());
    out.has("after 2");
}

#[test]
fn a_line_stays_in_its_file() {
    let other = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/names_b.c");
    let path = program("names_a", &[other]);
    let out = session(&path, &[], &["break names_b.c:6", "run", "break 2", "delete 1", "c", "c", "run", "c"]);
    let hits: Vec<String> = stops(&out).into_iter().filter(|s| s.contains("helper")).collect();
    assert_eq!(hits, ["helper names_b.c:2", "helper names_b.c:2"], "{}", out.all());
}

#[test]
fn a_breakpoint_on_its_own_trap() {
    let path = program("own_trap", &["-no-pie"]);
    let dump = Command::new("objdump").args(["-d", "--no-show-raw-insn"]).arg(&path).output().unwrap();
    let dump = String::from_utf8(dump.stdout).unwrap();
    let main = dump.split("<main>:").nth(1).unwrap();
    let at = main.lines().find(|l| l.contains("int3")).unwrap().trim().split(':').next().unwrap();
    let out = session(&path, &[], &[&format!("break *0x{at}"), "run", "c", "c", "c", "c"]);
    out.has("handled 2");
}

// ---- Values ----

#[test]
fn sizes_that_nobody_knows() {
    let out = session(
        &program("sizes", &[]),
        &[],
        &[
            "break stop_here",
            "run",
            "frame 1",
            "print m[1][2]",
            "print m[2][0]",
            "watch m[2][0]",
            "locals",
            "frame 2",
            "print m[1][2]",
        ],
    );
    // In `sum`, the size of a row depends on n. Then only the truth or an error is allowed.
    let errors = out.stderr.matches("error: ").count();
    assert_eq!(errors, 3, "{}", out.all());
    out.has("\n50\n");
    out.lacks("\n20\n");
    out.lacks("\n0\n");
}

#[test]
fn large_and_small_numbers() {
    let out = session(
        &program("sizes", &[]),
        &[],
        &[
            "break stop_here",
            "run",
            "frame 2",
            "print quad",
            "print tenth",
            "print huge",
            "print tiny",
            "print low",
            "print plain",
        ],
    );
    let values: Vec<&str> = out.stdout.lines().skip_while(|l| !l.starts_with("#2")).skip(3).collect();
    assert_eq!(values[0], "1.5", "{}", out.all());
    assert!(values[1].starts_with("about 0.1"), "{}", out.all());
    assert!(values[2].starts_with("about 1.148") && values[2].ends_with("e602"), "{}", out.all());
    assert!(values[3].starts_with("about 8.710") && values[3].ends_with("e-603"), "{}", out.all());
    assert!(values[4].contains("2.848") && values[4].ends_with("e-306"), "{}", out.all());
    assert_eq!(values[5], "0.5");
}

#[test]
fn one_instruction_two_variables() {
    if std::env::var_os("NO_WATCHPOINTS").is_some() {
        return eprintln!("\n!!!! NO_WATCHPOINTS is set: `watch` is NOT TESTED !!!!\n");
    }
    let out = session(
        &program("sizes", &[]),
        &[],
        &["break copy", "run", "watch pair.p", "watch pair.q", "c", "c"],
    );
    out.has("changed pair.p: 1 -> 7");
    out.has("changed pair.q: 2 -> 7");
    out.lacks("The kernel");
}

#[test]
fn printing_has_a_limit() {
    let start = std::time::Instant::now();
    let out = session(&program("sizes", &[]), &[], &["break stop_here", "run", "print grid"]);
    assert!(out.stdout.len() < 200_000, "{} bytes", out.stdout.len());
    out.has("...");
    assert!(start.elapsed() < Duration::from_secs(5));
}

/// A type with an impossible size, written by hand: random damage hardly ever makes one.
#[test]
fn impossible_sizes() {
    let folder = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("impossible");
    std::fs::create_dir_all(&folder).unwrap();
    let source = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/shop.c");
    let made = Command::new("gcc").args(["-g", "-dA", "-S", "-o", "-", source]).output().unwrap();
    let assembly = String::from_utf8(made.stdout).unwrap();
    // The size moves from the entries into the table of their forms, where any number fits. Its old byte becomes something
    // that nobody looks at, so that everything else stays in its place.
    for size in ["0x2000000000000001", "0x7fffffffffffffff", "0x1000000000"] {
        let mut out = String::new();
        let mut size_next = false;
        for line in assembly.lines() {
            if size_next && line.contains("DW_FORM_data1") {
                out += &format!("\t.uleb128 0x21\n\t.sleb128 {size}\n\t.uleb128 0x5b\n");
            }
            size_next = line.contains("(DW_AT_byte_size)");
            out += line;
            out += "\n";
        }
        let (file, path) = (folder.join("shop.s"), folder.join("shop"));
        std::fs::write(&file, out).unwrap();
        assert!(Command::new("gcc").arg("-o").arg(&path).arg(&file).status().unwrap().success());
        let out = session(
            &path,
            &[],
            &[
                "break sum",
                "run",
                "locals",
                "print *cart",
                "print cart->prices[2]",
                "print cart[3]",
                "print total",
                "watch total",
                "backtrace",
                "c",
            ],
        );
        assert!(!out.stderr.contains("panicked"), "{size}: {}", out.all());
        out.has("sum (cart=0x");
        assert!(!out.stdout.contains("[100, 250, 80"), "the sizes must really be damaged: {}", out.all());
        assert_eq!(out.code, Some(0));
    }
}

#[test]
fn odd_input() {
    let mut child = debug().arg(program("hello", &[])).spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"start\n\xff\xfe\nmemory $rsp 99999999999\nc\n",
    )
    .unwrap();
    let out = finish(child);
    out.has("exited with code 3");
    out.has("at most");
}
