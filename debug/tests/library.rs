// Uses the debugger as a library. Only one test may be in this file: it waits for all children of the process, and would
// steal those of other tests.
mod common;
use common::*;
use debug::debugger::{Debugger, Stop};
use debug::place::Place;

/// A function may overwrite these in a call, so nobody can know what a caller had in them.
#[test]
fn lost_registers_are_unknown() {
    let folder = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/programs/");
    let path =
        program("deep", &["-O2", &format!("{folder}deep_middle.c"), &format!("{folder}deep_bottom.c")]);
    let mut d = Debugger::new(path, Vec::new(), Vec::new(), true);
    d.add_point(Place::parse("bottom").unwrap()).unwrap();
    d.start().unwrap();
    assert_eq!(d.go().unwrap(), Stop::Breakpoint(vec![1]));
    let (views, _) = d.views(d.current).unwrap();
    let frames: Vec<_> = views.iter().map(|v| &v.frame).collect();
    assert!(frames[0].registers.iter().all(|r| r.is_some()), "the newest frame has all of them");
    let caller = frames.iter().find(|f| f.caller).unwrap();
    // In the order of DWARF: rax rdx rcx rbx rsi rdi rbp rsp r8 to r15 rip
    for (n, register) in caller.registers.iter().enumerate() {
        let kept = [3, 6, 7, 12, 13, 14, 15, 16].contains(&n);
        assert_eq!(register.is_some(), kept, "register {n}");
    }
}
