//! What the user does with a program: go, stop, and find out why it stopped.

use crate::error::{Error, Result};
use crate::fail;
use crate::image::{Image, Images};
use crate::place::{self, Place};
use crate::process::{Event, Process, Tid};
use crate::unwind::{self, Frame};
use crate::values::{self, Value, Values, Where};
use iced_x86::{Decoder, DecoderOptions, FlowControl, Instruction, Mnemonic};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// A breakpoint, as the user knows it. One place can be at several addresses.
pub struct Point {
    pub number: usize,
    pub place: Place,
    pub addrs: Vec<u64>,
    /// Where that is, in words.
    pub text: String,
    /// An address means something in this file only: its path, and the address as the file knows it.
    anchor: Option<(PathBuf, u64)>,
}

/// One level of "where are we": an inlined function has several of these at the same address.
#[derive(Debug, Clone, Default)]
pub struct Spot {
    pub function: Option<Rc<str>>,
    pub file: PathBuf,
    /// 0 if there's no line.
    pub line: u32,
    /// How far into the function, if there's no line that could say it.
    pub offset: u64,
    /// The file that this code came from.
    pub image: PathBuf,
}

/// One line of a backtrace.
#[derive(Debug, Clone)]
pub struct View {
    pub frame: Frame,
    /// 0 is the innermost of the functions that were inlined into each other here.
    pub depth: usize,
    pub spot: Spot,
}

impl Spot {
    /// For a breakpoint: the line, or if there's none, the function's name.
    fn target(&self) -> String {
        match (&self.function, self.line) {
            (Some(name), 0) => format!("{name}{}", self.place()),
            _ => self.place(),
        }
    }

    pub fn place(&self) -> String {
        match (&self.function, self.line) {
            (_, 1..) => {
                format!("{}:{}", self.file.file_name().unwrap_or_default().to_string_lossy(), self.line)
            }
            (Some(_), 0) => format!("+{:#x} in {}", self.offset, self.image.display()),
            (None, 0) if !self.image.as_os_str().is_empty() => {
                format!("somewhere in {}", self.image.display())
            }
            _ => "an unknown place".into(),
        }
    }
}

/// A variable that's being watched.
pub struct Watch {
    pub number: usize,
    pub text: String,
    slot: usize,
    value: Value,
    size: u64,
    /// What was there when we last looked.
    before: Vec<u8>,
    /// If it's on the stack: which thread, where its function returns to, and how high the stack is then.
    until: Option<Target>,
}

/// Why the program stands still, in words for the user.
#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    Breakpoint(Vec<usize>),
    Signal {
        number: i32,
        addr: Option<u64>,
    },
    /// One step, or what else was asked for, is done.
    Done,
    Interrupted,
    /// Somebody wrote to a watched variable: its name, the old value and the new one.
    Changed(Vec<(String, String, String)>),
    /// The function with this watched variable has returned.
    OutOfScope(String),
    Exited(i32),
    Killed(i32),
}

pub struct Debugger {
    program: PathBuf,
    args: Vec<OsString>,
    env: Vec<(OsString, OsString)>,
    quiet: bool,
    process: Option<Process>,
    pub images: Images,
    /// The thread that the user looks at.
    pub current: Tid,
    /// The line of the backtrace that the user has chosen.
    pub selected: usize,
    pub points: Vec<Point>,
    pub watches: Vec<Watch>,
    next_number: usize,
    target: Option<Target>,
    /// How many programs this process has been. What we hid in an old one is gone.
    generation: usize,
}

const AT_ENTRY: u64 = 9;

/// Where a thread should get to, for `next` and `finish`.
#[derive(Clone, Copy)]
struct Target {
    tid: Tid,
    addr: u64,
    /// The stack must be higher than this. Otherwise it's a deeper call of the same function that passes by.
    above: u64,
    /// The thread is only finishing a signal handler, and comes back to where it was. No breakpoint counts there.
    back: bool,
}

impl Debugger {
    pub fn new(
        program: PathBuf,
        args: Vec<OsString>,
        env: Vec<(OsString, OsString)>,
        quiet: bool,
    ) -> Debugger {
        Debugger {
            program,
            args,
            env,
            quiet,
            process: None,
            images: Images::default(),
            current: 0,
            selected: 0,
            points: Vec::new(),
            watches: Vec::new(),
            next_number: 1,
            target: None,
            generation: 0,
        }
    }

