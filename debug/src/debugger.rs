//! What the user does with a program: go, stop, and find out why it stopped.

use crate::error::{Error, Result};
use crate::fail;
use crate::place::Place;
use crate::process::{Event, Process, Tid};
use std::ffi::OsString;
use std::path::PathBuf;

/// A breakpoint, as the user knows it. One place can be at several addresses.
pub struct Point {
    pub number: usize,
    pub place: Place,
    pub addrs: Vec<u64>,
}

/// Why the program stands still, in words for the user.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Breakpoint(Vec<usize>),
    Signal { number: i32, addr: Option<u64> },
    /// One step, or what else was asked for, is done.
    Done,
    Interrupted,
    Exited(i32),
    Killed(i32),
}

pub struct Debugger {
    program: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    quiet: bool,
    process: Option<Process>,
    /// The thread that the user looks at.
    pub current: Tid,
    pub points: Vec<Point>,
    next_number: usize,
}

const AT_ENTRY: u64 = 9;

impl Debugger {
    pub fn new(program: PathBuf, args: Vec<OsString>, env: Vec<(OsString, OsString)>, quiet: bool) -> Debugger {
        Debugger { program, args, env, quiet, process: None, current: 0, points: Vec::new(), next_number: 1 }
    }

    pub fn join(pid: Tid) -> Result<Debugger> {
        let mut d = Debugger::new(PathBuf::from(format!("/proc/{pid}/exe")), Vec::new(), Vec::new(), false);
        d.process = Some(Process::join(pid)?);
        d.current = pid;
        Ok(d)
    }

    pub fn running(&self) -> bool {
        self.process.is_some()
    }

    pub fn process(&self) -> Result<&Process> {
        self.process.as_ref().ok_or_else(|| Error("the program isn't running. `run` starts it".into()))
    }

    fn process_mut(&mut self) -> Result<&mut Process> {
        self.process.as_mut().ok_or_else(|| Error("the program isn't running. `run` starts it".into()))
    }

    // ---- Beginning and end ----

    /// Starts the program, and stops it at its very first own instruction. All its libraries are loaded by then.
    pub fn start(&mut self) -> Result<()> {
        if self.running() {
            fail!("the program is running already");
        }
        self.process = Some(Process::start(&self.program, &self.args, &self.env, self.quiet)?);
        self.begin()
    }

    /// The process has just become a new program.
    // ANCHOR: begin
    fn begin(&mut self) -> Result<()> {
        self.current = self.process()?.pid;
        let p = self.process_mut()?;
        // The kernel leaves a note for the loader about where the program begins. We read it too.
        // shortcut: code that libraries run while they're loaded comes before that, so nobody can stop there
        let notes = std::fs::read(format!("/proc/{}/auxv", p.pid)).map_err(|e| Error(format!("can't find the program's entry: {e}")))?;
        let mut pairs = notes.chunks_exact(16).map(|c| (word(&c[..8]), word(&c[8..])));
        let Some((_, entry)) = pairs.find(|&(key, _)| key == AT_ENTRY) else { fail!("can't find the program's entry") };
        p.set_breakpoint(entry)?;
        loop {
            p.resume();
            let (_, event) = p.wait()?;
            p.stop_all()?;
            match event {
                Event::Breakpoint(at) if at == entry => break,
                Event::Exited(_) | Event::Killed(_) => {
                    self.process = None;
                    fail!("the program ended while it was loading");
                }
                _ => {}
            }
        }
        p.remove_breakpoint(entry)?;
        self.set_points();
        Ok(())
    }
    // ANCHOR_END: begin

    pub fn detach(&mut self) -> Result<()> {
        match self.process.take() {
            Some(p) => p.detach(),
            None => fail!("the program isn't running"),
        }
    }

    // ---- Breakpoints ----

    fn addresses(&self, place: &Place) -> Vec<u64> {
        match place {
            Place::Address(a) => vec![*a],
            _ => Vec::new(),
        }
    }

    pub fn add_point(&mut self, place: Place) -> Result<&Point> {
        let addrs = self.addresses(&place);
        if addrs.is_empty() {
            fail!("no such place");
        }
        let current = self.current;
        if let Some(p) = &mut self.process {
            for (i, &addr) in addrs.iter().enumerate() {
                if let Err(e) = p.set_breakpoint(addr) {
                    for &done in &addrs[..i] {
                        p.remove_breakpoint(done)?;
                    }
                    return Err(e);
                }
                // If the program stands right there, the next hit is the next time that it comes by.
                let here = p.regs(current).is_ok_and(|r| r.rip == addr);
                if let Some(t) = p.threads.get_mut(&current).filter(|_| here) {
                    t.reported = Some(addr);
                }
            }
        }
        self.points.push(Point { number: self.next_number, place, addrs });
        self.next_number += 1;
        Ok(&self.points[self.points.len() - 1])
    }

