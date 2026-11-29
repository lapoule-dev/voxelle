// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Read errors.

/// Why a `.vdb` file cannot be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The source failed.
    Io(std::io::Error),
    /// The file does not start with the `.vdb` magic number.
    NotVdb,
    /// A file format version this reader does not read.
    UnsupportedVersion(u32),
    /// A grid, map or compression this reader does not read.
    Unsupported(String),
    /// The file ends before what it announces.
    Truncated {
        /// The byte offset where more was needed.
        at: u64,
    },
    /// The file contradicts itself.
    Corrupt(String),
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "i/o: {e}"),
            Error::NotVdb => write!(f, "not a .vdb file"),
            Error::UnsupportedVersion(v) => write!(f, "file format version {v} is not read (222 to 225 are)"),
            Error::Unsupported(s) => write!(f, "not supported: {s}"),
            Error::Truncated { at } => write!(f, "the file ends at byte {at}, before what it announces"),
            Error::Corrupt(s) => write!(f, "corrupt file: {s}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<voxelle::BuildError> for Error {
    fn from(e: voxelle::BuildError) -> Self {
        Error::Corrupt(e.to_string())
    }
}

pub(crate) fn corrupt<T>(s: impl Into<String>) -> Result<T> {
    Err(Error::Corrupt(s.into()))
}

/// A read result.
pub type Result<T> = core::result::Result<T, Error>;
