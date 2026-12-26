//! Breakpoints: one byte of the program, replaced by `int3`.

use crate::error::Result;
use crate::process::{Event, Process, Tid};

const INT3: u8 = 0xCC;

impl Process {
    /// The same address may be wanted twice, for instance by the user and by `finish`. So we count.
    // ANCHOR: set
    pub fn set_breakpoint(&mut self, addr: u64) -> Result<()> {
        if let Some((_, owners)) = self.patches.get_mut(&addr) {
            *owners += 1;
            return Ok(());
        }
        let mut byte = [0];
        self.read_raw(addr, &mut byte)?;
        self.write(addr, &[INT3])?;
        self.patches.insert(addr, (byte[0], 1));
        Ok(())
    }

    pub fn remove_breakpoint(&mut self, addr: u64) -> Result<()> {
        let Some((byte, owners)) = self.patches.get_mut(&addr) else { return Ok(()) };
        *owners -= 1;
        if *owners == 0 {
            let byte = *byte;
            self.patches.remove(&addr);
            self.write(addr, &[byte])?;
        }
        Ok(())
    }
    // ANCHOR_END: set

    /// Puts the original bytes back, but remembers the breakpoints.
    pub(crate) fn lift_all(&self) {
        for (&addr, &(byte, _)) in &self.patches {
            let _ = self.write(addr, &[byte]);
        }
    }

    pub(crate) fn restore_all(&self) {
        for &addr in self.patches.keys() {
            let _ = self.write(addr, &[INT3]);
        }
    }

    /// Nobody should ever see our `int3`.
    pub(crate) fn hide(&self, addr: u64, buf: &mut [u8]) {
        let Some(end) = addr.checked_add(buf.len() as u64) else { return };
        for (&at, &(byte, _)) in self.patches.range(addr..end) {
            buf[(at - addr) as usize] = byte;
        }
    }

    /// Runs the original instruction under a breakpoint, and leaves the breakpoint in place.
    // ANCHOR: step_over
    pub fn step_over(&mut self, tid: Tid, addr: u64) -> Result<Event> {
        let Some(&(byte, _)) = self.patches.get(&addr) else { return self.step(tid, false) };
        self.write(addr, &[byte])?;
        // The others stand still, or they could run past this place while the `int3` is missing.
        let event = self.step(tid, false)?;
        if self.patches.contains_key(&addr) && !self.ended {
            self.write(addr, &[INT3])?;
        }
        Ok(event)
    }
    // ANCHOR_END: step_over
}