    pub fn join(pid: Tid) -> Result<Debugger> {
        let mut d = Debugger::new(PathBuf::from(format!("/proc/{pid}/exe")), Vec::new(), Vec::new(), false);
        let process = Process::join(pid)?;
        d.images = Images::load(&process)?;
        d.process = Some(process);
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
        Image::open(&self.program, &self.program)?; // a clear message, if it isn't a program that we can debug
        self.process = Some(Process::start(&self.program, &self.args, &self.env, self.quiet)?);
        self.begin(false)
    }

    /// The process has just become a new program.
    // ANCHOR: begin
    fn begin(&mut self, became: bool) -> Result<()> {
        self.generation += 1;
        self.target = None;
        self.current = self.process()?.pid;
        if !self.watches.is_empty() {
            println!("nothing is watched any more: the addresses meant something in the old program only");
            self.watches.clear();
        }
        let p = self.process_mut()?;
        // The kernel leaves a note for the loader about where the program begins. We read it too.
        // shortcut: code that libraries run while they're loaded comes before that, so nobody can stop there
        let notes = std::fs::read(format!("/proc/{}/auxv", p.pid))
            .map_err(|e| Error(format!("can't find the program's entry: {e}")))?;
        let mut pairs = notes.as_chunks::<16>().0.iter().map(|c| (word(&c[..8]), word(&c[8..])));
        let Some((_, entry)) = pairs.find(|&(key, _)| key == AT_ENTRY) else {
            fail!("can't find the program's entry")
        };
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
        self.images = Images::load(self.process()?)?;
        self.set_points(became);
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

    /// The addresses of a place, and what to say about it.
    // ANCHOR: resolve
    fn resolve(&self, place: &Place) -> (Vec<u64>, String) {
        let mut addrs = Vec::new();
        let (mut text, mut reason) = (String::new(), String::new());
        match place {
            Place::Address(a) => {
                addrs.push(*a);
                text = format!("{a:#x}");
            }
            Place::Function(name) => {
                for l in &self.images.list {
                    let known = l.image.lines.functions_named(name);
                    addrs.extend(known.iter().map(|f| l.image.lines.entry(f).wrapping_add(l.bias)));
                    if known.is_empty() {
                        // Without debug information, there's still the list of names.
                        addrs.extend(
                            l.image
                                .symbols
                                .iter()
                                .filter(|s| s.function && &*s.name == name)
                                .map(|s| s.addr.wrapping_add(l.bias)),
                        );
                    }
                }
                if let Some(&a) = addrs.first() {
                    text = self.spots(a, false).first().map_or(String::new(), |s| s.target());
                }
            }
            Place::Line(file, line) => {
                let Some(file) = file.clone().or_else(|| self.current_file()) else { return (addrs, text) };
                let found: Vec<_> = self
                    .images
                    .list
                    .iter()
                    .filter_map(|l| Some((l, l.image.lines.addresses_of(&file, *line)?)))
                    .collect();
                let Some(best) = found.iter().map(|(_, (line, _))| *line).min() else { return (addrs, text) };
                for (l, (_, list)) in found.iter().filter(|(_, (line, _))| *line == best) {
                    addrs.extend(list.iter().map(|a| a.wrapping_add(l.bias)));
                }
                text = format!("{file}:{best}");
                if best != *line {
                    reason = format!(", because line {line} has no code");
                }
            }
        }
        addrs.sort();
        addrs.dedup();
        if addrs.len() > 1 {
            text += &format!(
                " and {} more",
                if addrs.len() == 2 { "1 place".into() } else { format!("{} places", addrs.len() - 1) }
            );
        }
        (addrs, text + &reason)
    }
    // ANCHOR_END: resolve

    /// The source file where the program stands, or the one with `main`.
    fn current_file(&self) -> Option<String> {
        let here = self
            .process()
            .ok()
            .and_then(|p| p.regs(self.current).ok())
            .and_then(|r| self.spots(r.rip, false).into_iter().find(|s| s.line != 0));
        let main = || {
            let l = self.images.list.iter().find(|l| !l.image.lines.functions_named("main").is_empty())?;
            let main = *l.image.lines.functions_named("main").first()?;
            let line = l.image.lines.line_at(l.image.lines.entry(main))?;
            Some(l.image.lines.file(line.file)?.to_path_buf())
        };
        Some(here.map(|s| s.file).or_else(main)?.to_string_lossy().into_owned())
    }

    /// Where an address is. The innermost function comes first. For the address behind a call, `caller` is true: the
    /// call itself is what counts, and that's the instruction before.
    // ANCHOR: spots
    pub fn spots(&self, addr: u64, caller: bool) -> Vec<Spot> {
        let Some((l, at)) = self.images.find(addr) else { return vec![Spot::default()] };
        let (image, at) = (&l.image, if caller { at.wrapping_sub(1) } else { at });
        let mut line = image.lines.line_at(at).map(|l| (l.file, l.line));
        let mut spots = Vec::new();
        for f in image.lines.functions_at(at) {
            let (file, number) = line.unwrap_or((u32::MAX, 0));
            spots.push(Spot {
                function: Some(f.name.clone()),
                file: image.lines.file(file).unwrap_or(Path::new("")).into(),
                line: number,
                offset: at.wrapping_sub(f.start),
                image: image.path.clone(),
            });
            line = f.inlined_at; // the function around it stands at the call
        }
        if spots.is_empty() {
            let symbol = image.symbol_at(at);
            spots.push(Spot {
                function: symbol.map(|(s, _)| s.name.clone()),
                offset: symbol.map_or(0, |(_, into)| into),
                image: image.path.clone(),
                ..Spot::default()
            });
        }
        spots
    }
    // ANCHOR_END: spots

    pub fn values(&self) -> Result<Values<'_>> {
        Ok(Values { process: self.process()?, images: &self.images, budget: values::MOST_VALUES.into() })
    }