    pub fn delete_point(&mut self, number: usize) -> Result<()> {
        let Some(i) = self.points.iter().position(|p| p.number == number) else { fail!("there's no breakpoint {number}") };
        let point = self.points.remove(i);
        if let Some(p) = &mut self.process {
            for addr in point.addrs {
                p.remove_breakpoint(addr)?;
            }
        }
        Ok(())
    }

    /// Sets all breakpoints in a program that has just begun.
    fn set_points(&mut self) {
        let mut points = std::mem::take(&mut self.points);
        for point in &mut points {
            point.addrs = self.addresses(&point.place);
            if let Some(p) = &mut self.process {
                point.addrs.retain(|&addr| p.set_breakpoint(addr).is_ok());
            }
            if point.addrs.is_empty() {
                println!("breakpoint {} isn't anywhere in this program", point.number);
            }
        }
        self.points = points;
    }

    // ---- Going ----

    /// Lets the program run until something happens that the user wants to know.
    // ANCHOR: go
    pub fn go(&mut self) -> Result<Stop> {
        loop {
            let p = self.process_mut()?;
            if !p.has_events() {
                // Threads that stand on a breakpoint must get past it first.
                let waiting: Vec<(Tid, u64)> = p.threads.iter().filter_map(|(&tid, t)| Some((tid, t.reported?))).collect();
                for (tid, addr) in waiting {
                    let p = self.process_mut()?;
                    if !p.regs(tid).is_ok_and(|r| r.rip == addr) {
                        continue;
                    }
                    let event = p.step_over(tid, addr)?;
                    if let Some(stop) = self.judge(tid, event)? {
                        return Ok(stop);
                    }
                }
                self.process_mut()?.resume();
            }
            let p = self.process_mut()?;
            let (tid, event) = p.wait()?;
            p.stop_all()?;
            if let Some(stop) = self.judge(tid, event)? {
                return Ok(stop);
            }
        }
    }
    // ANCHOR_END: go

    /// One instruction.
    pub fn step_instruction(&mut self) -> Result<Stop> {
        let tid = self.current;
        let p = self.process_mut()?;
        let here = p.regs(tid)?.rip;
        let deliver = p.threads.get(&tid).is_some_and(|t| t.reported != Some(here));
        let event = if deliver { p.step(tid, true)? } else { p.step_over(tid, here)? };
        match self.judge(tid, event)? {
            Some(stop) => Ok(stop),
            None if self.process()?.threads.contains_key(&tid) => Ok(self.arrived(tid)),
            None => self.go(),
        }
    }

    /// We came to an address without running into its `int3`. If there's a breakpoint, that counts as a hit.
    fn arrived(&mut self, tid: Tid) -> Stop {
        let Some(p) = &mut self.process else { return Stop::Done };
        let Ok(regs) = p.regs(tid) else { return Stop::Done };
        let numbers: Vec<usize> = self.points.iter().filter(|b| b.addrs.contains(&regs.rip)).map(|b| b.number).collect();
        if numbers.is_empty() {
            return Stop::Done;
        }
        if let Some(t) = p.threads.get_mut(&tid) {
            t.reported = Some(regs.rip);
        }
        Stop::Breakpoint(numbers)
    }

    /// Does the user want to know about this event?
    fn judge(&mut self, tid: Tid, event: Event) -> Result<Option<Stop>> {
        let stop = match event {
            Event::Step | Event::ThreadExited | Event::Watch(_) => return Ok(None),
            Event::Breakpoint(addr) => {
                let numbers: Vec<usize> = self.points.iter().filter(|p| p.addrs.contains(&addr)).map(|p| p.number).collect();
                if numbers.is_empty() {
                    return Ok(None); // deleted since then. The thread is in front of the original instruction again
                }
                if let Some(t) = self.process_mut()?.threads.get_mut(&tid) {
                    t.reported = Some(addr);
                }
                Stop::Breakpoint(numbers)
            }
            Event::Signal { number, addr } => Stop::Signal { number, addr },
            Event::Interrupted => Stop::Interrupted,
            Event::Exec => {
                println!("the process is now {}", std::fs::read_link(format!("/proc/{}/exe", self.process()?.pid)).unwrap_or_default().display());
                self.begin()?;
                return Ok(None);
            }
            Event::Exited(code) => {
                self.process = None;
                return Ok(Some(Stop::Exited(code)));
            }
            Event::Killed(signal) => {
                self.process = None;
                return Ok(Some(Stop::Killed(signal)));
            }
        };
        self.current = tid;
        Ok(Some(stop))
    }
}

pub(crate) fn word(bytes: &[u8]) -> u64 {
    bytes.iter().rev().fold(0, |n, &b| n << 8 | b as u64)
}
