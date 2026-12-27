//! A small async runtime, made for learning. The book explains it: Part III of "A Cloud From Scratch".
#![deny(unsafe_op_in_unsafe_fn)]

pub mod simple;
mod sys;
#[allow(dead_code)] // for now
mod queue;
#[allow(dead_code)]
mod sync;
#[allow(dead_code)]
mod task;
#[cfg(test)]
mod tests;
