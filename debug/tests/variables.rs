mod common;
use common::*;
use std::collections::HashMap;
use std::path::PathBuf;

const VARIABLES: &str = r#"
def variables(f):
    if f is None:
        return
    try:
        block = f.block()
    except RuntimeError:
        return
    while block is not None:
        for s in block:
            if s.is_variable or s.is_argument:
                try:
                    v = s.value(f)
                    text = "<gone>" if v.is_optimized_out else v.format_string()
                except gdb.error as e:
                    text = "<gone>"
                say("VAR", s.name, "=", text)
        if block.function:
            break
        block = block.superblock
"#;

fn types(flags: &[&str]) -> PathBuf {
    let other = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/types_other.c");
    program("types", &[flags, &[other]].concat())
}

/// Makes both ways of writing a value comparable, and compares.
fn same(ours: &str, theirs: &str) -> bool {
    // GDB puts the type in front of a function pointer, and uses the same brackets for structs and arrays.
    let theirs = if theirs.starts_with('(') && theirs.contains("(*)") {
        theirs.split_once(") 0x").map_or(theirs.into(), |(_, r)| format!("0x{r}"))
    } else {
        theirs.to_string()
    };
    let words = |text: &str| -> Vec<String> {
        let mut words = vec![String::new()];
        let mut quoted = false;
        let mut before = ' ';
        for c in text.chars() {
            if c == '"' && before != '\\' {
                quoted = !quoted;
            }
            before = c;
            match c {
                '[' | '{' if !quoted => words.push("{".into()),
                ']' | '}' if !quoted => words.push("}".into()),
                ' ' | ',' | '=' if !quoted => {}
                _ => {
                    words.last_mut().unwrap().push(c);
                    continue;
                }
            }
            words.push(String::new());
        }
        words.retain(|w| !w.is_empty());
        words
    };
    let equal = |a: &String, b: &String| {
        // 0.1 and 0.10000000000000001 are the same number.
        let number = |s: &String| {
            s.contains(['.', 'e'])
                .then(|| s.parse::<f64>().ok())
                .flatten()
                .or(s.parse::<i64>().ok().map(|n| n as f64))
        };
        let stack = |s: &String| s.starts_with("0x7ffffff");
        a == b
            || (stack(a) && stack(b))
            || matches!((number(a), number(b)), (Some(x), Some(y)) if (a.contains(['.', 'e']) || b.contains(['.', 'e'])) && (x == y || x as f32 == y as f32))
    };
    let (a, b) = (words(ours), words(&theirs));
    a.len() == b.len() && a.iter().zip(&b).all(|(x, y)| equal(x, y))
}

fn pairs(lines: impl Iterator<Item = String>) -> Vec<(String, String)> {
    lines.filter_map(|l| l.split_once(" = ").map(|(n, v)| (n.to_string(), v.to_string()))).collect()
}

#[test]
fn every_type() {
    for flags in [&["-O0"][..], &["-O0", "-fPIE", "-pie"], &["-O0", "-gdwarf-4"]] {
        let path = types(flags);
        let script = format!(
            "{VARIABLES}\ngdb.execute('break stop_here', to_string=True)\ngo('run')\nvariables(gdb.newest_frame().older())\n"
        );
        let theirs =
            pairs(gdb(&path, &[], &script).lines().filter_map(|l| l.strip_prefix("VAR ")).map(String::from));
        assert!(theirs.len() > 35, "{theirs:?}");
        let out = session_like_gdb(&path, &["break stop_here", "run", "frame 1", "locals"]);
        let ours: HashMap<String, String> =
            pairs(out.stdout.lines().skip_while(|l| !l.starts_with("#1")).map(String::from))
                .into_iter()
                .collect();
        for (name, theirs) in &theirs {
            let Some(ours) = ours.get(name) else { panic!("{name} is missing\n{}", out.all()) };
            assert!(same(ours, theirs), "{name}: {ours} but GDB says {theirs}");
        }
    }
}

#[test]
fn selects() {
    let commands = [
        "break stop_here",
        "run",
        "frame 1",
        "print all.next->name",
        "print *all.next",
        "print all.inner_a",
        "print matrix[1][2]",
        "print *to_int",
        "print to_int[2]",
        "print **twice",
        "print points[1].y",
        "print *hidden",
        "print hidden->word",
        "print last.wide",
        "print global",
        "print file_only",
        "print elsewhere",
        "print all.weights[0]",
        "print n.bytes[3]",
    ];
    let out = session(&types(&[]), &[], &commands);
    for text in [
        "\"last\"\n",
        "\n{corner = {x = 0, y = 0}, name = 0x",
        "\n66\n",
        "\n6\n",
        "\n4\n6\n4\n-2\n",
        "\n{inside = 12, word = 0x",
        "\"visible\"\n",
        "\n549755813888\n",
        "\n42\n-7\n13\n",
        "\n0\n63 '?'\n",
    ] {
        out.has(text);
    }
    assert_eq!(out.stderr, "");
}

