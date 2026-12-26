//! The commands, and what they print.

use crate::debugger::{Debugger, Stop};
use crate::error::Result;
use crate::fail;
use crate::place::{Place, number};
use crate::process::{Regs, signal_name};
use iced_x86::{Decoder, DecoderOptions, Formatter, GasFormatter, Instruction};

const HELP: &[(&str, &str)] = &[
    ("run", "start the program, or let it go on"),
    ("continue", "go on until something happens"),
    ("stepi", "one instruction"),
    ("break PLACE", "stop there. A place is FUNCTION, FILE:LINE or *ADDRESS"),
    ("breakpoints", "list them"),
    ("delete N", "remove breakpoint N"),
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
}

impl Session {
    pub fn new(dbg: Debugger) -> Session {
        Session { dbg }
    }

    pub fn greet(&mut self) {
        if let Ok(p) = self.dbg.process() {
            println!("joined process {}, {} thread{}", p.pid, p.threads.len(), if p.threads.len() == 1 { "" } else { "s" });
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
            "si" => Some("stepi"),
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
            Some("break") => {
                let point = self.dbg.add_point(Place::parse(rest)?)?;
                println!("breakpoint {} at {}", point.number, point.addrs.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", "));
            }
            Some("breakpoints") => {
                for p in &self.dbg.points {
                    println!("{}  {:?}  {}", p.number, p.place, p.addrs.iter().map(|a| format!("{a:#x}")).collect::<Vec<_>>().join(", "));
                }
            }
            Some("delete") => self.dbg.delete_point(number(rest)? as usize)?,
            Some("registers") => {
                for (name, value) in register_list(&self.dbg.process()?.regs(self.dbg.current)?) {
                    println!("{name:<4}{:<20}{value}", format!("  {value:#x}"));
                }
            }
            Some("memory") => {
                let Some((addr, count)) = rest.split_once(char::is_whitespace) else { fail!("usage: memory ADDRESS COUNT") };
                let addr = self.address(addr)?;
                let mut bytes = vec![0; number(count.trim())?.min(1 << 20) as usize];
                self.dbg.process()?.read(addr, &mut bytes)?;
                for (i, row) in bytes.chunks(16).enumerate() {
                    let hex: Vec<String> = row.iter().map(|b| format!("{b:02x}")).collect();
                    let text: String = row.iter().map(|&b| if (32..127).contains(&b) { b as char } else { '.' }).collect();
                    println!("{:#x}: {:<47}  {text}", addr.wrapping_add(i as u64 * 16), hex.join(" "));
                }
            }
            Some("disassemble") => {
                let addr = if rest.is_empty() { self.dbg.process()?.regs(self.dbg.current)?.rip } else { self.address(rest)? };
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
        let number = self.dbg.process().ok().and_then(|p| p.threads.get(&self.dbg.current)).map_or(0, |t| t.number);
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
            Stop::Done => "stopped".into(),
        };
        let rip = self.dbg.process().and_then(|p| p.regs(self.dbg.current)).map_or(0, |r| r.rip);
        println!("thread {number} {what}: {rip:#x}");
    }
}

pub fn register_list(r: &Regs) -> [(&'static str, u64); 17] {
    [
        ("rax", r.rax), ("rbx", r.rbx), ("rcx", r.rcx), ("rdx", r.rdx), ("rsi", r.rsi), ("rdi", r.rdi), ("rbp", r.rbp), ("rsp", r.rsp),
        ("r8", r.r8), ("r9", r.r9), ("r10", r.r10), ("r11", r.r11), ("r12", r.r12), ("r13", r.r13), ("r14", r.r14), ("r15", r.r15), ("rip", r.rip),
    ]
}
