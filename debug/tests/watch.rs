mod common;
use common::*;
use std::path::PathBuf;
use std::process::Command;

/// Some virtual machines don't have the processor's debug registers.
fn available() -> bool {
    let off = std::env::var_os("NO_WATCHPOINTS").is_some();
    if off {
        eprintln!("\n!!!! NO_WATCHPOINTS is set: `watch` is NOT TESTED !!!!\n");
    }
    !off
}

fn our_allocator() -> PathBuf {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("alloc");
    let library = out.join("liballoc.so");
    let alloc = concat!(env!("CARGO_MANIFEST_DIR"), "/../alloc");
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let made = Command::new("make")
            .args(["-C", alloc])
            .arg(format!("OUT={}", out.display()))
            .arg(&library)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
    });
    library
}

#[test]
fn names_the_line() {
    if !available() {
        return;
    }
    let out = session(
        &program("watched", &[]),
        &[],
        &[
            "break marker",
            "run",
            "delete 1",
            "watch all.c",
            "watch all.s",
            "watch all.i",
            "watch all.l",
            "c",
            "c",
            "c",
            "c",
            "c",
            "c",
        ],
    );
    out.has("thread 1 changed all.c: 0 '\\000' -> 120 'x'\n  main (argc=1, argv=");
    for text in [
        ") at watched.c:39",
        "all.s: 0 -> -2",
        ") at watched.c:40",
        "all.i: 0 -> 3",
        ") at watched.c:41",
        "all.l: 0 -> 4",
        ") at watched.c:42",
        "all.l: 4 -> 5",
        ") at watched.c:44",
    ] {
        out.has(text);
    }
    out.lacks("all.l: 4 -> 4"); // written again, but not changed
    out.has("exited with code 0");
}

#[test]
fn in_another_thread() {
    if !available() {
        return;
    }
    let out =
        session(&program("watched", &[]), &["thread"], &["break marker", "run", "watch all.i", "c", "c"]);
    out.has("thread 2 changed all.i: 0 -> 77");
    out.has("writer (unused=0x0) at watched.c:12");
}

#[test]
fn refuses_what_it_cannot_do() {
    if !available() {
        return;
    }
    let commands = [
        "watch all.i",
        "break marker",
        "run",
        "watch all",
        "watch many",
        "watch many[0]",
        "watch many[1]",
        "watch many[2]",
        "watch many[3]",
        "watch many[4]",
        "watch nobody",
        "delete 2",
        "watch many[4]",
        "breakpoints",
        "c",
    ];
    let out = session(&program("watched", &[]), &[], &commands);
    out.has("isn't running");
    out.has("1, 2, 4 or 8 bytes");
    out.has("four places");
    assert_eq!(out.stderr.matches("error: ").count(), 5, "{}", out.all());
    out.has("exited with code 0");
}

#[test]
fn local_is_dropped() {
    if !available() {
        return;
    }
    let out = session(
        &program("watched", &[]),
        &[],
        &["break watched.c:18", "run", "delete 1", "watch mine", "c", "c", "breakpoints", "c"],
    );
    out.has("changed mine: 1 -> 6");
    out.has("mine is gone");
    out.lacks("6 -> "); // the next call uses the same memory, and that's another variable
    out.has("exited with code 0");
}

#[test]
fn written_by_the_kernel() {
    if !available() {
        return;
    }
    let out =
        session(&program("watched", &[]), &["kernel"], &["break marker", "run", "watch buffer", "c", "c"]);
    out.has("buffer changed from \"\" to \"kernel\"");
    out.has("The kernel can do that");
}

#[test]
fn hunts_an_overflow() {
    if !available() {
        return;
    }
    let preload = format!("LD_PRELOAD={}", our_allocator().display());
    let out = session_with(
        &["-e", &preload],
        &program("overflow", &[]),
        &[],
        &["break add_item", "run", "print *cart", "watch cart->owner", "delete 1", "c", "backtrace", "c"],
    );
    out.has("{prices = [0, 0, 0, 0], owner = 0x");
    out.has("changed cart->owner: 0x");
    out.has("  add_item (cart=0x");
    out.has("price=250) at overflow.c:11");
    out.has("->   11      cart->prices[cart->count++] = price;");
}

#[test]
fn hunts_a_use_after_free() {
    if !available() {
        return;
    }
    let preload = format!("LD_PRELOAD={}", our_allocator().display());
    let out = session_with(
        &["-e", &preload],
        &program("after_free", &[]),
        &[],
        &["break end", "run", "watch s->user", "c", "backtrace", "c", "c"],
    );
    // First our own allocator writes its list into the free block. That's allowed.
    out.has("  free_local (");
    out.has("at alloc.c:");
    // And then somebody who shouldn't.
    out.has("-> 7");
    out.has("  statistics () at after_free.c:16");
    // What happens if nobody notices: a crash in an innocent place, much later.
    out.has("got SIGSEGV at 0x7: alloc_small (");
}
