//! From addresses to lines and functions, and back.
//!
//! The compiler writes two things that we need: a table that says which line each address belongs to, and a tree of
//! everything that has a name. `gimli` decodes both. What they mean is up to us.

use crate::image::Reader;
use gimli::{AttributeValue, DebuggingInformationEntry, Dwarf, Reader as _, Unit, UnitOffset};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type Die = DebuggingInformationEntry<Reader>;

const NO_FILE: u32 = u32::MAX;

/// "From this address on, it's this line."
#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    addr: u64,
    /// Index in `Lines::files`. `NO_FILE` marks the end of a piece of code.
    file: u32,
    /// 0 if the compiler doesn't know.
    line: u32,
    /// A good place for a breakpoint: the statement begins here.
    is_stmt: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub file: u32,
    pub line: u32,
    pub start: u64,
    pub end: u64,
    pub is_stmt: bool,
}

pub struct Function {
    pub name: Rc<str>,
    /// Where it begins.
    pub start: u64,
    /// Usually one. Optimised code can be in several pieces.
    pub ranges: Vec<(u64, u64)>,
    /// See `repair_beginnings`.
    maybe: Option<(u64, u64)>,
    /// Where it's written, as file and line.
    declared: Option<(u32, u32)>,
    pub unit: usize,
    pub die: UnitOffset,
    pub optimized: bool,
    /// If the compiler has copied it into another function: where the call was, as file and line.
    pub inlined_at: Option<(u32, u32)>,
    /// The function that it was copied into, as an index in `Lines::functions`.
    parent: Option<usize>,
    /// How many functions are around it.
    depth: usize,
}

impl Function {
    pub fn contains(&self, addr: u64) -> bool {
        self.ranges.iter().any(|&(low, high)| (low..high).contains(&addr))
    }
}

#[derive(Default)]
pub struct Lines {
    pub files: Vec<PathBuf>,
    rows: Vec<Row>,
    pub functions: Vec<Function>,
}

fn text(dwarf: &Dwarf<Reader>, unit: &Unit<Reader>, value: AttributeValue<Reader>) -> Option<String> {
    Some(dwarf.attr_string(unit, value).ok()?.to_string_lossy().ok()?.into_owned())
}

/// The entry that a reference leads to, with the number of its unit.
pub fn follow(units: &[Unit<Reader>], unit: usize, value: &AttributeValue<Reader>) -> Option<(usize, Die)> {
    let (unit, offset) = match value {
        AttributeValue::UnitRef(offset) => (unit, *offset),
        AttributeValue::DebugInfoRef(offset) => {
            let found =
                units.iter().enumerate().find_map(|(i, u)| Some((i, offset.to_unit_offset(&u.header)?)))?;
            // `to_unit_offset` accepts what lies behind the unit too, so check that it's inside.
            (found.0, found.1)
        }
        _ => return None,
    };
    Some((unit, units.get(unit)?.entry(offset).ok()?))
}

/// An attribute of this entry, or of the one that it's a copy of.
pub fn attribute(
    units: &[Unit<Reader>],
    unit: usize,
    die: &Die,
    name: gimli::DwAt,
) -> Option<(usize, AttributeValue<Reader>)> {
    let mut at = (unit, die.clone());
    for _ in 0..8 {
        if let Some(value) = at.1.attr_value(name) {
            return Some((at.0, value));
        }
        let next =
            at.1.attr_value(gimli::DW_AT_abstract_origin)
                .or_else(|| at.1.attr_value(gimli::DW_AT_specification))?;
        at = follow(units, at.0, &next)?;
    }
    None // damaged: they refer to each other in a circle
}

pub fn name_of(dwarf: &Dwarf<Reader>, units: &[Unit<Reader>], unit: usize, die: &Die) -> Option<String> {
    let (unit, value) = attribute(units, unit, die, gimli::DW_AT_name)?;
    text(dwarf, units.get(unit)?, value)
}

