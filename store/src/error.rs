use crate::page::PageNo;
use std::fmt;
use std::io;
use std::sync::Arc;

#[derive(Clone, Debug)]
pub enum Error {
    /// Linux or the disk couldn't do it.
    Io(Arc<io::Error>),
    /// This page isn't what it should be. Page 0 also stands for the log.
    Damaged(PageNo),
    /// The key or the value
    TooLong,
    /// Saving has failed before. Nobody knows what's on the disk now, so nothing is written until it's opened again.
    Broken,
    /// Another program has it open, or this one has, a second time.
    InUse,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Error {
        Error::Io(Arc::new(e))
    }
}

/// Two errors from the disk are the same if they're of the same kind.
impl PartialEq for Error {
    fn eq(&self, other: &Error) -> bool {
        match (self, other) {
            (Error::Io(a), Error::Io(b)) => a.kind() == b.kind(),
            (Error::Damaged(a), Error::Damaged(b)) => a == b,
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Damaged(PageNo(0)) => {
                write!(f, "this isn't a store, or its beginning is damaged, or its log is damaged or missing")
            }
            Error::Damaged(PageNo(no)) => write!(f, "page {no} is damaged"),
            Error::TooLong => write!(f, "the key or the value is too long"),
            Error::Broken => write!(f, "saving has failed before. Open the store again"),
            Error::InUse => write!(f, "the store is open already"),
        }
    }
}

impl std::error::Error for Error {}
