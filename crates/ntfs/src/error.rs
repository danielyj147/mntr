use std::fmt;
use std::io;

#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Corrupt(String),
    Unsupported(String),
    NotFound,
    NotADirectory,
    IsADirectory,
    NoSpace(String),
    Exists,
    NotEmpty,
    InvalidName(String),
    ReadOnly(String),
    TooLarge(String),
}

pub type Result<T> = std::result::Result<T, Error>;

pub fn corrupt<T>(what: impl Into<String>) -> Result<T> {
    Err(Error::Corrupt(what.into()))
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "i/o error: {e}"),
            Error::Corrupt(what) => write!(f, "corrupt volume: {what}"),
            Error::Unsupported(what) => write!(f, "unsupported: {what}"),
            Error::NotFound => write!(f, "not found"),
            Error::NotADirectory => write!(f, "not a directory"),
            Error::IsADirectory => write!(f, "is a directory"),
            Error::NoSpace(what) => write!(f, "no space: {what}"),
            Error::Exists => write!(f, "already exists"),
            Error::NotEmpty => write!(f, "directory not empty"),
            Error::InvalidName(why) => write!(f, "invalid name: {why}"),
            Error::ReadOnly(why) => write!(f, "read-only: {why}"),
            Error::TooLarge(why) => write!(f, "too large: {why}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
