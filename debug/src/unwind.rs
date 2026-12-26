//! Who called me? And who called them?
//!
//! For each address in the code, the compiler wrote down how to undo everything that the function has done to the
//! stack and the registers so far. We follow these rules from one frame to the next.

use crate::error::{Error, Result};
use crate::expression::{Context, Registers, evaluate_number};
use crate::image::{CallerRules, Images, Reader};
use crate::process::{Process, Regs, Tid};
use gimli::{CfaRule, Register, RegisterRule, UnwindContext, UnwindSection};
use std::rc::Rc;

pub const RSP: usize = 7;
pub const RIP: usize = 16;
/// rbx, rbp, r12 to r15: a function must leave these as it found them. All others may change in a call.
const KEPT: [usize; 6] = [3, 6, 12, 13, 14, 15];
const MOST_FRAMES: usize = 10_000;

#[derive(Debug, Clone)]
pub struct Frame {
    pub pc: u64,
    /// Where the stack pointer was before the call. It's different for every frame that's alive, and stays the same
    /// for as long as the frame lives. So it's also the frame's name.
    pub cfa: Option<u64>,
    pub registers: Registers,
    /// xmm0 to xmm15, only in the newest frame.
    pub vectors: Option<Rc<[u128; 16]>>,
    /// Not a real function: here the kernel has called a signal handler.
    pub signal: bool,
    /// `pc` is the address behind a call, not that of an instruction that's about to run.
    pub caller: bool,
    /// Nothing says who called this function, but what's on the stack looks like it.
    pub guessed: bool,
}

pub fn in_dwarf_order(r: &Regs) -> Registers {
    [
        r.rax, r.rdx, r.rcx, r.rbx, r.rsi, r.rdi, r.rbp, r.rsp, r.r8, r.r9, r.r10, r.r11, r.r12, r.r13,
        r.r14, r.r15, r.rip,
    ]
    .map(Some)
}

/// All frames of a thread, the newest first. If the list isn't complete, the second result says why.
// ANCHOR: callers
pub fn callers(p: &Process, images: &Images, tid: Tid) -> Result<(Vec<Frame>, Option<String>)> {
    let registers = in_dwarf_order(&p.regs(tid)?);
    let mut frame = Frame {
        pc: registers[RIP].unwrap_or(0),
        cfa: None,
        registers,
        vectors: p.vector_registers(tid).ok().map(Rc::new),
        signal: false,
        caller: false,
        guessed: false,
    };
    let mut frames: Vec<Frame> = Vec::new();
    loop {
        let result = undo(p, images, &mut frame, frames.is_empty());
        let last = frames.last().map(|f: &Frame| (f.cfa, f.signal));
        // The stack grows down, so each caller is higher up. Only a signal handler may have a stack of its own.
        let wrong = matches!(last, Some((Some(below), false)) if frame.cfa.is_some_and(|cfa| cfa <= below));
        let from_signal = frame.signal;
        frames.push(frame);
        if wrong {
            return Ok((frames, Some("the stack looks damaged".into())));
        }
        if frames.len() == MOST_FRAMES {
            return Ok((frames, Some(format!("there are more than {MOST_FRAMES}"))));
        }
        match result {
            Err(e) => return Ok((frames, Some(e.to_string()))),
            Ok(None) => return Ok((frames, None)),
            // The kernel interrupts anywhere, so behind a signal the address is an instruction that hasn't run yet.
            Ok(Some(registers)) => {
                frame = Frame {
                    pc: registers[RIP].unwrap_or(0),
                    cfa: None,
                    registers,
                    vectors: None,
                    signal: false,
                    caller: !from_signal,
                    guessed: false,
                }
            }
        }
    }
}
// ANCHOR_END: callers

/// Only the newest frame, with the registers of its caller.
pub fn newest(p: &Process, images: &Images, tid: Tid) -> Result<(Frame, Option<Registers>)> {
    let registers = in_dwarf_order(&p.regs(tid)?);
    let mut frame = Frame {
        pc: registers[RIP].unwrap_or(0),
        cfa: None,
        registers,
        vectors: None,
        signal: false,
        caller: false,
        guessed: false,
    };
    let caller = undo(p, images, &mut frame, true)?;
    Ok((frame, caller))
}

