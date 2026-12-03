//! puh-username-finder: generate, rank and check short puh.gg usernames.
//!
//! The crate is split into small modules:
//!
//! * [`generator`] builds the candidate pool;
//! * [`ranking`] scores candidates and orders them deterministically;
//! * [`storage`] keeps candidates and results on disk;
//! * [`export`] writes the text lists and the CSV file;
//! * [`browser`] drives a Playwright sidecar that reads the signup page's
//!   visible validation feedback and classifies each candidate.
//!
//! The binary in `main.rs` is a thin terminal front end for these modules.

pub mod browser;
pub mod export;
pub mod generator;
pub mod ranking;
pub mod storage;

use std::fmt;
use std::io;

/// Everything that can go wrong in the library.
#[derive(Debug)]
pub enum Error {
    /// A file system operation failed; `context` says what was attempted.
    Io { context: String, source: io::Error },
    /// The requested configuration is not usable.
    Config(String),
    /// Stored data is unusable or inconsistent.
    Data(String),
    /// The browser automation could not be used.
    Browser(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { context, source } => write!(f, "{context}: {source}"),
            Error::Config(message) => write!(f, "{message}"),
            Error::Data(message) => write!(f, "{message}"),
            Error::Browser(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}

/// Result type used throughout the crate.
pub type Result<T> = std::result::Result<T, Error>;

/// Builds an [`Error::Io`] closure with a description of the failed step.
pub fn io_error(context: impl Into<String>) -> impl FnOnce(io::Error) -> Error {
    move |source| Error::Io {
        context: context.into(),
        source,
    }
}
