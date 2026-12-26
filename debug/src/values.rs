//! Variables: where is each one right now, and what's in it?

use crate::debugger::View;
use crate::error::{Error, Result};
use crate::expression::{Context, evaluate, evaluate_number};
use crate::fail;
use crate::image::{Images, Loaded, Reader};
use crate::lines::{Die, attribute, name_of};
use crate::place::{Path, Step};
use crate::process::Process;
use crate::types::{Format, Kind, TypeRef};
use gimli::{AttributeValue, Location, Piece};

/// Where a value is.
#[derive(Debug, Clone)]
pub enum Where {
    Memory(u64),
    /// Nowhere in memory: in registers, or worked out from them. `None` is a byte that nobody has any more.
    Bytes(Vec<Option<u8>>),
    /// Lost, with the reason.
    Gone(String),
}

#[derive(Debug, Clone)]
pub struct Value {
    pub ty: Option<TypeRef>,
    pub at: Where,
    pub bits: Option<(u64, u64)>,
}

pub struct Variable {
    pub name: String,
    pub value: Value,
    pub argument: bool,
}

pub struct Values<'a> {
    pub process: &'a Process,
    pub images: &'a Images,
    /// How many more single values this command may print. A limit for each array isn't enough: they can be nested.
    pub budget: std::cell::Cell<u32>,
}

pub const MOST_VALUES: u32 = 5000;

const MOST_ELEMENTS: u64 = 200;
const MOST_TEXT: u64 = 200;
const MOST_LEVELS: usize = 5;

