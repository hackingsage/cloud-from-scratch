//! What kind of thing a variable is, as the compiler wrote it down.

use crate::image::{Image, Images, Reader};
use crate::lines::{Die, attribute, follow, name_of};
use gimli::{AttributeValue, UnitOffset};
use std::collections::HashMap;

/// A type, by its place in the debug information. Types can contain themselves, through pointers, so we look at one
/// level at a time and never build the whole thing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TypeRef {
    /// Index in `Images::list`
    pub image: usize,
    pub unit: usize,
    pub die: UnitOffset,
    /// `int a[2][3]` is one entry with two sizes. This is how many of them we've already gone through.
    pub dimension: usize,
}

#[derive(Debug, Clone)]
pub struct Member {
    pub name: String,
    pub ty: Option<TypeRef>,
    pub offset: u64,
    /// For bit fields: the first bit, counted from `offset`, and how many.
    pub bits: Option<(u64, u64)>,
}

#[derive(Debug, Clone)]
pub enum Kind {
    Integer {
        size: u64,
        signed: bool,
    },
    Character {
        size: u64,
        signed: bool,
    },
    Boolean {
        size: u64,
    },
    Float {
        size: u64,
        format: Format,
    },
    Pointer(Option<TypeRef>),
    Struct {
        size: u64,
        members: Vec<Member>,
    },
    Enum {
        size: u64,
        signed: bool,
        names: Vec<(i128, String)>,
    },
    /// `None` if nobody knows how many.
    Array {
        element: TypeRef,
        count: Option<u64>,
    },
    Function,
    Void,
    Unknown(String),
}

/// `long double` and `_Float128` both take 16 bytes, and mean something completely different by them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Format {
    Ieee,
    X87,
}

/// Where to find types and global variables by name.
#[derive(Default)]
pub struct Names {
    pub structs: HashMap<String, (usize, UnitOffset)>,
    pub variables: HashMap<String, Vec<(usize, UnitOffset)>>,
}

impl Names {
    pub fn read(image: &Image) -> Names {
        let mut names = Names::default();
        for (number, unit) in image.units.iter().enumerate() {
            let mut entries = unit.entries();
            let mut more = matches!(entries.next_dfs(), Ok(Some(_))); // the unit itself
            while more {
                let Ok(Some(die)) =
                    (if entries.depth() == 0 { entries.next_dfs() } else { entries.next_sibling() })
                else {
                    break;
                };
                more = die.depth() >= 1;
                let declared_only = die.attr_value(gimli::DW_AT_declaration).is_some();
                match die.tag() {
                    gimli::DW_TAG_structure_type
                    | gimli::DW_TAG_union_type
                    | gimli::DW_TAG_enumeration_type
                        if !declared_only =>
                    {
                        if let Some(name) = name_of(&image.dwarf, &image.units, number, die) {
                            names.structs.entry(name).or_insert((number, die.offset()));
                        }
                    }
                    gimli::DW_TAG_variable if die.attr_value(gimli::DW_AT_location).is_some() => {
                        if let Some(name) = name_of(&image.dwarf, &image.units, number, die) {
                            names.variables.entry(name).or_default().push((number, die.offset()));
                        }
                    }
                    _ => {}
                }
            }
        }
        names
    }
}

fn unsigned(die: &Die, name: gimli::DwAt) -> Option<u64> {
    die.attr_value(name)?.udata_value()
}

/// A constant of an enum, or a size, can be negative.
fn any_number(value: &AttributeValue<Reader>) -> Option<i128> {
    match value {
        AttributeValue::Udata(n) => Some(*n as i128),
        AttributeValue::Data1(n) => Some(*n as i128),
        AttributeValue::Data2(n) => Some(*n as i128),
        AttributeValue::Data4(n) => Some(*n as i128),
        AttributeValue::Data8(n) => Some(*n as i128),
        other => other.sdata_value().map(|n| n as i128),
    }
}

impl Images {
    pub fn die(&self, t: TypeRef) -> Option<Die> {
        self.list.get(t.image)?.image.units.get(t.unit)?.entry(t.die).ok()
    }

