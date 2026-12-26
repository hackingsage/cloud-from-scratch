mod common;
use common::*;

/// Function and line of each stop until `main` is left.
fn trail(out: &Output) -> Vec<String> {
    stops(out).iter().map(|s| s.replace("steps.c", "").replace(" :", ":")).collect()
}

#[test]
fn against_gdb() {
    for flags in [&["-O0"][..], &["-O0", "-fPIE", "-pie"]] {
        let path = program("steps", flags);
        for how in ["step", "next"] {
            let script = format!(
                "gdb.execute('break main', to_string=True)\ngo('run')\nalive = True\nwhile alive and gdb.selected_frame().find_sal().line:\n    say(place(gdb.selected_frame()))\n    alive = go('{how}')\n"
            );
            let theirs: Vec<String> = gdb(&path, &[], &script)
                .lines()
                .map(|l| l.replace("steps.c", "").replace(" :", ":"))
                .collect();
            assert!(theirs.len() > 10);
            let mut commands = vec!["break main", "run", "delete 1"];
            commands.extend(vec![how; theirs.len()]);
            commands.push("c");
            let out = session(&path, &[], &commands);
            assert_eq!(trail(&out), theirs, "{how}\n{}", out.all());
            out.has("exited with code 0");
        }
    }
}

#[test]
fn next_in_recursion() {
    // From the outermost call: `next` runs over the inner ones, which come by the same address.
    let out = session(
        &program("steps", &[]),
        &[],
        &["break steps.c:13", "run", "delete 1", "print n", "next", "print n", "print below"],
    );
    out.has("\n2\n");
    assert_eq!(trail(&out), ["recursive:13", "recursive:14"], "{}", out.all());
    out.has("\n2\n2\n");
}

#[test]
fn breakpoint_inside_next() {
    let out = session(
        &program("steps", &[]),
        &[],
        &["break main", "break leaf", "run", "next", "backtrace", "delete 2", "finish"],
    );
    out.has("stopped at breakpoint 2: leaf (n=3)");
    out.has("#1  two_calls (a=3) at steps.c:21");
    assert_eq!(trail(&out).last().unwrap(), "two_calls:21", "{}", out.all());
}

#[test]
fn finish_from_three_deep() {
    let out = session(
        &program("steps", &[]),
        &[],
        &["break steps.c:12", "run", "backtrace", "frame 1", "finish", "print n"],
    );
    out.has("#2  recursive (n=2)");
    // Frame 1 was chosen, so the one with n = 1 returns, and we're in the one with n = 2.
    out.has("\n2\n");
}

#[test]
fn step_out_of_main() {
    let out = session(
        &program("steps", &[]),
        &[],
        &["break steps.c:40", "run", "next", "next", "next", "next", "c", "c"],
    );
    out.has("in /");
    out.has("exited with code 0");
}

#[test]
fn next_over_longjmp() {
    let out = session(&program("jumps", &[]), &[], &["break jumps.c:13", "run", "next", "c"]);
    out.has("landed");
    out.lacks("never");
    out.has("exited with code 0");
}

#[test]
fn optimized_ends() {
    for name in ["steps", "optimized"] {
        for how in ["step", "next"] {
            let mut commands = vec!["break main", "run"];
            commands.extend(vec![how; 400]);
            let out = session(&program(name, &["-O2"]), &[], &commands);
            out.has("exited with code 0");
        }
    }
}

#[test]
fn a_crash_ends_a_step() {
    let out = session(&program("crash", &[]), &[], &["break main", "run", "next", "next"]);
    out.has("got SIGSEGV at 0x8: main () at crash.c:2");
    out.has("killed by SIGSEGV");
}
