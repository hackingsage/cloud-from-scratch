// Programs that nobody planned for. The answer may be "I don't know", but never a panic, and never a wrong line.
mod common;
use common::*;
use debug::image::Image;
use std::path::Path;
use std::time::{Duration, Instant};

/// Asks for everything that a file can tell without running.
fn ask_everything(image: &Image) -> usize {
    let mut answers = 0;
    for (file, line) in image.lines.all_lines().into_iter().take(3000) {
        answers += image.lines.file(file).is_some() as usize;
        let name = image.lines.file(file).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        if answers < 60 {
            answers += image.lines.addresses_of(&name, line).is_some() as usize;
        }
    }
    let addresses: Vec<u64> = image
        .lines
        .functions
        .iter()
        .take(200)
        .flat_map(|f| f.ranges.clone())
        .flat_map(|(low, high)| [low, low.wrapping_add(5), high.wrapping_sub(1), high])
        .collect();
    for &a in &addresses {
        answers += image.lines.line_at(a).is_some() as usize
            + image.lines.functions_at(a).len()
            + image.symbol_at(a).is_some() as usize;
    }
    let names = image.names();
    answers + names.structs.len() + names.variables.len()
}

/// Small and always the same, so a failure can be repeated.
fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

#[test]
fn damaged_files() {
    use object::{Object, ObjectSection};
    let flags: [&[&str]; 3] = [&["-O0"], &["-O2"], &["-O1", "-gdwarf-4"]];
    let (mut useful, mut lightly) = (0, 0);
    for (n, flags) in flags.iter().enumerate() {
        let good = std::fs::read(program(
            "types",
            &[*flags, &[concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/types_other.c")]].concat(),
        ))
        .unwrap();
        let sections: Vec<(u64, u64)> = object::File::parse(&*good)
            .unwrap()
            .sections()
            .filter(|s| {
                s.name()
                    .is_ok_and(|n| n.starts_with(".debug") || n.starts_with(".eh_frame") || n == ".symtab")
            })
            .filter_map(|s| s.file_range())
            .collect();
        assert!(sections.len() > 5);
        for seed in 1..=700u64 {
            let mut state = seed * 7919 + n as u64;
            let mut bytes = good.clone();
            let places = if seed % 3 == 0 { 1 } else { 1 + random(&mut state) % 20 };
            for _ in 0..places {
                let (start, len) = sections[random(&mut state) as usize % sections.len()];
                bytes[(start + random(&mut state) % len.max(1)) as usize] = random(&mut state) as u8;
            }
            let light = places == 1 && seed % 10 > 1;
            if seed % 10 == 0 {
                bytes.truncate(random(&mut state) as usize % good.len()); // cut off
            }
            if seed % 10 == 1 {
                let at = random(&mut state) as usize % 1024;
                bytes[at] = random(&mut state) as u8; // the file's own head
            }
            let start = Instant::now();
            let result = std::panic::catch_unwind(|| Image::from_bytes(&bytes).map(|i| ask_everything(&i)));
            let Ok(answer) = result else { panic!("panic with flags {flags:?}, seed {seed}") };
            assert!(start.elapsed() < Duration::from_secs(5), "seed {seed} took {:?}", start.elapsed());
            lightly += light as usize;
            useful += (light && answer.is_ok_and(|a| a > 100)) as usize;
        }
    }
    println!("{useful} of {lightly} files with one damaged byte still have most of their information");
    assert!(
        useful * 10 > lightly * 8,
        "a single damaged byte must not hide everything: {useful} of {lightly}"
    );
}

/// Runs programs whose debug information is damaged, with all commands. The code itself is intact.
#[test]
fn damaged_and_running() {
    use object::{Object, ObjectSection};
    let path = program("shop", &["-O1"]);
    let good = std::fs::read(&path).unwrap();
    let sections: Vec<(u64, u64)> = object::File::parse(&*good)
        .unwrap()
        .sections()
        .filter(|s| s.name().is_ok_and(|n| n.starts_with(".debug") || n == ".eh_frame"))
        .filter_map(|s| s.file_range())
        .collect();
    for seed in 1..=150u64 {
        let mut state = seed * 104729;
        let mut bytes = good.clone();
        for _ in 0..1 + random(&mut state) % 40 {
            let (start, len) = sections[random(&mut state) as usize % sections.len()];
            bytes[(start + random(&mut state) % len.max(1)) as usize] = random(&mut state) as u8;
        }
        let damaged = path.with_extension(format!("damaged{seed}"));
        std::fs::write(&damaged, &bytes).unwrap();
        std::fs::set_permissions(&damaged, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let out = session(
            &damaged,
            &[],
            &[
                "break sum",
                "run",
                "backtrace",
                "locals",
                "print *cart",
                "print total",
                "next",
                "step",
                "finish",
                "frame 1",
                "locals",
                "c",
                "c",
            ],
        );
        std::fs::remove_file(&damaged).unwrap();
        assert!(!out.stderr.contains("panicked"), "seed {seed}\n{}", out.all());
        assert_eq!(out.code, Some(0), "seed {seed}\n{}", out.all());
    }
}

#[test]
fn not_a_program() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR"));
    let script = folder.join("script.sh");
    std::fs::write(&script, "#!/bin/sh\necho hi\n").unwrap();
    let empty = folder.join("empty");
    std::fs::write(&empty, "").unwrap();
    for path in [&script, &empty, &folder.to_path_buf()] {
        let out = session(path, &[], &["break main", "run", "locals"]);
        out.has("error: ");
        assert!(!out.stderr.contains("panicked"), "{}", out.all());
    }
}

#[test]
fn compiled_again_while_it_runs() {
    // The file under this name is another program by the time that we look.
    let path = program("loop", &["-O0", "-DFIRST"]);
    let copy = path.with_extension("copy");
    std::fs::copy(&path, &copy).unwrap();
    let mut target =
        std::process::Command::new(&copy).arg("wait").stdout(std::process::Stdio::null()).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(100));
    std::fs::remove_file(&copy).unwrap();
    std::fs::copy(program("shop", &[]), &copy).unwrap();
    let mut child = debug().args(["-p", &target.id().to_string()]).spawn().unwrap();
    std::io::Write::write_all(
        &mut child.stdin.take().unwrap(),
        b"break add\nc\nbacktrace\ndelete 1\ndetach\n",
    )
    .unwrap();
    let out = finish(child);
    out.has("add (n=1) at loop.c:6");
    out.has("#1  main (argc=2");
    out.lacks("shop.c");
    assert_eq!(target.wait().unwrap().code(), Some(0));
}

#[test]
fn source_is_newer() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("newer");
    std::fs::create_dir_all(&folder).unwrap();
    let source = folder.join("fresh.c");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/shop.c"), &source).unwrap();
    let path = folder.join("fresh");
    assert!(
        std::process::Command::new("gcc")
            .args(["-g", "-o"])
            .arg(&path)
            .arg(&source)
            .status()
            .unwrap()
            .success()
    );
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(&source, "// something else\n").unwrap();
    let out = session(&path, &[], &["break main", "run", "next"]);
    assert_eq!(out.lines_with("was changed after the program was built").len(), 1, "{}", out.all());
}

#[test]
fn thirty_two_bits() {
    let path = program("loop", &[]);
    let mut bytes = std::fs::read(path).unwrap();
    bytes[4] = 1; // ELFCLASS32
    assert!(Image::from_bytes(&bytes).is_err());
}
