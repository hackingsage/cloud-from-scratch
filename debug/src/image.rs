//! Which files does the program consist of, where in its memory are they, and what do they say about themselves?

use crate::error::{Error, Result};
use crate::fail;
use crate::lines::Lines;
use crate::process::Process;
use crate::types::Names;
use gimli::{EndianRcSlice, LittleEndian};
use object::{Object, ObjectSection, ObjectSegment, ObjectSymbol};
use std::cell::OnceCell;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub type Reader = EndianRcSlice<LittleEndian>;

pub struct Symbol {
    pub addr: u64,
    pub size: u64,
    pub name: Rc<str>,
    pub function: bool,
}

/// What the unwinder needs. The addresses are those in the file.
pub struct CallerRules {
    pub eh_frame: Option<gimli::EhFrame<Reader>>,
    pub index: Option<gimli::ParsedEhFrameHdr<Reader>>,
    pub debug_frame: gimli::DebugFrame<Reader>,
    pub bases: gimli::BaseAddresses,
}

/// One file: the program, or a library. All addresses in here are as the file knows them.
pub struct Image {
    pub path: PathBuf,
    pub dwarf: gimli::Dwarf<Reader>,
    pub units: Vec<gimli::Unit<Reader>>,
    pub lines: Lines,
    /// Sorted by address.
    pub symbols: Vec<Symbol>,
    pub rules: CallerRules,
    names: OnceCell<Names>,
    /// When the file was written, to compare it with its source.
    pub modified: Option<std::time::SystemTime>,
    /// (offset in the file, address) of each part that's loaded, both rounded down to 4 KiB
    parts: Vec<(u64, u64)>,
}

fn reader(bytes: &[u8]) -> Reader {
    EndianRcSlice::new(Rc::from(bytes), LittleEndian)
}

impl Image {
    pub fn open(file: &Path, name: &Path) -> Result<Image> {
        let bytes = std::fs::read(file).map_err(|e| Error(format!("can't read {}: {e}", name.display())))?;
        let mut image = Image::from_bytes(&bytes).map_err(|e| Error(format!("{}: {e}", name.display())))?;
        image.path = name.into();
        image.modified = std::fs::metadata(file).and_then(|m| m.modified()).ok();
        Ok(image)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Image> {
        let file = object::File::parse(bytes).map_err(|_| Error("not a program that I can read".into()))?;
        if file.architecture() != object::Architecture::X86_64
            || file.format() != object::BinaryFormat::Elf
            || !file.is_64()
        {
            fail!("not a 64-bit x86 program for Linux");
        }
        let section = |name: &str| -> Option<(u64, Reader)> {
            let section = file.section_by_name(name)?;
            Some((section.address(), reader(&section.uncompressed_data().ok()?)))
        };
        let data = |name: &str| section(name).map_or_else(|| reader(&[]), |(_, data)| data);
        let dwarf = gimli::Dwarf::load(|id| Ok::<_, Error>(data(id.name())))?;

        let mut bases = gimli::BaseAddresses::default();
        if let Some((addr, _)) = section(".text") {
            bases = bases.set_text(addr);
        }
        if let Some((addr, _)) = section(".got") {
            bases = bases.set_got(addr);
        }
        let eh_frame = section(".eh_frame").map(|(addr, data)| {
            bases = std::mem::take(&mut bases).set_eh_frame(addr);
            gimli::EhFrame::from(data)
        });
        let index = section(".eh_frame_hdr").and_then(|(addr, data)| {
            bases = std::mem::take(&mut bases).set_eh_frame_hdr(addr);
            gimli::EhFrameHdr::from(data).parse(&bases, 8).ok()
        });
        let mut debug_frame = gimli::DebugFrame::from(data(".debug_frame"));
        debug_frame.set_address_size(8);

        let mut symbols: Vec<Symbol> = file
            .symbols()
            .chain(file.dynamic_symbols())
            .filter(|s| {
                s.address() != 0 && matches!(s.kind(), object::SymbolKind::Text | object::SymbolKind::Data)
            })
            .filter_map(|s| {
                Some(Symbol {
                    addr: s.address(),
                    size: s.size(),
                    name: s.name().ok()?.into(),
                    function: s.kind() == object::SymbolKind::Text,
                })
            })
            .collect();
        symbols.sort_by_key(|s| s.addr);
        symbols.dedup_by(|a, b| a.addr == b.addr && a.name == b.name);

        // A damaged unit must not hide the others.
        let mut units = Vec::new();
        let mut headers = dwarf.units();
        while let Ok(Some(header)) = headers.next() {
            if let Ok(unit) = dwarf.unit(header) {
                units.push(unit);
            }
        }
        let parts = file.segments().map(|s| {
            let within = s.address() % 4096;
            (s.file_range().0.wrapping_sub(within), s.address() - within)
        });
        Ok(Image {
            path: PathBuf::new(),
            parts: parts.collect(),
            lines: Lines::read(&dwarf, &units),
            dwarf,
            units,
            symbols,
            rules: CallerRules { eh_frame, index, debug_frame, bases },
            names: OnceCell::new(),
            modified: None,
        })
    }

    /// Read when somebody asks for the first time.
    pub fn names(&self) -> &Names {
        self.names.get_or_init(|| Names::read(self))
    }

    /// The name of the function or variable at this address, and how far into it we are.
    pub fn symbol_at(&self, addr: u64) -> Option<(&Symbol, u64)> {
        let end = self.symbols.partition_point(|s| s.addr <= addr);
        // Several names can belong to one address, and some symbols have no size.
        self.symbols[..end]
            .iter()
            .rev()
            .take(16)
            .map(|s| (s, addr - s.addr))
            .find(|(s, into)| *into < s.size.max(1))
    }
}

pub struct Loaded {
    pub image: Rc<Image>,
    /// What to add to an address in the file, to get the one in the program's memory.
    pub bias: u64,
    low: u64,
    high: u64,
}

#[derive(Default)]
pub struct Images {
    pub list: Vec<Loaded>,
}

impl Images {
    /// Only the file, for a program that isn't running yet.
    pub fn of_file(path: &Path) -> Result<Images> {
        let image = Rc::new(Image::open(path, path)?);
        Ok(Images { list: vec![Loaded { image, bias: 0, low: 0, high: u64::MAX }] })
    }

