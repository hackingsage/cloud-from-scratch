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

/// A variable, and the way to a part of it: `*cart->prices[2]`
#[derive(Debug, Clone, PartialEq)]
pub struct Path {
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Field(String),
    Index(u64),
    /// Go where a pointer points.
    Follow,
}

impl Path {
    pub fn parse(text: &str) -> Result<Path> {
        let mut rest = text.trim();
        let mut stars = 0;
        while let Some(r) = rest.strip_prefix('*') {
            (rest, stars) = (r.trim_start(), stars + 1);
        }
        let word = |s: &str| s.find(|c: char| !c.is_alphanumeric() && c != '_').unwrap_or(s.len());
        let end = word(rest);
        if end == 0 {
            fail!("{text:?} isn't a variable, such as cart, *cart, cart->owner or cart->prices[2]");
        }
        let name = rest[..end].to_string();
        rest = rest[end..].trim_start();
        let mut steps = Vec::new();
        while !rest.is_empty() {
            if let Some(r) = rest.strip_prefix('[') {
                let Some((index, r)) = r.split_once(']') else { fail!("a ] is missing") };
                steps.push(Step::Index(number(index.trim())?));
                rest = r.trim_start();
                continue;
            }
            if let Some(r) = rest.strip_prefix("->") {
                steps.push(Step::Follow);
                rest = r.trim_start();
            } else if let Some(r) = rest.strip_prefix('.') {
                rest = r.trim_start();
            } else {
                fail!("I don't understand {rest:?}. I can follow ., ->, [2] and *, but not calculate");
            }
            let end = word(rest);
            if end == 0 {
                fail!("a field's name is missing at the end of {text:?}");
            }
            steps.push(Step::Field(rest[..end].into()));
            rest = rest[end..].trim_start();
        }
        steps.extend(std::iter::repeat_n(Step::Follow, stars)); // in C, a star in front comes last
        Ok(Path { name, steps })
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
