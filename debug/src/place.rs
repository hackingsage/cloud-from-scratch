//! What the user can name: places in the code, and addresses.

use crate::error::Result;
use crate::fail;

#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// `*0x401136`
    Address(u64),
    /// `shop.c:12`, or `12` for the file where the program stands
    Line(Option<String>, u32),
    Function(String),
}

impl std::fmt::Display for Place {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Place::Address(a) => write!(f, "*{a:#x}"),
            Place::Line(Some(file), line) => write!(f, "{file}:{line}"),
            Place::Line(None, line) => write!(f, "line {line}"),
            Place::Function(name) => write!(f, "function {name}"),
        }
    }
}

impl Place {
    pub fn parse(text: &str) -> Result<Place> {
        let text = text.trim();
        if let Some(address) = text.strip_prefix('*') {
            return Ok(Place::Address(number(address)?));
        }
        if let Some((file, line)) = text.rsplit_once(':') {
            return match line.parse() {
                Ok(line) if !file.is_empty() => Ok(Place::Line(Some(file.into()), line)),
                _ => fail!("{text:?} isn't FILE:LINE"),
            };
        }
        if let Ok(line) = text.parse() {
            return Ok(Place::Line(None, line));
        }
        if text.is_empty() || text.contains(char::is_whitespace) {
            fail!("a place is FUNCTION, FILE:LINE or *ADDRESS");
        }
        Ok(Place::Function(text.into()))
    }
}

/// `4198400` or `0x401000`
pub fn number(text: &str) -> Result<u64> {
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.or_else(|_| fail!("{text:?} isn't a number"))
}
