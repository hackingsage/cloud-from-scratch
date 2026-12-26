mod common;
use common::*;
use std::path::PathBuf;

fn deep(flags: &[&str]) -> PathBuf {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let files = ["deep_middle.c", "deep_bottom.c"].map(|f| folder.join(f).to_str().unwrap().to_string());
    program("deep", &[flags, &[&files[0], &files[1]]].concat())
}

/// GDB's frames at each stop, one line for each stop.
const FRAMES: &str = r#"
def frames():
    f, all = gdb.newest_frame(), []
    while f is not None:
        all.append("<signal>" if f.type() == gdb.SIGTRAMP_FRAME else place(f) if f.find_sal().line else "?")
        f = f.older()
    return " < ".join(all)
"#;

/// The same from our output: each `backtrace` begins with #0.
fn frames(out: &Output) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    for line in out.stdout.lines().filter(|l| l.starts_with('#')) {
        let (number, text) = line.split_once(' ').unwrap();
        let text = text.trim_start();
        let frame = match text.rsplit_once(" at ") {
            Some((function, at)) => format!("{} {at}", function.split(" (").next().unwrap()),
            None if text.starts_with("<signal") => "<signal>".into(),
            None => "?".into(),
        };
        match (number, all.last_mut()) {
            ("#0", _) | (_, None) => all.push(frame),
            (_, Some(last)) => *last += &format!(" < {frame}"),
        }
    }
    all
}

fn compare(path: &PathBuf, places: &[&str]) {
    let script = format!(
        "{FRAMES}\nfor p in {places:?}:\n    gdb.execute('break ' + p, to_string=True)\ngdb.execute('handle SIGUSR1 nostop noprint pass', to_string=True)\nalive = go('run')\nwhile alive:\n    say(frames())\n    alive = go('continue')\n"
    );
    let theirs: Vec<String> = gdb(path, &[], &script).lines().map(String::from).collect();
    assert!(!theirs.is_empty());
    let mut commands: Vec<String> = places.iter().map(|p| format!("break {p}")).collect();
    commands.extend(["run".into(), "backtrace".into()]);
    for _ in 1..theirs.len() {
        commands.extend(["continue".into(), "backtrace".into()]);
    }
    let out = session(path, &[], &commands.iter().map(|c| c.as_str()).collect::<Vec<_>>());
    for (ours, theirs) in frames(&out).iter().zip(&theirs) {
        assert_eq!(ours, theirs, "{places:?} in {path:?}\n{}", out.all());
    }
    assert_eq!(frames(&out).len(), theirs.len(), "{}", out.all());
}

#[test]
fn against_gdb() {
    for flags in [&["-O0"][..], &["-O2"], &["-O2", "-fPIE", "-pie"]] {
        compare(&deep(flags), &["bottom", "middle", "recursive"]);
        compare(&program("inline", flags), &["twice", "four_times", "work"]);
        compare(&program("shop", flags), &["discount", "sum"]);
    }
    // By line, because GDB stops at the first instruction of such functions, before they've stored their arguments.
    compare(&deep(&["-O0", "-fomit-frame-pointer"]), &["deep_bottom.c:4", "deep_middle.c:4", "deep.c:18"]);
}

#[test]
fn through_libc() {
    compare(&deep(&["-O0"]), &["compare"]);
    compare(&deep(&["-O2"]), &["compare"]);
}

#[test]
fn through_a_signal() {
    compare(&deep(&["-O0"]), &["handler"]);
    compare(&deep(&["-O2"]), &["handler"]);
}

/// In the middle of a function's first and last instructions, frame pointers are wrong.
#[test]
fn at_every_instruction() {
    for flags in [&["-O0"][..], &["-O2"]] {
        let path = deep(flags);
        let script = format!(
            "{FRAMES}\ngdb.execute('break middle', to_string=True)\ngo('run')\ngdb.execute('delete')\nfor i in range(150):\n    say(frames())\n    go('stepi')\n"
        );
        let theirs: Vec<String> = gdb(&path, &[], &script).lines().map(String::from).collect();
        let mut commands = vec!["break middle", "run", "delete 1"];
        for _ in 0..150 {
            commands.extend(["backtrace", "stepi"]);
        }
        let out = session(&path, &[], &commands);
        let ours = frames(&out);
        assert_eq!(ours.len(), 150);
        for (i, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            assert_eq!(ours, theirs, "after {i} instructions, {flags:?}");
        }
    }
}

#[test]
fn damaged_stack() {
    let out = session(&deep(&["-O0"]), &[], &["break deep.c:36", "run", "backtrace", "c"]);
    out.has("#0  smash (n=1) at deep.c:36");
    out.has("0x1234 doesn't belong to any file");
    out.has("exited with code 0"); // it repairs itself
}

#[test]
fn selects_frames() {
    let out = session(&deep(&["-O0"]), &[], &["break bottom", "run", "frame 1", "frame 7", "frame 99"]);
    out.has("#1  middle (n=0, next=");
    out.has("->    4      int result = next(room[5]);");
    out.has("error: ");
}

#[test]
fn called_a_bad_pointer() {
    let out = session(&program("nowhere", &[]), &[], &["run", "backtrace"]);
    out.has("got SIGSEGV at 0x0");
    out.has("#1  call_it (f=0x0) at nowhere.c:4");
    out.has("#2  main () at nowhere.c:9");
}
