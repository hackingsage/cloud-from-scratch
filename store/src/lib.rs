//! A small storage engine, made for learning. The book explains it: Part V of "A Cloud From Scratch".
//!
//! ```no_run
//! # fn main() -> Result<(), store::Error> {
//! let store = store::Store::open("shop.db")?;
//! let mut tx = store.write()?;
//! tx.set(b"balance:arul", b"400")?;
//! tx.set(b"balance:mira", b"100")?;
//! tx.commit()?; // both or none, and on the disk when it returns
//!
//! let view = store.read()?; // from now on, always the same state
//! for entry in view.range(&b"balance:"[..]..) {
//!     let (key, value) = entry?;
//!     println!("{key:?}: {value:?}");
//! }
//! # Ok(()) }
//! ```
#![forbid(unsafe_code)]

pub mod check;
pub mod crc;
pub mod disk;
pub mod error;
mod log;
mod node;
pub mod page;
mod pages;
pub mod resp;
pub mod simple;
mod store;
pub mod tree;

pub use error::Error;
pub use store::{Options, Saving, Store, Tx, View};
