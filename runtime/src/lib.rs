//! A small async runtime, made for learning. The book explains it: Part III of "A Cloud From Scratch".
#![deny(unsafe_op_in_unsafe_fn)]
#![cfg_attr(every_order, allow(dead_code, unused_imports))]

mod blocking;
mod channel;
mod idle;
pub mod net;
mod queue;
mod reactor;
mod scheduler;
pub mod simple;
mod sync;
mod sys;
mod task;
#[cfg(test)]
mod tests;
mod time;
mod turns;

pub use blocking::unblock;
pub use channel::{Closed, Receiver, Sender, channel};
pub use scheduler::{Builder, block_on, spawn};
pub use task::{JoinError, JoinHandle};
pub use time::{Elapsed, Sleep, sleep, sleep_until, timeout};
pub use turns::{Either, race, yield_now};