impl Values<'_> {
    // ---- Finding variables ----

    /// All variables of a function, those of the innermost block first.
    // ANCHOR: variables
    pub fn variables(&self, view: &View) -> Vec<Variable> {
        let pc = if view.frame.caller { view.frame.pc.wrapping_sub(1) } else { view.frame.pc };
        let Some((loaded, at)) = self.images.find(pc) else { return Vec::new() };
        let Some(image) = self.images.list.iter().position(|l| std::ptr::eq(l, loaded)) else {
            return Vec::new();
        };
        let functions = loaded.image.lines.functions_at(at);
        let (Some(function), Some(real)) = (functions.get(view.depth), functions.last()) else {
            return Vec::new();
        };
        let unit = &loaded.image.units[function.unit];

        let mut context = Context {
            process: self.process,
            registers: &view.frame.registers,
            vectors: view.frame.vectors.as_deref(),
            unit: Some(unit),
            cfa: view.frame.cfa,
            frame_base: None,
            bias: loaded.bias,
        };
        if let Ok(die) = unit.entry(real.die)
            && let Some(expression) =
                self.expression(loaded, real.unit, die.attr_value(gimli::DW_AT_frame_base), at)
        {
            context.frame_base = evaluate_number(expression, unit.encoding(), &context, None).ok();
        }

        let mut blocks: Vec<(isize, Vec<Variable>)> = Vec::new();
        let Ok(mut entries) = unit.entries_at_offset(function.die) else { return Vec::new() };
        let mut skip_below = isize::MAX;
        let mut top = None;
        while let Ok(Some(die)) = entries.next_dfs() {
            let depth = die.depth();
            let top = *top.get_or_insert(depth);
            if depth <= top && die.offset() != function.die {
                break; // we've left the function
            }
            if depth > skip_below {
                continue;
            }
            skip_below = isize::MAX;
            match die.tag() {
                gimli::DW_TAG_lexical_block if !covers(loaded, function.unit, die, at) => skip_below = depth,
                gimli::DW_TAG_inlined_subroutine | gimli::DW_TAG_subprogram if depth > top => {
                    skip_below = depth
                }
                gimli::DW_TAG_variable | gimli::DW_TAG_formal_parameter => {
                    let Some(name) = name_of(&loaded.image.dwarf, &loaded.image.units, function.unit, die)
                    else {
                        continue;
                    };
                    if die.attr_value(gimli::DW_AT_declaration).is_some() {
                        continue; // `extern` inside of a function
                    }
                    let value = self.variable(image, function.unit, die, at, &context);
                    let variable =
                        Variable { name, value, argument: die.tag() == gimli::DW_TAG_formal_parameter };
                    match blocks.iter_mut().find(|(d, _)| *d == depth) {
                        Some((_, list)) => list.push(variable),
                        None => blocks.push((depth, vec![variable])),
                    }
                }
                _ => {}
            }
        }
        blocks.sort_by_key(|(depth, _)| -depth);
        blocks.into_iter().flat_map(|(_, list)| list).collect()
    }
    // ANCHOR_END: variables

    /// The expression that's valid at this address. In optimised code, there's a list of them.
    fn expression(
        &self,
        loaded: &Loaded,
        unit: usize,
        value: Option<AttributeValue<Reader>>,
        at: u64,
    ) -> Option<gimli::Expression<Reader>> {
        let value = value?;
        if let Some(e) = value.exprloc_value() {
            return Some(e);
        }
        let mut list = loaded.image.dwarf.attr_locations(&loaded.image.units[unit], value).ok()??;
        while let Some(entry) = list.next().ok()? {
            if entry.range.begin <= at && at < entry.range.end {
                return Some(entry.data);
            }
        }
        None
    }

    fn variable(&self, image: usize, unit: usize, die: &Die, at: u64, context: &Context) -> Value {
        let loaded = &self.images.list[image];
        let units = &loaded.image.units;
        let ty = self.images.type_of(image, unit, die);
        let size = self.images.size(ty).unwrap_or(0);
        let gone = |why: &str| Value { ty, at: Where::Gone(why.into()), bits: None };
        if let Some((_, constant)) = attribute(units, unit, die, gimli::DW_AT_const_value) {
            // The compiler found out that it always has this value, and never stores it.
            let number = constant.sdata_value().map(|n| n as u64).or(constant.udata_value());
            return match (number, constant) {
                (Some(n), _) if size <= 8 => {
                    Value { ty, at: Where::Bytes(known(&n.to_le_bytes()[..size as usize])), bits: None }
                }
                (_, AttributeValue::Block(b)) => Value { ty, at: Where::Bytes(known(b.bytes())), bits: None },
                _ => gone("optimized out"),
            };
        }
        let Some(expression) = self.expression(loaded, unit, die.attr_value(gimli::DW_AT_location), at)
        else {
            return gone("optimized out");
        };
        match evaluate(expression, units[unit].encoding(), context, None) {
            Ok(pieces) => Value { ty, at: self.assemble(&pieces, size as usize, context), bits: None },
            Err(e) if e.to_string().contains("each thread") => gone(&e.to_string()),
            Err(_) => gone("optimized out"),
        }
    }

    /// A value can be in one place, or in several pieces.
    // ANCHOR: assemble
    fn assemble(&self, pieces: &[Piece<Reader>], size: usize, context: &Context) -> Where {
        if let [Piece { location: Location::Address { address }, size_in_bits: None, .. }] = pieces {
            return Where::Memory(*address);
        }
        let mut bytes: Vec<Option<u8>> = Vec::new();
        for piece in pieces {
            let (bits, skip) = (piece.size_in_bits, piece.bit_offset.unwrap_or(0));
            if bits.is_some_and(|b| b % 8 != 0) || skip % 8 != 0 {
                return Where::Gone("optimized out".into());
            }
            let wanted = bits.map_or(size, |b| (b / 8) as usize).min(1 << 16);
            let mut part: Vec<Option<u8>> = match &piece.location {
                Location::Register { register } => match context.register(*register) {
                    Some(value) => known(&value.to_le_bytes()[..if register.0 > 16 { 16 } else { 8 }]),
                    None => Vec::new(),
                },
                Location::Address { address } => {
                    let mut buf = vec![0; wanted];
                    if self.process.read(*address, &mut buf).is_ok() { known(&buf) } else { Vec::new() }
                }
                Location::Value { value } => known(&number_bytes(value)),
                Location::Bytes { value } => known(value.bytes()),
                Location::Empty | Location::ImplicitPointer { .. } => Vec::new(),
            };
            part.drain(..((skip / 8) as usize).min(part.len()));
            part.resize(wanted, None);
            bytes.extend(part);
        }
        bytes.resize(size, None);
        if bytes.iter().all(|b| b.is_none()) {
            Where::Gone("optimized out".into())
        } else {
            Where::Bytes(bytes)
        }
    }
    // ANCHOR_END: assemble

    /// A variable by its name: first in the function, then in its file, then anywhere.
    fn named(&self, view: Option<&View>, name: &str) -> Result<Value> {
        let mut own_unit = None;
        if let Some(view) = view {
            if let Some(v) = self.variables(view).into_iter().find(|v| v.name == name) {
                return Ok(v.value);
            }
            if let Some((l, at)) = self.images.find(view.frame.pc) {
                own_unit = l.image.lines.functions_at(at).first().map(|f| (l as *const Loaded, f.unit));
            }
        }
        let mut best = None;
        for (image, l) in self.images.list.iter().enumerate() {
            for &(unit, offset) in l.image.names().variables.get(name).into_iter().flatten() {
                let own = own_unit == Some((l as *const Loaded, unit));
                if best.is_none() || own {
                    best = Some((image, unit, offset));
                }
            }
        }
        let Some((image, unit, offset)) = best else {
            let symbol = self.images.list.iter().any(|l| l.image.symbols.iter().any(|s| &*s.name == name));
            fail!(
                "{}",
                if symbol {
                    format!("nothing says what type {name} has")
                } else {
                    format!("there's no variable {name:?} here")
                }
            );
        };
        let loaded = &self.images.list[image];
        let die = loaded.image.units[unit].entry(offset)?;
        let context = Context {
            process: self.process,
            registers: &[None; 17],
            vectors: None,
            unit: Some(&loaded.image.units[unit]),
            cfa: None,
            frame_base: None,
            bias: loaded.bias,
        };
        Ok(self.variable(image, unit, &die, 0, &context))
    }

    // ---- Looking into a value ----

    /// `cart->prices[2]`
    // ANCHOR: select
    pub fn select(&self, view: Option<&View>, path: &Path) -> Result<Value> {
        let mut v = self.named(view, &path.name)?;
        for step in &path.steps {
            v = match (step, self.images.kind(v.ty)) {
                (Step::Field(name), Kind::Struct { members, .. }) => self
                    .field(&v, &members, name, 0)
                    .ok_or_else(|| Error(format!("there's no field {name:?} in it")))?,
                (Step::Field(name), Kind::Pointer(_)) => fail!("that's a pointer: use ->{name}"),
                (Step::Field(name), _) => fail!("only a struct can have a field {name:?}"),
                (Step::Index(i), Kind::Array { element, count }) => {
                    if count.is_some_and(|c| *i >= c) {
                        fail!("[{i}] is behind the end: there are {} elements", count.unwrap_or(0));
                    }
                    let size = self.element_size(Some(element))?;
                    part(&v, Some(element), i.saturating_mul(size), Some(size))
                }
                (Step::Index(i), Kind::Pointer(target)) => {
                    let base = self.pointer(&v)?;
                    Value {
                        ty: target,
                        at: Where::Memory(base.wrapping_add(i.wrapping_mul(self.element_size(target)?))),
                        bits: None,
                    }
                }
                (Step::Index(_), _) => fail!("only an array or a pointer can have an index"),
                (Step::Follow, Kind::Pointer(target)) => {
                    let to = self.pointer(&v)?;
                    match self.images.kind(target) {
                        Kind::Void => fail!("it points to {to:#x}, but nothing says what's there"),
                        _ => Value { ty: target, at: Where::Memory(to), bits: None },
                    }
                }
                (Step::Follow, Kind::Array { element, .. }) => {
                    part(&v, Some(element), 0, self.images.size(Some(element)))
                }
                (Step::Follow, _) => fail!("that isn't a pointer"),
            };
        }
        Ok(v)
    }
    // ANCHOR_END: select

    /// A field, also one of an unnamed struct inside of this one.
    fn field(&self, v: &Value, members: &[crate::types::Member], name: &str, depth: usize) -> Option<Value> {
        for m in members {
            let mut inner = part(v, m.ty, m.offset, self.images.size(m.ty));
            inner.bits = m.bits;
            if m.name == name {
                return Some(inner);
            }
            if m.name.is_empty()
                && depth < MOST_LEVELS
                && let Kind::Struct { members, .. } = self.images.kind(m.ty)
                && let Some(found) = self.field(&inner, &members, name, depth + 1)
            {
                return Some(found);
            }
        }
        None
    }

    fn element_size(&self, t: Option<TypeRef>) -> Result<u64> {
        self.images
            .size(t)
            .ok_or_else(|| Error("nothing says how large one element is, so I can't find this one".into()))
    }

    fn pointer(&self, v: &Value) -> Result<u64> {
        let to = self.number(v, 8)? as u64;
        if to == 0 {
            fail!("it's a null pointer");
        }
        Ok(to)
    }

    /// The bytes of a value, or an error that says why there are none.
    pub fn bytes(&self, v: &Value, size: u64) -> Result<Vec<u8>> {
        match &v.at {
            Where::Memory(addr) => {
                let mut buf = vec![0; size.min(1 << 24) as usize];
                self.process.read(*addr, &mut buf).map_err(|_| Error("unreadable".into()))?;
                Ok(buf)
            }
            Where::Bytes(b) => b
                .iter()
                .take(size as usize)
                .copied()
                .collect::<Option<Vec<u8>>>()
                .filter(|b| b.len() == size as usize)
                .ok_or(Error("optimized out".into())),
            Where::Gone(why) => fail!("{why}"),
        }
    }

    fn number(&self, v: &Value, size: u64) -> Result<u128> {
        let (first, count) = v.bits.unwrap_or((0, size.saturating_mul(8)));
        let bytes =
            self.bytes(v, if v.bits.is_some() { first.saturating_add(count).div_ceil(8) } else { size })?;
        let all = bytes.iter().take(16).rev().fold(0u128, |n, &b| n << 8 | b as u128) >> first;
        Ok(if count < 128 { all & ((1 << count) - 1) } else { all })
    }

    // ---- Printing ----

    pub fn show(&self, v: &Value) -> String {
        self.show_below(v, 0)
    }

    /// In one word, for the arguments of a function.
    pub fn show_short(&self, v: &Value) -> String {
        self.show_below(v, MOST_LEVELS)
    }

    // ANCHOR: show
    fn show_below(&self, v: &Value, level: usize) -> String {
        self.try_show(v, level).unwrap_or_else(|why| format!("<{why}>"))
    }

    fn try_show(&self, v: &Value, level: usize) -> Result<String> {
        let left = self.budget.get();
        if left == 0 {
            return Ok("...".into());
        }
        self.budget.set(left - 1);
        let signed = |raw: u128, size: u64| {
            let bits = v.bits.map_or(size.saturating_mul(8), |(_, n)| n).clamp(1, 128) as u32;
            (raw << (128 - bits)) as i128 >> (128 - bits)
        };
        Ok(match self.images.kind(v.ty) {
            Kind::Integer { size, signed: true } => signed(self.number(v, size)?, size).to_string(),
            Kind::Integer { size, .. } => self.number(v, size)?.to_string(),
            Kind::Character { size, signed: is_signed } => {
                let raw = self.number(v, size)?;
                let n = if is_signed { signed(raw, size) } else { raw as i128 };
                if size == 1 { format!("{n} '{}'", character(raw as u8, '\'')) } else { n.to_string() }
            }
            Kind::Boolean { size } => match self.number(v, size)? {
                0 => "false".into(),
                1 => "true".into(),
                n => n.to_string(),
            },
            Kind::Float { size, format } => float(&self.bytes(v, size)?, format),
            Kind::Pointer(target) => self.show_pointer(self.number(v, 8)? as u64, target),
            Kind::Enum { size, signed: is_signed, names } => {
                let raw = self.number(v, size)?;
                show_enum(if is_signed { signed(raw, size) } else { raw as i128 }, &names)
            }
            Kind::Struct { .. } | Kind::Array { .. }
                if level >= MOST_LEVELS && !matches!(v.at, Where::Gone(_)) =>
            {
                "{...}".into()
            }
            Kind::Struct { members, .. } => {
                if let Where::Gone(why) = &v.at {
                    fail!("{why}");
                }
                let show = |m: &crate::types::Member| {
                    let mut inner = part(v, m.ty, m.offset, self.images.size(m.ty));
                    inner.bits = m.bits;
                    let text = self.show_below(&inner, level + 1);
                    if m.name.is_empty() { text } else { format!("{} = {text}", m.name) }
                };
                format!("{{{}}}", members.iter().map(show).collect::<Vec<_>>().join(", "))
            }
            Kind::Array { element, count } => {
                if let Where::Gone(why) = &v.at {
                    fail!("{why}");
                }
                let Some(count) = count else { fail!("an array whose size I don't know") };
                if let Kind::Character { size: 1, .. } = self.images.kind(Some(element)) {
                    return Ok(quoted(
                        &self.bytes(&part(v, None, 0, Some(count.min(MOST_TEXT))), count.min(MOST_TEXT))?,
                        count > MOST_TEXT,
                    ));
                }
                let size = self.element_size(Some(element))?;
                let mut all: Vec<String> = Vec::new();
                for i in 0..count.min(MOST_ELEMENTS) {
                    if self.budget.get() == 0 {
                        break;
                    }
                    let one = part(v, Some(element), i.wrapping_mul(size), Some(size));
                    all.push(self.show_below(&one, level + 1));
                }
                if count > all.len() as u64 {
                    all.push(format!("... {} more", count - all.len() as u64));
                }
                format!("[{}]", all.join(", "))
            }
            Kind::Function => "a function".into(),
            Kind::Void => "nothing".into(),
            Kind::Unknown(what) => fail!("{what}"),
        })
    }
    // ANCHOR_END: show

    fn show_pointer(&self, to: u64, target: Option<TypeRef>) -> String {
        match self.images.kind(target) {
            Kind::Character { size: 1, .. } if to != 0 => {
                let mut text = Vec::new();
                let mut byte = [0];
                while text.len() < MOST_TEXT as usize {
                    if self.process.read(to.wrapping_add(text.len() as u64), &mut byte).is_err() {
                        if text.is_empty() {
                            return format!("{to:#x} <unreadable>");
                        }
                        break;
                    }
                    if byte[0] == 0 {
                        return format!("{to:#x} {}", quoted(&text, false));
                    }
                    text.push(byte[0]);
                }
                format!("{to:#x} {}", quoted(&text, true))
            }
            Kind::Function => {
                let name = self
                    .images
                    .find(to)
                    .and_then(|(l, at)| l.image.symbol_at(at))
                    .filter(|(s, into)| s.function && *into == 0);
                name.map_or(format!("{to:#x}"), |(s, _)| format!("{to:#x} <{}>", s.name))
            }
            _ => format!("{to:#x}"),
        }
    }
}