/// Fills in the frame's address, and returns the registers of its caller. `None` means that nobody called it.
fn undo(p: &Process, images: &Images, frame: &mut Frame, first: bool) -> Result<Option<Registers>> {
    let at = if frame.caller { frame.pc.wrapping_sub(1) } else { frame.pc };
    let Some((loaded, at)) = images.find(at) else {
        if first && p.read(frame.pc, &mut [0]).is_err() {
            // The program jumped to nowhere, most likely by calling a bad pointer. Then it hasn't touched the stack.
            let rsp = frame.registers[RSP].unwrap_or(0);
            let mut registers = frame.registers;
            registers[RIP] = Some(p.read_u64(rsp)?);
            registers[RSP] = Some(rsp.wrapping_add(8));
            frame.cfa = registers[RSP];
            return Ok(Some(registers));
        }
        return Err(Error(format!(
            "{:#x} doesn't belong to any file, so nothing says who called it",
            frame.pc
        )));
    };
    let rules = &loaded.image.rules;
    if let Some(eh_frame) = &rules.eh_frame
        && let Some(result) = apply(eh_frame, rules, at, p, loaded.bias, frame)
    {
        return result;
    }
    if let Some(result) = apply(&rules.debug_frame, rules, at, p, loaded.bias, frame) {
        return result;
    }
    // The C library leaves out the rules where a thread is started, and hand-written code may have none at all. If the
    // newest function hasn't used the stack yet, the way back is right on top. We only believe it if there's a call.
    let rsp = frame.registers[RSP].unwrap_or(0);
    if first
        && let Ok(back) = p.read_u64(rsp)
        && is_behind_call(p, images, back)
    {
        let mut registers = frame.registers;
        registers[RIP] = Some(back);
        registers[RSP] = Some(rsp.wrapping_add(8));
        frame.cfa = registers[RSP];
        frame.guessed = true;
        return Ok(Some(registers));
    }
    Err(Error("nothing says who called this function".into()))
}

fn is_behind_call(p: &Process, images: &Images, addr: u64) -> bool {
    let mut before = [0; 7];
    if images.find(addr).is_none() || p.read(addr.wrapping_sub(7), &mut before).is_err() {
        return false;
    }
    // e8 and 4 bytes: call a fixed address. ff /2: call what a register or a place in memory says.
    before[2] == 0xe8 || [0, 1, 3, 4, 5].iter().any(|&i| before[i] == 0xff && before[i + 1] >> 3 & 7 == 2)
}

fn rules_at<S: UnwindSection<Reader>>(
    section: &S,
    rules: &CallerRules,
    at: u64,
) -> Option<gimli::FrameDescriptionEntry<Reader>>
where
    S::Offset: gimli::UnwindOffset<usize>,
{
    section.fde_for_address(&rules.bases, at, S::cie_from_offset).ok()
}

/// `None` if this section doesn't know the address.
// ANCHOR: apply
fn apply<S: UnwindSection<Reader>>(
    section: &S,
    rules: &CallerRules,
    at: u64,
    p: &Process,
    bias: u64,
    frame: &mut Frame,
) -> Option<Result<Option<Registers>>>
where
    S::Offset: gimli::UnwindOffset<usize>,
{
    let fde = rules_at(section, rules, at)?;
    let mut context = UnwindContext::new();
    let row = fde.unwind_info_for_address(section, &rules.bases, &mut context, at).ok()?;
    let encoding = fde.cie().encoding();
    frame.signal = fde.is_signal_trampoline();
    let old = frame.registers;
    let known =
        Context { process: p, registers: &old, vectors: None, unit: None, cfa: None, frame_base: None, bias };

    Some((|| {
        let lost = |n: usize| Error(format!("register {n} is lost, and with it the way to the caller"));
        let get = |r: Register| old.get(r.0 as usize).copied().flatten();
        let cfa = match row.cfa() {
            CfaRule::RegisterAndOffset { register, offset } => {
                get(*register).ok_or_else(|| lost(register.0 as usize))?.wrapping_add_signed(*offset)
            }
            CfaRule::Expression(e) => evaluate_number(e.get(section)?, encoding, &known, None)?,
        };
        frame.cfa = Some(cfa);

        let mut new: Registers = [None; 17];
        for (n, value) in new.iter_mut().enumerate() {
            *value = match row.register(Register(n as u16)) {
                None if n == RSP => Some(cfa),
                None if KEPT.contains(&n) => old[n], // no rule: the function hasn't touched it
                None | Some(RegisterRule::Undefined) => None,
                Some(RegisterRule::SameValue) => old[n],
                Some(RegisterRule::Offset(o)) => p.read_u64(cfa.wrapping_add_signed(o)).ok(),
                Some(RegisterRule::ValOffset(o)) => Some(cfa.wrapping_add_signed(o)),
                Some(RegisterRule::Register(r)) => get(r),
                Some(RegisterRule::Expression(e)) => {
                    evaluate_number(e.get(section)?, encoding, &known, Some(cfa))
                        .and_then(|a| p.read_u64(a))
                        .ok()
                }
                Some(RegisterRule::ValExpression(e)) => {
                    evaluate_number(e.get(section)?, encoding, &known, Some(cfa)).ok()
                }
                Some(RegisterRule::Constant(c)) => Some(c),
                _ => None,
            };
        }
        // The very first function of a thread says that its return address is undefined, or it's 0.
        if matches!(row.register(Register(RIP as u16)), Some(RegisterRule::Undefined)) || new[RIP] == Some(0)
        {
            return Ok(None);
        }
        if new[RIP].is_none() {
            return Err(Error("the stack can't be read".into()));
        }
        Ok(Some(new))
    })())
}
// ANCHOR_END: apply
