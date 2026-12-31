//! A compact binary format for anything that [serde] can serialize.
//!
//! It only contains the values, not their names or types, so both sides must have the same
//! types. Numbers take fewer bytes the smaller they are. [`from_bytes`] accepts anything:
//! bytes that make no sense are an error, and never use up the memory.
//!
//! ```
//! use l2_net::wire;
//!
//! let bytes = wire::to_bytes(&(1000_u32, "hi", Some(true))).unwrap();
//! assert_eq!(bytes.len(), 2 + 3 + 2);
//! let (number, text, option): (u32, String, Option<bool>) = wire::from_bytes(&bytes).unwrap();
//! assert_eq!((number, text.as_str(), option), (1000, "hi", Some(true)));
//! ```

mod reader;
mod writer;

use std::fmt;

use serde::{Deserialize, Serialize};

pub use reader::Reader;
pub use writer::Writer;

#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the data ends too early")]
    TooShort,
    #[error("there is something after the end of the data")]
    TooLong,
    #[error("the data makes no sense")]
    Invalid,
    /// The type needs to know what is in the data, or how long it is.
    #[error("the binary format does not support this type")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}

impl serde::ser::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::Other(message.to_string())
    }
}

impl serde::de::Error for Error {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self::Other(message.to_string())
    }
}

pub fn to_bytes<T: Serialize + ?Sized>(value: &T) -> Result<Vec<u8>, Error> {
    let mut writer = Writer::default();
    value.serialize(&mut writer)?;
    Ok(writer.into_bytes())
}

/// All of the bytes must belong to the value.
pub fn from_bytes<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, Error> {
    let mut reader = Reader::new(bytes);
    let value = T::deserialize(&mut reader)?;
    match reader.is_empty() {
        true => Ok(value),
        false => Err(Error::TooLong),
    }
}

#[cfg(test)]
mod tests;