fn covers(loaded: &Loaded, unit: usize, die: &Die, at: u64) -> bool {
    let Ok(mut ranges) = loaded.image.dwarf.die_ranges(&loaded.image.units[unit], die) else { return false };
    while let Ok(Some(r)) = ranges.next() {
        if r.begin <= at && at < r.end {
            return true;
        }
    }
    false
}

/// A piece of a larger value.
fn part(v: &Value, ty: Option<TypeRef>, offset: u64, size: Option<u64>) -> Value {
    let at = match (&v.at, size) {
        (Where::Memory(addr), _) => Where::Memory(addr.wrapping_add(offset)),
        (Where::Bytes(b), Some(size)) => {
            let from = usize::try_from(offset).unwrap_or(usize::MAX).min(b.len());
            let to = from.saturating_add(usize::try_from(size).unwrap_or(usize::MAX)).min(b.len());
            Where::Bytes(b[from..to].to_vec())
        }
        (Where::Bytes(_), None) => Where::Gone("of an unknown size".into()),
        (gone, _) => gone.clone(),
    };
    Value { ty, at, bits: None }
}

fn known(bytes: &[u8]) -> Vec<Option<u8>> {
    bytes.iter().map(|&b| Some(b)).collect()
}

fn number_bytes(value: &gimli::Value) -> Vec<u8> {
    use gimli::Value::*;
    match *value {
        Generic(n) | U64(n) => n.to_le_bytes().into(),
        I64(n) => n.to_le_bytes().into(),
        // Smaller ones are only as large as they say. A larger variable would get invented bytes.
        I8(n) => n.to_le_bytes().into(),
        U8(n) => n.to_le_bytes().into(),
        I16(n) => n.to_le_bytes().into(),
        U16(n) => n.to_le_bytes().into(),
        I32(n) => n.to_le_bytes().into(),
        U32(n) => n.to_le_bytes().into(),
        F32(n) => n.to_le_bytes().into(),
        F64(n) => n.to_le_bytes().into(),
    }
}

