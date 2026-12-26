//! The commands, and what they print.

use crate::debugger::{Debugger, Spot, Stop, View};
use crate::error::Result;
use crate::fail;
use crate::image::Loaded;
use crate::place::{Path, Place, number};
use crate::process::{Regs, signal_name};
use iced_x86::{Decoder, DecoderOptions, Formatter, GasFormatter, Instruction};
use std::collections::HashSet;
use std::path::PathBuf;

const HELP: &[(&str, &str)] = &[
    ("run", "start the program, or let it go on"),
    ("continue", "go on until something happens"),
    ("step", "to the next line, also into functions"),
    ("next", "to the next line of this function"),
    ("finish", "until this function has returned"),
    ("stepi", "one instruction"),
    ("break PLACE", "stop there. A place is FUNCTION, FILE:LINE or *ADDRESS"),
    ("watch VARIABLE", "stop when somebody changes it"),
    ("breakpoints", "list them, and what's watched"),
    ("delete N", "remove number N of them"),
    ("print VARIABLE", "also a part of it: cart->prices[2], *cart, cart->owner"),
    ("locals", "all variables of this function"),
    ("backtrace", "who called this function, and who called them"),
    ("frame N", "look at line N of the backtrace"),
    ("threads", "list them"),
    ("thread N", "look at thread N, and step with it"),
    ("registers", ""),
    ("memory ADDRESS COUNT", "ADDRESS can be a register, such as $rsp"),
    ("disassemble [ADDRESS]", "the next ten instructions"),
    ("start", "stop before the program's first instruction"),
    ("process", "its number, for other tools"),
    ("detach", "let the program live on without us"),
    ("quit", ""),
    ("help", ""),
];

pub struct Session {
    dbg: Debugger,
    /// Source files that we've already warned about.
    warned: HashSet<PathBuf>,
}

impl Session {
    pub fn new(dbg: Debugger) -> Session {
        Session { dbg, warned: HashSet::new() }
    }

    pub fn greet(&mut self) {
        if let Ok(p) = self.dbg.process() {
            println!(
                "joined process {}, {} thread{}",
                p.pid,
                p.threads.len(),
                if p.threads.len() == 1 { "" } else { "s" }
            );
        }
    }