    /// What the `DW_AT_type` of an entry leads to. No type means `void`.
    pub fn type_of(&self, image: usize, unit: usize, die: &Die) -> Option<TypeRef> {
        let units = &self.list.get(image)?.image.units;
        let (unit, value) = attribute(units, unit, die, gimli::DW_AT_type)?;
        let (unit, die) = follow(units, unit, &value)?;
        Some(TypeRef { image, unit, die: die.offset(), dimension: 0 })
    }

    /// Goes through everything that only gives a type another name or a promise, such as `typedef` and `const`.
    fn plain(&self, mut t: TypeRef) -> Option<(TypeRef, Die)> {
        for _ in 0..64 {
            let die = self.die(t)?;
            match die.tag() {
                gimli::DW_TAG_typedef
                | gimli::DW_TAG_const_type
                | gimli::DW_TAG_volatile_type
                | gimli::DW_TAG_restrict_type
                | gimli::DW_TAG_atomic_type => {
                    t = self.type_of(t.image, t.unit, &die)?;
                }
                _ => return Some((t, die)),
            }
        }
        None
    }

    // ANCHOR: kind
    pub fn kind(&self, t: Option<TypeRef>) -> Kind {
        let Some((t, die)) = t.and_then(|t| self.plain(t)) else { return Kind::Void };
        let size = unsigned(&die, gimli::DW_AT_byte_size).unwrap_or(0);
        match die.tag() {
            gimli::DW_TAG_base_type => match die.attr_value(gimli::DW_AT_encoding) {
                Some(AttributeValue::Encoding(gimli::DW_ATE_signed)) => Kind::Integer { size, signed: true },
                Some(AttributeValue::Encoding(gimli::DW_ATE_unsigned)) => {
                    Kind::Integer { size, signed: false }
                }
                Some(AttributeValue::Encoding(gimli::DW_ATE_signed_char)) => {
                    Kind::Character { size, signed: true }
                }
                Some(AttributeValue::Encoding(gimli::DW_ATE_unsigned_char | gimli::DW_ATE_UTF)) => {
                    Kind::Character { size, signed: false }
                }
                Some(AttributeValue::Encoding(gimli::DW_ATE_boolean)) => Kind::Boolean { size },
                Some(AttributeValue::Encoding(gimli::DW_ATE_float)) => {
                    let x87 = self.name(t, &die).is_some_and(|n| n.contains("long double"));
                    Kind::Float { size, format: if x87 { Format::X87 } else { Format::Ieee } }
                }
                _ => Kind::Unknown("a kind of number that I don't know".into()),
            },
            gimli::DW_TAG_pointer_type => Kind::Pointer(self.type_of(t.image, t.unit, &die)),
            gimli::DW_TAG_subroutine_type => Kind::Function,
            gimli::DW_TAG_enumeration_type => {
                let children = self.children(t);
                let names: Vec<_> = children
                    .iter()
                    .filter(|c| c.tag() == gimli::DW_TAG_enumerator)
                    .filter_map(|c| {
                        Some((any_number(&c.attr_value(gimli::DW_AT_const_value)?)?, self.name(t, c)?))
                    })
                    .collect();
                Kind::Enum { size, signed: names.iter().any(|(n, _)| *n < 0), names }
            }
            gimli::DW_TAG_array_type => self.array(t, &die),
            gimli::DW_TAG_structure_type | gimli::DW_TAG_union_type => {
                if die.attr_value(gimli::DW_AT_declaration).is_some() {
                    // Only "there is such a struct". Another file may say what's in it.
                    let found = self.name(t, &die).and_then(|name| self.struct_named(&name));
                    return found
                        .map_or(Kind::Unknown("a struct whose content isn't described".into()), |t| {
                            self.kind(Some(t))
                        });
                }
                let members = self
                    .children(t)
                    .iter()
                    .filter(|c| c.tag() == gimli::DW_TAG_member)
                    .map(|c| self.member(t, c))
                    .collect();
                Kind::Struct { size, members }
            }
            _ => Kind::Unknown("a type that I don't know".into()),
        }
    }
    // ANCHOR_END: kind

