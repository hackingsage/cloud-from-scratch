//! steps PROGRAM COUNT: how long does one single step take?
use debug::process::Process;
use std::path::Path;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(program), Some(count)) = (args.next(), args.next().and_then(|c| c.parse::<u32>().ok())) else {
        panic!("usage: steps PROGRAM COUNT")
    };
    let mut p = Process::start(Path::new(&program), &[], &[], true).unwrap();
    let pid = p.pid;
    let start = Instant::now();
    for _ in 0..count {
        p.step(pid, false).unwrap();
    }
    println!("{:.0}", start.elapsed().as_nanos() as f64 / count as f64);
}