fn small(value: Option<AttributeValue<Reader>>) -> Option<u32> {
    match value? {
        AttributeValue::FileIndex(n) => u32::try_from(n).ok(),
        other => u32::try_from(other.udata_value()?).ok(),
    }
}

impl Lines {
    pub fn read(dwarf: &Dwarf<Reader>, units: &[Unit<Reader>]) -> Lines {
        let mut lines = Lines::default();
        let mut pieces: Vec<Vec<Row>> = Vec::new();
        let mut first_files: Vec<u32> = Vec::new();
        for (number, unit) in units.iter().enumerate() {
            first_files.push(lines.files.len() as u32);
            // Whatever a damaged table said before its damage may still be useful. So errors only end the loop.
            let _ = lines.read_table(dwarf, unit, &mut pieces);
            let _ = lines.read_functions(dwarf, units, number, &first_files);
        }
        // Address 0 means that the linker has thrown this piece away.
        pieces.retain(|p| p.first().is_some_and(|r| r.addr != 0));
        pieces.sort_by_key(|p| p[0].addr);
        lines.rows = pieces.concat();
        lines.rows.sort_by_key(|r| r.addr); // changes nothing, unless damaged pieces overlap
        lines.repair_beginnings();
        lines
    }

    /// GCC sometimes says that the first piece of an inlined function has no bytes at all, although it also says that the
    /// function begins right there. Then *maybe* the bytes up to the next address in the table belong to it. GDB always
    /// believes that. We only do if nobody else claims them, see `functions_at`.
    fn repair_beginnings(&mut self) {
        for f in self.functions.iter_mut().filter(|f| f.inlined_at.is_some() && !f.contains(f.start)) {
            let after = self.rows.partition_point(|r| r.addr <= f.start);
            f.maybe = self.rows.get(after).map(|r| (f.start, r.addr));
        }
    }

    // ANCHOR: read_table
    fn read_table(
        &mut self,
        dwarf: &Dwarf<Reader>,
        unit: &Unit<Reader>,
        pieces: &mut Vec<Vec<Row>>,
    ) -> gimli::Result<()> {
        let Some(program) = unit.line_program.clone() else { return Ok(()) };
        let first = self.files.len() as u32;
        let header = program.header().clone();
        let comp_dir = unit
            .comp_dir
            .as_ref()
            .and_then(|d| Some(d.to_string_lossy().ok()?.into_owned()))
            .unwrap_or_default();
        for i in 0..=header.file_names().len() as u64 {
            let mut path = PathBuf::from(&comp_dir);
            if let Some(file) = header.file(i) {
                if let Some(dir) = file.directory(&header).and_then(|d| text(dwarf, unit, d)) {
                    path.push(dir);
                }
                path.push(text(dwarf, unit, file.path_name()).unwrap_or_default());
            }
            self.files.push(path);
        }
        let mut rows = program.rows();
        let mut piece: Vec<Row> = Vec::new();
        while let Some((_, row)) = rows.next_row()? {
            let file = (row.file_index() <= header.file_names().len() as u64)
                .then(|| first + row.file_index() as u32);
            let end = row.end_sequence();
            piece.push(Row {
                addr: row.address(),
                file: if end { NO_FILE } else { file.unwrap_or(first) },
                line: row.line().and_then(|l| u32::try_from(l.get()).ok()).unwrap_or(0),
                is_stmt: row.is_stmt(),
            });
            if end {
                pieces.push(std::mem::take(&mut piece));
            }
        }
        Ok(())
    }
    // ANCHOR_END: read_table