    fn member(&self, t: TypeRef, c: &Die) -> Member {
        let mut offset = unsigned(c, gimli::DW_AT_data_member_location).unwrap_or(0);
        let mut bits = None;
        if let Some(count) = unsigned(c, gimli::DW_AT_bit_size) {
            let mut first = 0;
            if let Some(n) = unsigned(c, gimli::DW_AT_data_bit_offset) {
                first = n; // from the start of the struct
            } else if let Some(n) = unsigned(c, gimli::DW_AT_bit_offset) {
                // DWARF 4 counts from the other end: how many bits are *above* it, in a number of this size.
                let size = unsigned(c, gimli::DW_AT_byte_size)
                    .or_else(|| self.size(self.type_of(t.image, t.unit, c)))
                    .unwrap_or(0);
                first =
                    (offset.saturating_add(size)).saturating_mul(8).saturating_sub(n.saturating_add(count));
            }
            if first != 0 || c.attr_value(gimli::DW_AT_data_bit_offset).is_some() {
                offset = first / 8;
            }
            bits = Some((first % 8, count));
        }
        Member {
            name: self.name(t, c).unwrap_or_default(),
            ty: self.type_of(t.image, t.unit, c),
            offset,
            bits,
        }
    }

    fn array(&self, t: TypeRef, die: &Die) -> Kind {
        let sizes: Vec<Option<u64>> = self
            .children(t)
            .iter()
            .filter(|c| c.tag() == gimli::DW_TAG_subrange_type)
            .map(|c| {
                if let Some(count) = unsigned(c, gimli::DW_AT_count) {
                    return Some(count);
                }
                // shortcut: arrays whose size is only known while the program runs have an expression here
                let last = any_number(&c.attr_value(gimli::DW_AT_upper_bound)?)?;
                // An empty array ends at -1, in 32 or 64 bits.
                Some(if last == u32::MAX as i128 || last == u64::MAX as i128 {
                    0
                } else {
                    u64::try_from(last + 1).ok()?
                })
            })
            .collect();
        let element = if t.dimension + 1 < sizes.len() {
            Some(TypeRef { dimension: t.dimension + 1, ..t })
        } else {
            self.type_of(t.image, t.unit, die)
        };
        match element {
            Some(element) => Kind::Array { element, count: sizes.get(t.dimension).copied().flatten() },
            None => Kind::Unknown("an array of nothing".into()),
        }
    }

    /// `None` if nobody knows. With `int m[n][n]`, that's a normal thing, and a made-up size would lead to a wrong place.
    pub fn size(&self, t: Option<TypeRef>) -> Option<u64> {
        self.size_below(t, 0)
    }

    fn size_below(&self, t: Option<TypeRef>, depth: usize) -> Option<u64> {
        match self.kind(t) {
            Kind::Integer { size, .. }
            | Kind::Character { size, .. }
            | Kind::Boolean { size }
            | Kind::Float { size, .. }
            | Kind::Struct { size, .. }
            | Kind::Enum { size, .. } => Some(size),
            Kind::Pointer(_) => Some(8),
            Kind::Array { element, count } if depth < 16 => {
                count?.checked_mul(self.size_below(Some(element), depth + 1)?)
            }
            _ => None,
        }
    }

    fn name(&self, t: TypeRef, die: &Die) -> Option<String> {
        let image = &self.list.get(t.image)?.image;
        name_of(&image.dwarf, &image.units, t.unit, die)
    }

    fn children(&self, t: TypeRef) -> Vec<Die> {
        let mut found = Vec::new();
        let Some(unit) = self.list.get(t.image).and_then(|l| l.image.units.get(t.unit)) else { return found };
        let Ok(mut entries) = unit.entries_at_offset(t.die) else { return found };
        let Ok(Some(parent)) = entries.next_dfs() else { return found };
        let (depth, has) = (parent.depth(), parent.has_children());
        if !has {
            return found;
        }
        let mut next = entries.next_dfs().ok().flatten().cloned();
        while let Some(child) = next.filter(|c| c.depth() == depth + 1) {
            found.push(child);
            next = entries.next_sibling().ok().flatten().cloned();
        }
        found
    }

    fn struct_named(&self, name: &str) -> Option<TypeRef> {
        self.list.iter().enumerate().find_map(|(image, l)| {
            let &(unit, die) = l.image.names().structs.get(name)?;
            Some(TypeRef { image, unit, die, dimension: 0 })
        })
    }
}
