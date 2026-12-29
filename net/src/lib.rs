//! A small TCP/IP stack behind a virtual network card, made for learning. The book explains it: Part IV of "A Cloud From
//! Scratch".
#![deny(unsafe_op_in_unsafe_fn)]

mod buffers;
#[allow(unsafe_code)]
pub mod card;
mod congestion;
pub mod connection;
pub mod host;
pub mod seq;
pub mod simple;
mod stack;
pub mod timing;
pub mod wire;

pub use stack::{Stack, TcpListener, TcpStream};