    /// `false` means: that was the last command.
    pub fn execute(&mut self, line: &str) -> Result<bool> {
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        if word.is_empty() {
            return Ok(true);
        }
        // The shortest beginning that's common wins: `c` is continue, and `b` is break.
        let names = HELP.iter().map(|(usage, _)| usage.split(' ').next().unwrap_or(""));
        let short = match word {
            "c" => Some("continue"),
            "b" => Some("break"),
            "r" => Some("run"),
            "s" => Some("step"),
            "n" => Some("next"),
            "p" => Some("print"),
            "si" => Some("stepi"),
            "bt" => Some("backtrace"),
            _ => names.clone().find(|n| *n == word).or_else(|| names.clone().find(|n| n.starts_with(word))),
        };
        match short {
            Some("run") => {
                if !self.dbg.running() {
                    self.dbg.start()?;
                }
                let stop = self.dbg.go()?;
                self.tell(stop);
            }
            Some("start") => {
                self.dbg.start()?;
                println!("before the first instruction");
            }
            Some("continue") => {
                let stop = self.dbg.go()?;
                self.tell(stop);
            }
            Some("stepi") => {
                let stop = self.dbg.step_instruction()?;
                self.tell(stop);
            }
            Some("step") => {
                let stop = self.dbg.step_line(false)?;
                self.tell(stop);
            }
            Some("next") => {
                let stop = self.dbg.step_line(true)?;
                self.tell(stop);
            }
            Some("finish") => {
                let stop = self.dbg.finish()?;
                self.tell(stop);
            }
            Some("break") => {
                let point = self.dbg.add_point(Place::parse(rest)?)?;
                if point.addrs.is_empty() {
                    println!(
                        "breakpoint {}: {} isn't in the program itself. I'll look again when its libraries are loaded",
                        point.number, point.place
                    );
                } else {
                    println!("breakpoint {} at {}", point.number, point.text);
                }
            }
            Some("breakpoints") => {
                for p in &self.dbg.points {
                    println!("{}  {}  {}", p.number, p.place, p.text);
                }
                for w in &self.dbg.watches {
                    println!("{}  watching {}", w.number, w.text);
                }
            }
            Some("watch") => {
                let number = self.dbg.add_watch(rest)?;
                println!("watching {rest}, number {number}");
            }
            Some("delete") => self.dbg.delete_point(number(rest)? as usize)?,
            Some("backtrace") => {
                let (views, ending) = self.dbg.views(self.dbg.current)?;
                for (i, v) in views.iter().enumerate() {
                    println!("#{i:<3}{}", self.describe(v));
                }
                if views.first().is_some_and(|v| v.frame.guessed) {
                    println!("(nothing says who called the first one, so the rest is a guess)");
                }
                if let Some(why) = ending {
                    println!("I can't go further: {why}");
                }
            }
            Some("print") => {
                let path = Path::parse(rest)?;
                let view = self.dbg.view()?;
                let values = self.dbg.values()?;
                println!("{}", values.show(&values.select(Some(&view), &path)?));
            }
            Some("locals") => {
                let view = self.dbg.view()?;
                let values = self.dbg.values()?;
                for v in values.variables(&view) {
                    println!("{} = {}", v.name, values.show(&v.value));
                }
            }
            Some("frame") => {
                let (views, _) = self.dbg.views(self.dbg.current)?;
                let n = if rest.is_empty() { self.dbg.selected } else { number(rest)? as usize };
                let Some(v) = views.get(n) else { fail!("there are only {} frames", views.len()) };
                self.dbg.selected = n;
                println!("#{n:<3}{}", self.describe(v));
                self.show_source(&v.spot);
            }
            Some("threads") => {
                let list: Vec<_> =
                    self.dbg.process()?.threads.iter().map(|(&tid, t)| (t.number, tid)).collect();
                for (number, tid) in list {
                    let mark = if tid == self.dbg.current { '*' } else { ' ' };
                    let place = match self.dbg.views(tid) {
                        Ok((views, _)) if !views.is_empty() => self.describe(&views[0]),
                        _ => "it has ended".into(),
                    };
                    println!("{mark} {number:<4}{place}");
                }
            }
            Some("thread") => {
                let n = number(rest)? as usize;
                let Some((&tid, _)) = self.dbg.process()?.threads.iter().find(|(_, t)| t.number == n) else {
                    fail!("there's no thread {n}")
                };
                self.dbg.current = tid;
                self.dbg.selected = 0;
                let view = self.dbg.view()?;
                println!("thread {n}: {}", self.describe(&view));
                self.show_source(&view.spot);
            }
            Some("registers") => {
                for (name, value) in register_list(&self.dbg.process()?.regs(self.dbg.current)?) {
                    println!("{name:<4}{:<20}{value}", format!("  {value:#x}"));
                }
            }
            Some("memory") => {
                let Some((addr, count)) = rest.split_once(char::is_whitespace) else {
                    fail!("usage: memory ADDRESS COUNT")
                };
                let addr = self.address(addr)?;
                let count = number(count.trim())?;
                if count > 1 << 20 {
                    fail!("at most {} bytes at once", 1 << 20);
                }
                let mut bytes = vec![0; count as usize];
                self.dbg.process()?.read(addr, &mut bytes)?;
                for (i, row) in bytes.chunks(16).enumerate() {
                    let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
                    let text: String =
                        row.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
                    println!("{:#x}: {:<47}  {text}", addr.wrapping_add(i as u64 * 16), hex.join(" "));
                }
            }
            Some("disassemble") => {
                let addr = if rest.is_empty() {
                    self.dbg.process()?.regs(self.dbg.current)?.rip
                } else {
                    self.address(rest)?
                };
                self.disassemble(addr, 10)?;
            }
            Some("process") => println!("process {}", self.dbg.process()?.pid),
            Some("detach") => self.dbg.detach()?,
            Some("quit") => return Ok(false),
            Some("help") => {
                for (usage, meaning) in HELP {
                    println!("{usage:<24}{meaning}");
                }
            }
            _ => fail!("there's no command {word:?}. `help` lists them"),
        }
        Ok(true)
    }

    fn address(&self, text: &str) -> Result<u64> {
        let Some(name) = text.strip_prefix('$') else { return number(text) };
        let regs = register_list(&self.dbg.process()?.regs(self.dbg.current)?);
        match regs.iter().find(|(n, _)| *n == name) {
            Some((_, value)) => Ok(*value),
            None => fail!("there's no register {name:?}"),
        }
    }

    fn disassemble(&self, addr: u64, count: usize) -> Result<()> {
        // An instruction has at most 15 bytes. Near the end of the memory there may be fewer than we ask for.
        let mut code = vec![0; count * 15];
        while self.dbg.process()?.read(addr, &mut code).is_err() {
            if code.pop().is_none() || code.is_empty() {
                fail!("can't read at {addr:#x}");
            }
        }
        let mut decoder = Decoder::with_ip(64, &code, addr, DecoderOptions::NONE);
        let mut formatter = GasFormatter::new();
        let mut instruction = Instruction::default();
        for _ in 0..count {
            if !decoder.can_decode() {
                break;
            }
            decoder.decode_out(&mut instruction);
            let mut text = String::new();
            formatter.format(&instruction, &mut text);
            println!("{:#x}  {text}", instruction.ip());
        }
        Ok(())
    }