#[test]
fn says_what_is_wrong() {
    let commands = [
        "break stop_here",
        "run",
        "frame 1",
        "print nobody",
        "print all.nothing",
        "print i.x",
        "print i[0]",
        "print matrix[7]",
        "print *none",
        "print all.next.name",
        "print *anything",
        "print all + 1",
        "print",
        "print last.next->name",
        "print all.next->next->next",
    ];
    let out = session(&types(&[]), &[], &commands);
    assert_eq!(out.stderr.matches("error: ").count(), 12, "{}", out.all());
    for text in [
        "no variable \"nobody\"",
        "no field \"nothing\"",
        "there are 2 elements",
        "null pointer",
        "use ->name",
        "not calculate",
    ] {
        out.has(text);
    }
}

#[test]
fn inner_blocks_hide_outer_ones() {
    let out = session(
        &types(&[]),
        &[],
        &["break stop_here", "run", "c", "frame 1", "print i", "print only_inside", "frame 0", "print i"],
    );
    out.has("\n5\n6\n");
    out.has("no variable \"i\"");
}

#[test]
fn arguments_everywhere() {
    let out = session(&program("shop", &[]), &[], &["break discount", "run", "backtrace"]);
    out.has("breakpoint 1: discount (price=100) at shop.c:13");
    out.has("price=100) at shop.c:20");
}

/// At every line of optimised code, a value is right, or we say that we don't know it.
#[test]
fn against_gdb_optimized() {
    for flags in [&["-O2"][..], &["-O2", "-gdwarf-4"], &["-O1"], &["-Og"]] {
        let path = program("optimized", flags);
        // Both step through the same addresses, and look at every variable of the first two frames.
        let script = format!(
            "{VARIABLES}\nfor f in ('average', 'split', 'hash'):\n    gdb.execute('break ' + f, to_string=True)\nalive = go('run')\nwhile alive:\n    for i in range(60):\n        say('STOP', hex(gdb.newest_frame().pc()))\n        variables(gdb.newest_frame())\n        say('CALLER')\n        variables(gdb.newest_frame().older())\n        go('stepi')\n    alive = go('continue')\n"
        );
        let text = gdb(&path, &[], &script);
        let mut commands = vec!["break average", "break split", "break hash", "run"];
        for _ in 0..text.matches("STOP").count() / 60 {
            for _ in 0..60 {
                commands.extend(["memory $rip 1", "locals", "frame 1", "locals", "stepi"]);
            }
            commands.push("continue");
        }
        let out = session_like_gdb(&path, &commands);

        let theirs: Vec<Vec<(String, String)>> = text
            .split("STOP")
            .skip(1)
            .flat_map(|s| s.split("CALLER"))
            .map(|s| pairs(s.lines().filter_map(|l| l.strip_prefix("VAR ")).map(String::from)))
            .collect();
        // Ours: from the dump of one byte to `#1`, and from there to the stop of `stepi`.
        let ours: Vec<Vec<(String, String)>> = out
            .stdout
            .split("\n0x")
            .skip(1)
            .flat_map(|s| {
                let (first, second) = s.split_once("\n#1").unwrap_or((s, ""));
                [first, second.split("\nthread ").next().unwrap_or("")].map(|p| {
                    pairs(
                        p.lines()
                            .skip(1)
                            .filter(|l| !l.starts_with("->") && !l.starts_with("   "))
                            .map(String::from),
                    )
                })
            })
            .collect();
        assert_eq!(ours.len(), theirs.len(), "{}", out.all());
        let (mut known, mut all, mut wrong) = (0, 0, Vec::new());
        for (n, (ours, theirs)) in ours.iter().zip(&theirs).enumerate() {
            for (name, theirs) in theirs {
                let Some((_, ours)) = ours.iter().find(|(o, _)| o == name) else {
                    wrong.push(format!("{n}: {name} is missing, GDB: {theirs}"));
                    continue;
                };
                if theirs == "<gone>" {
                    if !ours.contains("<optimized out>") {
                        wrong.push(format!("{n}: {name} = {ours}, but GDB doesn't know it"));
                    }
                    continue;
                }
                all += 1;
                if ours.contains("<optimized out>")
                    || theirs.contains("<optimized out>")
                    || theirs.contains("synthetic")
                {
                    known +=
                        (theirs.contains("<optimized out>") && ours.contains("<optimized out>")) as usize;
                } else if same(ours, theirs) {
                    known += 1;
                } else {
                    wrong.push(format!("{n}: {name} = {ours}, GDB: {theirs}"));
                }
            }
        }
        println!("{flags:?}: {known} of {all} known");
        assert!(
            wrong.is_empty(),
            "{flags:?}: {} wrong\n{}",
            wrong.len(),
            wrong[..wrong.len().min(40)].join("\n")
        );
        assert!(all > 300 && known * 100 >= all * 80, "only {known} of {all}");
    }
}