    /// The line of the backtrace that the user looks at.
    pub fn view(&self) -> Result<View> {
        let (mut views, _) = self.views(self.current)?;
        if self.selected >= views.len() {
            fail!("there's no frame {}", self.selected);
        }
        Ok(views.swap_remove(self.selected))
    }

    /// Everything that a backtrace shows: a frame has more than one line if functions were inlined.
    pub fn views(&self, tid: Tid) -> Result<(Vec<View>, Option<String>)> {
        let (frames, ending) = unwind::callers(self.process()?, &self.images, tid)?;
        let mut views = Vec::new();
        for frame in frames {
            let spots = if frame.signal {
                vec![Spot { function: Some("<signal handler called>".into()), ..Spot::default() }]
            } else {
                self.spots(frame.pc, frame.caller)
            };
            for (depth, spot) in spots.into_iter().enumerate() {
                // What's behind `main` is the C library's business, and never what somebody is looking for.
                let main = spot.function.as_deref() == Some("main") && spot.line != 0;
                views.push(View { frame: frame.clone(), depth, spot });
                if main {
                    return Ok((views, None));
                }
            }
        }
        Ok((views, ending))
    }

    pub fn add_point(&mut self, place: Place) -> Result<&Point> {
        if !self.running() && self.images.list.is_empty() {
            self.images = Images::of_file(&self.program)?;
        }
        // "Line 5" means the file where the program stands *now*.
        let place = match place {
            Place::Line(None, line) => Place::Line(self.current_file(), line),
            place => place,
        };
        let anchor = match place {
            Place::Address(a) if self.running() => {
                self.images.find(a).map(|(l, at)| (l.image.path.clone(), at))
            }
            _ => None,
        };
        let (addrs, text) = self.resolve(&place);
        if addrs.is_empty() && self.running() {
            fail!("there's no {place} with code in this program");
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
        self.points.push(Point { number: self.next_number, place, addrs, text, anchor });
        self.next_number += 1;
        Ok(&self.points[self.points.len() - 1])
    }

    // ---- Watching ----

    // ANCHOR: add_watch
    pub fn add_watch(&mut self, text: &str) -> Result<usize> {
        let view = self.view()?;
        let values = self.values()?;
        let value = values.select(Some(&view), &place::Path::parse(text)?)?;
        let Some(size) = self.images.size(value.ty) else { fail!("nothing says how large it is") };
        let addr = match &value.at {
            Where::Memory(addr) if value.bits.is_none() => *addr,
            Where::Memory(_) => fail!("a bit field can't be watched, only whole bytes"),
            Where::Bytes(_) => fail!("it's in a register at the moment, and only memory can be watched"),
            Where::Gone(why) => fail!("{why}"),
        };
        if !matches!(size, 1 | 2 | 4 | 8) || !addr.is_multiple_of(size) {
            fail!("the processor can watch 1, 2, 4 or 8 bytes, and this has {size}. Watch a part of it");
        }
        let before = values.bytes(&value, size)?;
        let Some(slot) = (0..4).find(|&s| self.watches.iter().all(|w| w.slot != s)) else {
            fail!("the processor can watch only four places at once")
        };

        // If it's on the stack, it lives only as long as its function.
        let tid = self.current;
        let (frames, _) = unwind::callers(self.process()?, &self.images, tid)?;
        let on_stack = frames
            .first()
            .and_then(|f| f.registers[unwind::RSP])
            .is_some_and(|sp| addr >= sp.saturating_sub(128));
        let owner = frames.iter().position(|f| f.cfa.is_some_and(|cfa| addr < cfa)).filter(|_| on_stack);
        let until = owner.and_then(|i| {
            Some(Target {
                tid,
                addr: frames.get(i + 1)?.pc,
                above: frames[i].cfa?.wrapping_sub(8),
                back: false,
            })
        });

        let p = self.process_mut()?;
        if let Err(e) = p.set_watch(slot, Some((addr, size as u8))) {
            let _ = p.set_watch(slot, None);
            return Err(e);
        }
        if let Some(t) = until {
            p.set_breakpoint(t.addr)?;
        }
        let number = self.next_number;
        self.next_number += 1;
        self.watches.push(Watch { number, text: text.trim().into(), slot, value, size, before, until });
        Ok(number)
    }
    // ANCHOR_END: add_watch

    fn drop_watch(&mut self, index: usize) -> Result<Watch> {
        let w = self.watches.remove(index);
        if let Some(p) = &mut self.process {
            p.set_watch(w.slot, None)?;
            if let Some(t) = w.until {
                p.remove_breakpoint(t.addr)?;
            }
        }
        Ok(w)
    }

    /// The old and the new value, if it's different from when we last looked.
    fn look_again(&mut self, index: usize) -> Option<(String, String)> {
        let w = &self.watches[index];
        let values = self.values().ok()?;
        let now = values.bytes(&w.value, w.size).ok()?;
        if now == w.before {
            return None;
        }
        let old = Value { at: Where::Bytes(w.before.iter().map(|&b| Some(b)).collect()), ..w.value.clone() };
        let result = (values.show(&old), values.show(&w.value));
        self.watches[index].before = now;
        Some(result)
    }

    /// Changes that the processor didn't notice, because no instruction of the program made them.
    // shortcut: only seen at the next stop; the calls into the kernel that write to memory could be followed one by one
    pub fn silent_changes(&mut self) -> Vec<(String, String, String)> {
        if self.process.as_ref().is_none_or(|p| p.has_events()) {
            return Vec::new(); // the event that explains it may still be waiting
        }
        (0..self.watches.len())
            .filter_map(|i| self.look_again(i).map(|(old, new)| (self.watches[i].text.clone(), old, new)))
            .collect()
    }

    pub fn delete_point(&mut self, number: usize) -> Result<()> {
        if let Some(i) = self.watches.iter().position(|w| w.number == number) {
            return self.drop_watch(i).map(|_| ());
        }
        let Some(i) = self.points.iter().position(|p| p.number == number) else {
            fail!("there's no breakpoint {number}")
        };
        let point = self.points.remove(i);
        if let Some(p) = &mut self.process {
            for addr in point.addrs {
                p.remove_breakpoint(addr)?;
            }
        }
        Ok(())
    }

    /// Sets all breakpoints in a program that has just begun.
    fn set_points(&mut self, became: bool) {
        let mut points = std::mem::take(&mut self.points);
        for point in &mut points {
            let number = point.number;
            if let Place::Address(addr) = point.place {
                // A name can be looked up again. An address in another program is just a number, and an `int3` there
                // would destroy whatever it hits.
                let again = |(path, at): &(PathBuf, u64)| {
                    self.images.list.iter().find(|l| l.image.path == *path).map(|l| at.wrapping_add(l.bias))
                };
                let here = if became { None } else { point.anchor.as_ref().map_or(Some(addr), again) };
                point.addrs = here.into_iter().collect();
                if became {
                    println!("breakpoint {number} is off: {} meant a place in the old program", point.place);
                }
            } else {
                (point.addrs, point.text) = self.resolve(&point.place);
            }
            if let Some(p) = &mut self.process {
                point.addrs.retain(|&addr| p.set_breakpoint(addr).is_ok());
            }
            if point.addrs.is_empty() && !became {
                println!("breakpoint {number}: there's no {} with code in this program", point.place);
            }
        }
        self.points = points;
    }

    // ---- Going ----

    /// Lets the program run until something happens that the user wants to know.
    // ANCHOR: go
    pub fn go(&mut self) -> Result<Stop> {
        self.selected = 0;
        loop {
            let p = self.process_mut()?;
            if !p.has_events() {
                // Threads that stand on a breakpoint must get past it first.
                let waiting: Vec<(Tid, u64)> =
                    p.threads.iter().filter_map(|(&tid, t)| Some((tid, t.reported?))).collect();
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
        self.selected = 0;
        // Perhaps this thread has something to tell that the user hasn't heard yet, because another one was first.
        match self.process_mut()?.take_event(tid) {
            Some(Event::Breakpoint(addr)) => {
                if let Some(t) = self.process_mut()?.threads.get_mut(&tid) {
                    t.reported = Some(addr); // the user is looking at it right now
                }
            }
            Some(event) => {
                if let Some(stop) = self.judge(tid, event)? {
                    return Ok(stop);
                }
            }
            None => {}
        }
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

    // ---- By lines ----

    /// File, line, and whether a statement begins right there.
    fn line_of(&self, addr: u64) -> Option<(PathBuf, u32, bool)> {
        let (l, at) = self.images.find(addr)?;
        let line = l.image.lines.line_at(at)?;
        Some((
            l.image.lines.file(line.file).unwrap_or(Path::new("")).into(),
            line.line,
            line.start == at && line.is_stmt,
        ))
    }

    fn line_here(&self, tid: Tid) -> Result<Option<(PathBuf, u32, bool)>> {
        Ok(self.line_of(self.process()?.regs(tid)?.rip))
    }

    fn instruction(&self, tid: Tid) -> Result<Instruction> {
        let pc = self.process()?.regs(tid)?.rip;
        let mut code = [0; 15];
        for len in (1..=15).rev() {
            if self.process()?.read(pc, &mut code[..len]).is_ok() {
                return Ok(Decoder::with_ip(64, &code[..len], pc, DecoderOptions::NONE).decode());
            }
        }
        fail!("can't read the instruction at {pc:#x}")
    }

    /// Runs until this thread arrives there. `None` means that it did, and nothing else happened.
    fn run_to(&mut self, tid: Tid, addr: u64, above: u64) -> Result<Option<Stop>> {
        self.run_to_target(Target { tid, addr, above, back: false })
    }

    fn run_to_target(&mut self, target: Target) -> Result<Option<Stop>> {
        self.process_mut()?.set_breakpoint(target.addr)?;
        self.target = Some(target);
        let generation = self.generation;
        let stop = self.go();
        self.target = None;
        if let Some(p) = self.process.as_mut().filter(|_| self.generation == generation) {
            p.remove_breakpoint(target.addr)?; // in another program, the address may belong to somebody else
        }
        Ok(Some(stop?).filter(|s| *s != Stop::Done))
    }

    /// Before the next step of a line: lets the thread deal with its signals, until it's back where it stands now.
    // ANCHOR: run_handlers
    fn run_handlers(&mut self, tid: Tid) -> Result<Option<Stop>> {
        while self.process()?.has_signals(tid) {
            let regs = self.process()?.regs(tid)?;
            let hit = self.process()?.threads.get(&tid).and_then(|t| t.reported);
            if let Some(t) = self.process_mut()?.threads.get_mut(&tid) {
                t.reported = None; // or `go` would step over this place first
            }
            let target = Target { tid, addr: regs.rip, above: regs.rsp.wrapping_sub(1), back: true };
            if let Some(stop) = self.run_to_target(target)? {
                return Ok(Some(stop));
            }
            if let Some(t) = self.process_mut()?.threads.get_mut(&tid) {
                t.reported = hit;
            }
        }
        Ok(None)
    }
    // ANCHOR_END: run_handlers

    /// To the caller of the newest frame.
    fn run_out(&mut self, tid: Tid) -> Result<Stop> {
        let (frame, caller) = unwind::newest(self.process()?, &self.images, tid)?;
        let (Some(cfa), Some(Some(back))) = (frame.cfa, caller.map(|c| c[unwind::RIP])) else {
            fail!("nobody called this function")
        };
        Ok(self.run_to(tid, back, cfa.wrapping_sub(8))?.unwrap_or(Stop::Done))
    }

    /// Until the function that the user looks at has returned.
    // ANCHOR: finish
    pub fn finish(&mut self) -> Result<Stop> {
        let tid = self.current;
        let view = self.view()?;
        let (frames, _) = unwind::callers(self.process()?, &self.images, tid)?;
        let Some(i) = frames.iter().position(|f| f.cfa == view.frame.cfa) else {
            fail!("I don't know who called this function")
        };
        let (Some(cfa), Some(caller)) = (view.frame.cfa, frames.get(i + 1)) else {
            fail!("nobody called this function")
        };
        // When it returns, its return address has been taken from the stack.
        Ok(self.run_to(tid, caller.pc, cfa.wrapping_sub(8))?.unwrap_or(Stop::Done))
    }
    // ANCHOR_END: finish

    /// To the next line. `over` a call, or into it.
    // ANCHOR: step_line
    pub fn step_line(&mut self, over: bool) -> Result<Stop> {
        let tid = self.current;
        let Some(mut line) = self.line_here(tid)? else { return self.run_out(tid) };
        let mut frame = unwind::newest(self.process()?, &self.images, tid)?.0.cfa;
        loop {
            // shortcut: the other threads stand still meanwhile, so a loop that waits for one of them within a single
            // line never ends. Ctrl+C stops it
            if let Some(stop) = self.run_handlers(tid)? {
                return Ok(stop);
            }
            let before = self.instruction(tid)?;
            match self.step_instruction()? {
                Stop::Done => {}
                stop => return Ok(stop),
            }
            let regs = self.process()?.regs(tid)?;
            match before.flow_control() {
                FlowControl::Call | FlowControl::IndirectCall if regs.rip != before.next_ip() => {
                    // We're at the first instruction of another function, and the stack ends with the way back.
                    let sp = regs.rsp;
                    if !over && let Some(entry) = self.worth_entering(tid)? {
                        let here = self.process()?.regs(tid)?.rip;
                        return Ok(if here == entry {
                            self.arrived(tid)
                        } else {
                            self.run_to(tid, entry, 0)?.unwrap_or(Stop::Done)
                        });
                    }
                    if let Some(stop) = self.run_to(tid, before.next_ip(), sp)? {
                        return Ok(stop);
                    }
                }
                FlowControl::Return => {
                    let now = unwind::newest(self.process()?, &self.images, tid)?.0.cfa;
                    if now > frame {
                        // Back in the caller. We were called from the line of the call, which is one byte earlier: the
                        // address behind it may belong to the next line already.
                        frame = now;
                        match self.line_of(regs.rip.wrapping_sub(1)) {
                            Some(l) => line = l,
                            None => return Ok(self.arrived(tid)),
                        }
                    }
                }
                _ => {}
            }
            match self.line_here(tid)? {
                None => return self.run_out(tid), // it jumped into a function without lines
                Some(now) if (&now.0, now.1) != (&line.0, line.1) => {
                    if now.2 {
                        return Ok(self.arrived(tid));
                    }
                    line = now; // in the middle of another line, so that one must end first
                }
                Some(_) => {}
            }
        }
    }
    // ANCHOR_END: step_line

    /// The thread has just been called into a function. If that has lines, where does its real work begin?
    fn worth_entering(&mut self, tid: Tid) -> Result<Option<u64>> {
        // Calls into a library go through a small jump table.
        for _ in 0..4 {
            let pc = self.process()?.regs(tid)?.rip;
            let Some((l, at)) = self.images.find(pc) else { return Ok(None) };
            if l.image.path.file_name().is_some_and(|n| n.to_string_lossy().starts_with("ld-")) {
                return Ok(None); // shortcut: the loader looks up a library's function at its first call, and we don't follow
            }
            if let Some(f) = l.image.lines.functions_at(at).last() {
                let entry = l.image.lines.entry(f);
                return Ok(l.image.lines.line_at(entry).map(|_| entry.wrapping_add(l.bias)));
            }
            let instruction = self.instruction(tid)?;
            let jump = matches!(
                instruction.flow_control(),
                FlowControl::IndirectBranch | FlowControl::UnconditionalBranch
            );
            if !jump && instruction.mnemonic() != Mnemonic::Endbr64 {
                return Ok(None);
            }
            if self.step_instruction()? != Stop::Done {
                return Ok(None);
            }
        }
        Ok(None)
    }

    /// We came to an address without running into its `int3`. If there's a breakpoint, that counts as a hit.
    fn arrived(&mut self, tid: Tid) -> Stop {
        let Some(p) = &mut self.process else { return Stop::Done };
        let Ok(regs) = p.regs(tid) else { return Stop::Done };
        let numbers: Vec<usize> =
            self.points.iter().filter(|b| b.addrs.contains(&regs.rip)).map(|b| b.number).collect();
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
            Event::Step | Event::ThreadExited => return Ok(None),
            Event::Watch(slots) => {
                let mut changes = Vec::new();
                for slot in slots {
                    let Some(i) = self.watches.iter().position(|w| w.slot == slot) else { continue };
                    if let Some((old, new)) = self.look_again(i) {
                        changes.push((self.watches[i].text.clone(), old, new));
                    }
                }
                if changes.is_empty() {
                    return Ok(None); // written, but the same as before
                }
                Stop::Changed(changes)
            }
            Event::Breakpoint(addr) => {
                let numbers: Vec<usize> =
                    self.points.iter().filter(|p| p.addrs.contains(&addr)).map(|p| p.number).collect();
                let hit = |t: Target| {
                    t.tid == tid
                        && t.addr == addr
                        && self.process().and_then(|p| p.regs(tid)).is_ok_and(|r| r.rsp > t.above)
                };
                if self.target.is_some_and(|t| t.back && hit(t)) {
                    self.current = tid;
                    return Ok(Some(Stop::Done));
                }
                let returned = |w: &Watch| {
                    w.until.is_some_and(|t| {
                        t.tid == tid
                            && t.addr == addr
                            && self.process().and_then(|p| p.regs(tid)).is_ok_and(|r| r.rsp > t.above)
                    })
                };
                if let Some(i) = self.watches.iter().position(returned) {
                    let name = self.drop_watch(i)?.text;
                    self.current = tid;
                    return Ok(Some(Stop::OutOfScope(name)));
                }
                if numbers.is_empty() && self.target.is_some_and(hit) {
                    self.current = tid;
                    return Ok(Some(Stop::Done));
                }
                let ours = self.target.is_some_and(|t| t.addr == addr)
                    || self.watches.iter().any(|w| w.until.is_some_and(|t| t.addr == addr));
                if numbers.is_empty() && ours {
                    // Somebody else, or a deeper call. It goes on, but must get past the `int3` first.
                    if let Some(t) = self.process_mut()?.threads.get_mut(&tid) {
                        t.reported = Some(addr);
                    }
                    return Ok(None);
                }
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
                println!(
                    "the process is now {}",
                    std::fs::read_link(format!("/proc/{}/exe", self.process()?.pid))
                        .unwrap_or_default()
                        .display()
                );
                self.begin(true)?;
                return Ok(None);
            }
            Event::Exited(code) => {
                self.process = None;
                self.watches.clear();
                return Ok(Some(Stop::Exited(code)));
            }
            Event::Killed(signal) => {
                self.process = None;
                self.watches.clear();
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