    fn tell(&mut self, stop: Stop) {
        for (name, old, new) in self.dbg.silent_changes() {
            println!(
                "{name} changed from {old} to {new}, but not by an instruction of the program. The kernel can do that, for instance in `read`"
            );
        }
        let number =
            self.dbg.process().ok().and_then(|p| p.threads.get(&self.dbg.current)).map_or(0, |t| t.number);
        let what = match stop {
            Stop::Exited(code) => return println!("exited with code {code}"),
            Stop::Killed(signal) => return println!("killed by {}", signal_name(signal)),
            Stop::Breakpoint(points) => {
                let list: Vec<String> = points.iter().map(|n| n.to_string()).collect();
                format!("stopped at breakpoint {}", list.join(" and "))
            }
            Stop::Signal { number, addr: Some(addr) } => format!("got {} at {addr:#x}", signal_name(number)),
            Stop::Signal { number, addr: None } => format!("got {}", signal_name(number)),
            Stop::Interrupted => "interrupted".into(),
            Stop::Changed(changes) => {
                for (name, old, new) in changes {
                    println!("thread {number} changed {name}: {old} -> {new}");
                }
                // The processor stops behind the instruction that did it. That may be the next line already.
                if let Ok(mut view) = self.dbg.view() {
                    if let Some(spot) = self.dbg.spots(view.frame.pc, true).into_iter().next() {
                        (view.spot, view.depth, view.frame.caller) = (spot, 0, true); // the arguments from there, too
                    }
                    println!("  {}", self.describe(&view));
                    self.show_source(&view.spot);
                }
                return;
            }
            Stop::OutOfScope(name) => format!("stopped, because {name} is gone: its function has returned"),
            Stop::Done => "stopped".into(),
        };
        match self.dbg.view() {
            Ok(view) => {
                println!("thread {number} {what}: {}", self.describe(&view));
                self.show_source(&view.spot);
            }
            Err(e) => println!("thread {number} {what}, but I can't say where: {e}"),
        }
    }

    /// `add_item (cart=0x7f12a0400040, price=250) at shop.c:12`
    fn describe(&self, view: &View) -> String {
        let spot = &view.spot;
        let Some(name) = &spot.function else { return spot.place() };
        if view.frame.signal {
            return name.to_string();
        }
        if spot.line == 0 {
            return format!("{name}{}", spot.place());
        }
        let arguments = self.dbg.values().map_or(Vec::new(), |values| {
            values
                .variables(view)
                .iter()
                .filter(|v| v.argument)
                .map(|v| format!("{}={}", v.name, values.show_short(&v.value)))
                .collect()
        });
        format!("{name} ({}) at {}", arguments.join(", "), spot.place())
    }

    /// The line itself, and the one before it.
    fn show_source(&mut self, spot: &Spot) {
        if spot.line == 0 {
            return;
        }
        let Ok(source) = std::fs::read(&spot.file) else { return };
        let newer = |l: &Loaded| {
            l.image.path == spot.image
                && std::fs::metadata(&spot.file)
                    .and_then(|m| m.modified())
                    .is_ok_and(|m| l.image.modified.is_some_and(|i| m > i))
        };
        if self.dbg.images.list.iter().any(newer) && self.warned.insert(spot.file.clone()) {
            println!("(careful: {} was changed after the program was built)", spot.file.display());
        }
        let source = String::from_utf8_lossy(&source);
        for (i, text) in source
            .lines()
            .enumerate()
            .skip((spot.line as usize).saturating_sub(2))
            .take(2.min(spot.line as usize))
        {
            let mark = if i + 1 == spot.line as usize { "->" } else { "  " };
            println!("{mark} {:>4}  {text}", i + 1);
        }
    }
}

pub fn register_list(r: &Regs) -> [(&'static str, u64); 17] {
    [
        ("rax", r.rax),
        ("rbx", r.rbx),
        ("rcx", r.rcx),
        ("rdx", r.rdx),
        ("rsi", r.rsi),
        ("rdi", r.rdi),
        ("rbp", r.rbp),
        ("rsp", r.rsp),
        ("r8", r.r8),
        ("r9", r.r9),
        ("r10", r.r10),
        ("r11", r.r11),
        ("r12", r.r12),
        ("r13", r.r13),
        ("r14", r.r14),
        ("r15", r.r15),
        ("rip", r.rip),
    ]
}
