//! A small storage engine, made for learning. The book explains it: Part V of "A Cloud From Scratch".
#![forbid(unsafe_code)]

mod crc;
pub mod disk;
pub mod page;
pub mod simple;
