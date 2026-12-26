use std::fmt;

/// Something that the person at the prompt should read. The debugger goes on after it.
#[derive(Debug)]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<gimli::Error> for Error {
    fn from(e: gimli::Error) -> Self {
        Error(format!("damaged debug information: {e}"))
    }
}

impl From<object::Error> for Error {
    fn from(e: object::Error) -> Self {
        Error(format!("damaged file: {e}"))
    }
}

/// `Err` with a formatted message.
#[macro_export]
macro_rules! fail {
    ($($text:tt)*) => { return Err($crate::error::Error(format!($($text)*))) };
}
