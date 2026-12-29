//! A small TCP/IP stack behind a virtual network card, made for learning. The book explains it: Part IV of "A Cloud From
//! Scratch".
#![deny(unsafe_op_in_unsafe_fn)]

#[allow(unsafe_code)]
pub mod card;
pub mod host;
pub mod seq;
pub mod simple;
pub mod wire;
