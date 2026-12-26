use debug::command::Session;
use debug::debugger::Debugger;
use debug::process::{catch_ctrl_c, forget_ctrl_c};
use std::ffi::OsString;
use std::io::{BufRead, IsTerminal, Write};
use std::process::ExitCode;

const USAGE: &str = "usage: debug [-e NAME=VALUE]... PROGRAM [ARGUMENTS]...\n       debug -p PID";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1).peekable();
    let mut env: Vec<(OsString, OsString)> = Vec::new();
    let mut pid = None;
    while let Some(option) = args.next_if(|a| a.to_str().is_some_and(|a| a.starts_with('-'))) {
        match (option.to_str(), args.next().and_then(|a| a.into_string().ok())) {
            (Some("-e"), Some(pair)) if pair.contains('=') => {
                let (name, value) = pair.split_once('=').unwrap_or_default();
                env.push((name.into(), value.into()));
            }
            (Some("-p"), Some(text)) if text.parse::<i32>().is_ok_and(|p| p > 0) => pid = text.parse().ok(),
            _ => return usage(),
        }
    }
    let terminal = std::io::stdin().is_terminal();
    let debugger = match (pid, args.next()) {
        (Some(pid), None) => match Debugger::join(pid) {
            Ok(d) => d,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::FAILURE;
            }
        },
        // If commands come from a pipe, the program must not read them.
        (None, Some(program)) => Debugger::new(program.into(), args.collect(), env, !terminal),
        _ => return usage(),
    };

    catch_ctrl_c();
    let mut session = Session::new(debugger);
    session.greet();
    let mut line = Vec::new();
    loop {
        if terminal {
            print!("> ");
            let _ = std::io::stdout().flush();
        }
        line.clear();
        match std::io::stdin().lock().read_until(b'\n', &mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        forget_ctrl_c();
        match session.execute(String::from_utf8_lossy(&line).trim()) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => eprintln!("error: {e}"),
        }
    }
    ExitCode::SUCCESS // the session is dropped here, and lets the program go or ends it
}