    // ANCHOR: load
    pub fn load(p: &Process) -> Result<Images> {
        let maps = std::fs::read_to_string(format!("/proc/{}/maps", p.alive()))
            .map_err(|e| Error(format!("can't see what's loaded: {e}")))?;
        // If somebody compiles the program again while it runs, Linux adds this to the name of the old file. That can
        // happen between any two of these lines.
        let undeleted = |name: &str| name.strip_suffix(" (deleted)").unwrap_or(name).to_string();
        let program = undeleted(
            &std::fs::read_link(format!("/proc/{}/exe", p.alive())).unwrap_or_default().to_string_lossy(),
        );
        let mut list: Vec<Loaded> = Vec::new();
        let mut last = "";
        for line in maps.lines() {
            // 7f12a0400000-7f12a0428000 r--p 00000000 fd:01 1234      /usr/lib64/libc.so.6
            let mut words = line.splitn(6, ' ');
            let (Some(range), Some(_), Some(offset), Some(_), Some(inode), Some(name)) =
                (words.next(), words.next(), words.next(), words.next(), words.next(), words.next())
            else {
                continue;
            };
            let name = name.trim_start();
            let hex = |s: &str| u64::from_str_radix(s, 16).unwrap_or(0);
            let Some((low, high)) = range.split_once('-').map(|(a, b)| (hex(a), hex(b))) else { continue };
            if name == last {
                if let Some(l) =
                    list.last_mut().filter(|l| l.image.path.as_os_str() == undeleted(name).as_str())
                {
                    l.high = high;
                }
                continue;
            }
            last = name;
            let image = if name == "[vdso]" {
                // Linux puts this small library into every process. There's no file, but it's in memory as a whole.
                let mut bytes = vec![0; (high - low) as usize];
                p.read(low, &mut bytes).and_then(|_| Image::from_bytes(&bytes)).map(|mut i| {
                    i.path = name.into();
                    i
                })
            } else if undeleted(name) == program {
                // This link still leads to the right file if somebody has compiled the program again.
                Image::open(Path::new(&format!("/proc/{}/exe", p.alive())), Path::new(&program))
            } else if name.starts_with('/')
                && std::fs::metadata(name).is_ok_and(|m| m.ino().to_string() == inode)
            {
                Image::open(Path::new(name), Path::new(name))
            } else {
                continue; // not a file, or not the same file any more
            };
            let Ok(image) = image else { continue }; // fonts and other data are mapped too
            let Some(&(_, addr)) = image.parts.iter().find(|(at, _)| *at == hex(offset)) else { continue };
            list.push(Loaded { image: Rc::new(image), bias: low.wrapping_sub(addr), low, high });
        }
        Ok(Images { list })
    }
    // ANCHOR_END: load

    /// The file that an address belongs to, and the address as that file knows it.
    pub fn find(&self, addr: u64) -> Option<(&Loaded, u64)> {
        self.list.iter().find(|l| (l.low..l.high).contains(&addr)).map(|l| (l, addr.wrapping_sub(l.bias)))
    }
}