    fn read_functions(
        &mut self,
        dwarf: &Dwarf<Reader>,
        units: &[Unit<Reader>],
        number: usize,
        first_files: &[u32],
    ) -> gimli::Result<()> {
        let (unit, first_file) = (&units[number], first_files[number]);
        let mut optimized = false;
        let mut around: Vec<(isize, usize)> = Vec::new(); // the functions that we're inside of: depth in the tree, and index
        let mut entries = unit.entries();
        while let Some(die) = entries.next_dfs()? {
            around.retain(|(depth, _)| *depth < die.depth());
            match die.tag() {
                gimli::DW_TAG_compile_unit => {
                    // "GNU C23 16.2.1 -mtune=generic -march=x86-64 -g -O2"
                    let producer = die
                        .attr_value(gimli::DW_AT_producer)
                        .and_then(|v| text(dwarf, unit, v))
                        .unwrap_or_default();
                    optimized = producer.split(' ').any(|w| w.starts_with("-O") && w != "-O0");
                }
                gimli::DW_TAG_subprogram | gimli::DW_TAG_inlined_subroutine => {
                    let mut ranges = Vec::new();
                    let Ok(mut iter) = dwarf.die_ranges(unit, die) else { continue };
                    while let Ok(Some(r)) = iter.next() {
                        if r.begin != 0 && r.begin < r.end {
                            ranges.push((r.begin, r.end));
                        }
                    }
                    let inlined = die.tag() == gimli::DW_TAG_inlined_subroutine;
                    let file = small(die.attr_value(gimli::DW_AT_call_file))
                        .map_or(NO_FILE, |f| first_file.saturating_add(f));
                    let start = match (die.attr_value(gimli::DW_AT_entry_pc), ranges.first()) {
                        (Some(AttributeValue::Addr(entry)), Some(_)) => entry,
                        (Some(AttributeValue::Addr(entry)), None) if inlined && entry != 0 => entry, // see repair_beginnings
                        (_, Some(first)) => first.0,
                        _ => continue, // only declared here, or it exists only in its inlined copies
                    };
                    let parent = around.last().map(|(_, i)| *i).filter(|_| inlined);
                    around.push((die.depth(), self.functions.len()));
                    self.functions.push(Function {
                        name: name_of(dwarf, units, number, die).unwrap_or_else(|| "?".into()).into(),
                        start,
                        ranges,
                        maybe: None,
                        declared: (|| {
                            let (_, line) = attribute(units, number, die, gimli::DW_AT_decl_line)?;
                            let (unit, file) = attribute(units, number, die, gimli::DW_AT_decl_file)?;
                            Some((
                                first_files.get(unit)?.checked_add(small(Some(file))?)?,
                                small(Some(line))?,
                            ))
                        })(),
                        unit: number,
                        die: die.offset(),
                        optimized,
                        inlined_at: inlined
                            .then(|| (file, small(die.attr_value(gimli::DW_AT_call_line)).unwrap_or(0))),
                        parent,
                        depth: parent.and_then(|p| self.functions.get(p)).map_or(0, |p| p.depth + 1),
                    });
                }
                _ => {}
            }
        }
        Ok(())
    }

    pub fn file(&self, number: u32) -> Option<&Path> {
        self.files.get(number as usize).map(|p| p.as_path())
    }

    // ANCHOR: line_at
    /// The line that an address belongs to.
    pub fn line_at(&self, addr: u64) -> Option<Line> {
        let after = self.rows.partition_point(|r| r.addr <= addr);
        let row = *self.rows[..after].last()?;
        if row.file == NO_FILE || row.line == 0 {
            return None;
        }
        // Several rows can have the same address. The last one counts, but one that begins a statement is better.
        let same = self.rows[..after].iter().rev().take_while(|r| r.addr == row.addr);
        let row = if row.is_stmt {
            row
        } else {
            same.copied().find(|r| r.is_stmt && r.file != NO_FILE && r.line != 0).unwrap_or(row)
        };
        let end = self.rows.get(after).map_or(u64::MAX, |r| r.addr);
        Some(Line { file: row.file, line: row.line, start: row.addr, end, is_stmt: row.is_stmt })
    }
    // ANCHOR_END: line_at

