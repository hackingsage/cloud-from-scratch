mod common;
use common::*;
use std::path::Path;

const BUILDS: [&[&str]; 4] =
    [&["-O0", "-no-pie"], &["-O0", "-fPIE", "-pie"], &["-O2", "-no-pie"], &["-O2", "-fPIE", "-pie"]];

/// Sets all these breakpoints in both debuggers, lets the program run to its end, and compares every stop.
fn compare(path: &Path, places: &[String]) {
    let script = format!(
        "for p in {places:?}:\n    gdb.execute('break ' + p, to_string=True)\nalive = go('run')\nwhile alive:\n    say(place(gdb.selected_frame()))\n    alive = go('continue')\n"
    );
    let theirs: Vec<String> = gdb(path, &[], &script).lines().map(String::from).collect();
    assert!(!theirs.is_empty(), "GDB never stops at {places:?} in {path:?}");
    let mut commands: Vec<String> = places.iter().map(|p| format!("break {p}")).collect();
    commands.push("run".into());
    commands.extend(vec!["continue".into(); theirs.len()]);
    let out = session(path, &[], &commands.iter().map(|c| c.as_str()).collect::<Vec<_>>());
    assert_eq!(stops(&out), theirs, "places {places:?}\n{}", out.all());
    out.has("exited with code 0");
}

#[test]
fn functions_against_gdb() {
    for flags in BUILDS {
        compare(&program("shop", flags), &["main", "add_item", "discount", "sum"].map(String::from));
        compare(&program("loop", flags), &["main", "add"].map(String::from));
        compare(&program("inline", flags), &["main", "work", "four_times", "twice"].map(String::from));
    }
}

#[test]
fn every_line_against_gdb() {
    for flags in [&BUILDS[0], &BUILDS[1]] {
        for (name, last) in [("shop", 46), ("inline", 25)] {
            let path = program(name, flags);
            // One at a time: if one is wrong, we want to know which.
            for line in 1..=last {
                let source = std::fs::read_to_string(
                    Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/programs/{name}.c")),
                )
                .unwrap();
                let text = source.lines().nth(line - 1).unwrap_or("").trim();
                if text.is_empty()
                    || text.starts_with('#')
                    || text.starts_with("//")
                    || text.starts_with("static inline")
                    || !text.starts_with(|c: char| c.is_ascii_alphabetic())
                {
                    continue; // both move on from here, but the message matters, and that has its own test
                }
                if ["struct", "static int total", "volatile", "int prices", "char *owner", "int count"]
                    .iter()
                    .any(|s| text.starts_with(s))
                    && !text.contains('(')
                {
                    continue;
                }
                compare(&path, &[format!("{name}.c:{line}")]);
            }
        }
    }
}

#[test]
fn moved_to_next_line() {
    let out = session(
        &program("shop", &[]),
        &[],
        &["break shop.c:28", "break 28", "break shop.c:999", "break nowhere.c:1", "run"],
    );
    out.has("breakpoint 1 at shop.c:29, because line 28 has no code");
    out.has("breakpoint 3: shop.c:999 isn't in the program itself");
    out.has("breakpoint 4: there's no nowhere.c:1 with code");
    out.has(") at shop.c:29");
}

#[test]
fn same_name_twice() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/programs");
    let path = program("names_a", &[folder.join("names_b.c").to_str().unwrap()]);
    let out = session(&path, &[], &["break helper", "run", "c", "c"]);
    out.has("and 1 place more");
    assert_eq!(stops(&out), ["helper names_b.c:2", "helper names_a.c:5"], "{}", out.all());
    let out = session(&path, &[], &["break names_b.c:2", "run", "c"]);
    assert_eq!(stops(&out), ["helper names_b.c:2"], "{}", out.all());
}

#[test]
fn shows_the_source() {
    let out = session(&program("shop", &[]), &[], &["break add_item", "run"]);
    out.has("     18  void add_item(struct cart *cart, int price) {\n->   19      cart->prices[cart->count++] = price;");
}

#[test]
fn in_a_library() {
    // Any library does. This one is always there, and has no debug information.
    let out = session(&program("shop", &[]), &[], &["break puts", "break calloc", "run", "c"]);
    out.has("isn't in the program itself");
    assert_eq!(out.lines_with("stopped at breakpoint 2: ").len(), 1, "{}", out.all());
    out.has(" in /"); // the library's path
}

#[test]
fn no_debug_information() {
    let path = program("loop", &["-g0"]);
    let out = session(&path, &[], &["break add", "run", "break loop.c:7"]);
    out.has("breakpoint 1 at add+0x0 in ");
    out.has("stopped at breakpoint 1: add+0x0 in ");
    out.has("error: ");
    let bare = program("loop", &["-g0", "-s"]);
    let out = session(&bare, &[], &["break add", "run"]);
    out.has("sum 15");
}