fn character(b: u8, quote: char) -> String {
    match b {
        b'\n' => "\\n".into(),
        b'\t' => "\\t".into(),
        b'\r' => "\\r".into(),
        b'\\' => "\\\\".into(),
        b if b as char == quote => format!("\\{quote}"),
        32..127 => (b as char).to_string(),
        _ => format!("\\{b:03o}"),
    }
}

/// Text in quotes, up to its zero byte.
fn quoted(bytes: &[u8], cut: bool) -> String {
    let end = bytes.iter().position(|&b| b == 0);
    let text: String = bytes[..end.unwrap_or(bytes.len())].iter().map(|&b| character(b, '"')).collect();
    format!("\"{text}\"{}", if cut && end.is_none() { "..." } else { "" })
}

fn show_enum(n: i128, names: &[(i128, String)]) -> String {
    if let Some((_, name)) = names.iter().find(|(value, _)| *value == n) {
        return name.clone();
    }
    // Values such as 1, 2, 4, 8 are made to be combined.
    let flags = names.iter().all(|(v, _)| *v >= 0 && v.count_ones() <= 1);
    let mut rest = n;
    let mut parts: Vec<&str> = Vec::new();
    for (value, name) in names.iter().filter(|(v, _)| *v != 0) {
        if rest & value == *value {
            rest &= !value;
            parts.push(name);
        }
    }
    if !flags || parts.is_empty() {
        return n.to_string();
    }
    if rest != 0 {
        return format!("({} | unknown: {rest:#x})", parts.join(" | "));
    }
    format!("({})", parts.join(" | "))
}