    /// The functions around an address. The innermost comes first, and the last one is real, not inlined.
    // ANCHOR: functions_at
    pub fn functions_at(&self, addr: u64) -> Vec<&Function> {
        let chain = |f: &Function| {
            let mut all = vec![f as *const Function];
            let mut parent = f.parent;
            while let Some(p) = parent.and_then(|p| self.functions.get(p)) {
                all.push(p);
                parent = p.parent;
            }
            all
        };
        let deepest = |covers: &dyn Fn(&Function) -> bool| {
            self.functions.iter().filter(|f| covers(f)).max_by_key(|f| f.depth)
        };
        let sure = deepest(&|f| f.contains(addr));
        // A repaired beginning only counts inside of the function that surely covers this address. If there are several,
        // the line decides: it belongs to the function that's written closest above it.
        let best = sure.map(|s| {
            let within = |f: &&Function| {
                f.maybe.is_some_and(|(low, high)| (low..high).contains(&addr))
                    && chain(f).contains(&(s as *const Function))
            };
            let Some(line) = self.line_at(addr) else { return s };
            let distance = |f: &&Function| {
                f.declared
                    .filter(|(file, at)| *file == line.file && *at <= line.line)
                    .map(|(_, at)| line.line - at)
            };
            self.functions
                .iter()
                .filter(within)
                .chain([s])
                .filter(|f| distance(f).is_some())
                .min_by_key(|f| (distance(f), usize::MAX - f.depth))
                .unwrap_or(s)
        });
        let mut found = Vec::new();
        let mut next = best;
        while let Some(f) = next {
            found.push(f);
            next = f.parent.and_then(|p| self.functions.get(p));
        }
        found
    }
    // ANCHOR_END: functions_at

    /// Where to stop in a function: its arguments must be in their places.
    // ANCHOR: entry
    pub fn entry(&self, f: &Function) -> u64 {
        let low = f.start;
        if f.optimized || f.inlined_at.is_some() {
            return low; // the arguments are described from the first instruction on
        }
        // Without optimisation, the first line of the table is only the preparation: it stores the arguments.
        let next = self.rows.partition_point(|r| r.addr <= low);
        match self.rows.get(next) {
            Some(row) if f.contains(row.addr) && row.file != NO_FILE => row.addr,
            _ => low,
        }
    }
    // ANCHOR_END: entry

    pub fn functions_named(&self, name: &str) -> Vec<&Function> {
        self.functions.iter().filter(|f| &*f.name == name).collect()
    }

    fn matches(&self, file: u32, name: &str) -> bool {
        self.file(file).is_some_and(|p| p.ends_with(name))
    }

    /// Where a line begins, or the next one that has code. The line that it really is comes first.
    // ANCHOR: addresses_of
    pub fn addresses_of(&self, name: &str, line: u32) -> Option<(u32, Vec<u64>)> {
        let good = |r: &&Row| r.is_stmt && r.file != NO_FILE && r.line >= line && self.matches(r.file, name);
        let line = self.rows.iter().filter(good).map(|r| r.line).min()?;
        // A `for` line has code in several places. One stop for each function is enough: where it begins.
        let mut found: Vec<(*const Function, u64)> = Vec::new();
        for row in self.rows.iter().filter(good).filter(|r| r.line == line) {
            let inner = self.functions_at(row.addr).first().copied();
            let key = inner.map_or(std::ptr::null(), |f| f as *const Function);
            if found.iter().any(|(k, _)| *k == key) {
                continue;
            }
            let addr = match inner {
                Some(f) if f.start == row.addr => self.entry(f),
                _ => row.addr,
            };
            found.push((key, addr));
        }
        Some((line, found.into_iter().map(|(_, addr)| addr).collect()))
    }
    // ANCHOR_END: addresses_of

    /// Every line that has code, for the tests.
    pub fn all_lines(&self) -> Vec<(u32, u32)> {
        let mut all: Vec<_> = self
            .rows
            .iter()
            .filter(|r| r.is_stmt && r.file != NO_FILE && r.line != 0)
            .map(|r| (r.file, r.line))
            .collect();
        all.sort();
        all.dedup();
        all
    }
}
