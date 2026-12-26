//! Runs the small programs with which the compiler says where something is.
//!
//! "The address is what's in register 6, plus 16" is such a program, for a machine with a stack. `gimli` knows its
//! instructions, and asks us for whatever only a debugger can know.

use crate::error::{Error, Result};
use crate::fail;
use crate::image::Reader;
use crate::process::Process;
use gimli::{Encoding, EvaluationResult, Expression, Piece, Register, UnitOffset, Value, ValueType};

/// All registers of a frame, in the order of DWARF. `None` is one whose value is lost.
pub type Registers = [Option<u64>; 17];

pub struct Context<'a> {
    pub process: &'a Process,
    pub registers: &'a Registers,
    /// xmm0 to xmm15, where numbers with a point are. Every call may overwrite them, so only the newest frame has them.
    pub vectors: Option<&'a [u128; 16]>,
    /// For numbers that say which type they have.
    pub unit: Option<&'a gimli::Unit<Reader>>,
    /// The frame's address: where the stack was before the call that made this frame.
    pub cfa: Option<u64>,
    /// What `DW_OP_fbreg` counts from.
    pub frame_base: Option<u64>,
    pub bias: u64,
}

impl Context<'_> {
    pub fn register(&self, r: Register) -> Option<u128> {
        match r.0 as usize {
            n @ 0..=16 => self.registers[n].map(u128::from),
            n @ 17..=32 => self.vectors.map(|v| v[n - 17]),
            _ => None,
        }
    }

    fn number_type(&self, offset: UnitOffset) -> Result<ValueType> {
        if offset.0 == 0 {
            return Ok(ValueType::Generic);
        }
        let entry = self.unit.ok_or_else(|| Error("a type without its unit".into()))?.entry(offset)?;
        ValueType::from_entry(&entry)?.ok_or_else(|| Error("a number of a type that I don't know".into()))
    }

    /// `bytes` as a number of this type.
    fn typed(&self, offset: UnitOffset, bytes: &[u8]) -> Result<Value> {
        let ty = self.number_type(offset)?;
        Ok(Value::parse(ty, Reader::new(bytes.into(), gimli::LittleEndian)).or_else(|_| {
            let mut all = [0; 8];
            let n = bytes.len().min(8);
            all[..n].copy_from_slice(&bytes[..n]);
            Value::Generic(u64::from_le_bytes(all)).convert(ty, u64::MAX)
        })?)
    }
}

// ANCHOR: evaluate
pub fn evaluate(
    expression: Expression<Reader>,
    encoding: Encoding,
    context: &Context,
    initial: Option<u64>,
) -> Result<Vec<Piece<Reader>>> {
    let lost = || Error("its value is lost".into());
    let mut machine = expression.evaluation(encoding);
    machine.set_max_iterations(10_000); // a damaged one could run in circles
    if let Some(value) = initial {
        machine.set_initial_value(value);
    }
    let mut state = machine.evaluate()?;
    loop {
        state = match state {
            EvaluationResult::Complete => return Ok(machine.result()),
            EvaluationResult::RequiresRegister { register, base_type } => {
                let value = context.register(register).ok_or_else(lost)?;
                machine.resume_with_register(context.typed(base_type, &value.to_le_bytes()[..8])?)?
            }
            EvaluationResult::RequiresMemory { address, size, base_type, .. } => {
                let mut bytes = [0; 8];
                context.process.read(address, &mut bytes[..size.min(8) as usize])?;
                machine.resume_with_memory(context.typed(base_type, &bytes)?)?
            }
            EvaluationResult::RequiresBaseType(offset) => {
                machine.resume_with_base_type(context.number_type(offset)?)?
            }
            EvaluationResult::RequiresFrameBase => {
                machine.resume_with_frame_base(context.frame_base.ok_or_else(lost)?)?
            }
            EvaluationResult::RequiresCallFrameCfa => {
                machine.resume_with_call_frame_cfa(context.cfa.ok_or_else(lost)?)?
            }
            EvaluationResult::RequiresRelocatedAddress(address) => {
                machine.resume_with_relocated_address(address.wrapping_add(context.bias))?
            }
            EvaluationResult::RequiresEntryValue(_) => return Err(lost()), // the register has been overwritten since the call
            EvaluationResult::RequiresTls(_) => fail!("each thread has its own, and I can't find those"),
            _ => fail!("described in a way that I don't know"),
        };
    }
}
// ANCHOR_END: evaluate

/// For expressions whose result is one plain number.
pub fn evaluate_number(
    expression: Expression<Reader>,
    encoding: Encoding,
    context: &Context,
    initial: Option<u64>,
) -> Result<u64> {
    match evaluate(expression, encoding, context, initial)?.as_slice() {
        [Piece { location: gimli::Location::Address { address }, .. }] => Ok(*address),
        [Piece { location: gimli::Location::Value { value }, .. }] => Ok(value.to_u64(u64::MAX)?),
        [Piece { location: gimli::Location::Register { register }, .. }] => context
            .registers
            .get(register.0 as usize)
            .copied()
            .flatten()
            .ok_or(Error("its value is lost".into())),
        _ => fail!("not a single number"),
    }
}