fn float(bytes: &[u8], format: Format) -> String {
    fn show<T: std::fmt::Display + std::fmt::LowerExp>(value: T, size: f64) -> String {
        if size == 0.0 || !size.is_finite() || (1e-5..1e16).contains(&size.abs()) {
            format!("{value}")
        } else {
            format!("{value:e}")
        }
    }
    if let Ok(b) = <[u8; 4]>::try_from(bytes) {
        let f = f32::from_le_bytes(b);
        return show(f, f as f64);
    }
    if let Ok(b) = <[u8; 8]>::try_from(bytes) {
        let f = f64::from_le_bytes(b);
        return show(f, f);
    }
    let Ok(b) = <[u8; 16]>::try_from(bytes) else { return "<a size of number that I don't know>".into() };
    let all = u128::from_le_bytes(b);
    // Both have a sign, 15 bits of exponent, and digits. Only the x87 processor writes down the 1 in front of them.
    let (top, digits, places) = match format {
        Format::X87 => ((all >> 64) as u16, all & u64::MAX as u128, 63),
        Format::Ieee => {
            let top = (all >> 112) as u16;
            (top, all & ((1 << 112) - 1) | ((top & 0x7fff != 0) as u128) << 112, 112)
        }
    };
    let sign = if top >> 15 == 1 { "-" } else { "" };
    let raw = (top & 0x7fff) as i32;
    if raw == 0x7fff {
        return if digits & ((1 << places) - 1) == 0 { format!("{sign}inf") } else { "NaN".into() };
    }
    if digits == 0 {
        return format!("{sign}0");
    }
    // The value is digits / 2^places * 2^power. Rust has no type that's large enough for all of these.
    let power = raw.max(1) - 16383;
    let zeros = digits.trailing_zeros() as i32;
    if (-1022..=1023).contains(&power) {
        let shift = power - places + zeros;
        let f = (digits >> zeros) as f64 * 2f64.powi(shift / 2) * 2f64.powi(shift - shift / 2);
        let exact = 128 - digits.leading_zeros() as i32 - zeros <= 53;
        return format!("{}{sign}{}", if exact { "" } else { "about " }, show(f, f));
    }
    let log = (digits as f64).log10() + (power - places) as f64 * std::f64::consts::LOG10_2;
    format!("about {sign}{:.3}e{}", 10f64.powf(log - log.floor()), log.floor())
}
