use std::fmt;

#[derive(Debug)]
pub enum FsError {
    NotFound,
    Exists,
    NotADirectory,
    IsADirectory,
    NotEmpty,
    NoSpace(String),
    ReadOnly(String),
    TooLarge(String),
    Unsupported(String),
    InvalidName(String),
    NoAttribute,
    Stale,
    Io(String),
}

pub type FsResult<T> = Result<T, FsError>;

impl FsError {
    pub fn errno(&self) -> i32 {
        match self {
            FsError::NotFound => 2,
            FsError::Exists => 17,
            FsError::NotADirectory => 20,
            FsError::IsADirectory => 21,
            FsError::NotEmpty => 66,
            FsError::NoSpace(_) => 28,
            FsError::ReadOnly(_) => 30,
            FsError::TooLarge(_) => 27,
            FsError::Unsupported(_) => 45,
            FsError::InvalidName(_) => 22,
            FsError::NoAttribute => 93,
            FsError::Stale => 70,
            FsError::Io(_) => 5,
        }
    }
}

impl From<ntfs::Error> for FsError {
    fn from(error: ntfs::Error) -> Self {
        match error {
            ntfs::Error::NotFound => FsError::NotFound,
            ntfs::Error::Exists => FsError::Exists,
            ntfs::Error::NotADirectory => FsError::NotADirectory,
            ntfs::Error::IsADirectory => FsError::IsADirectory,
            ntfs::Error::NotEmpty => FsError::NotEmpty,
            ntfs::Error::NoSpace(why) => FsError::NoSpace(why),
            ntfs::Error::ReadOnly(why) => FsError::ReadOnly(why),
            ntfs::Error::TooLarge(why) => FsError::TooLarge(why),
            ntfs::Error::Unsupported(why) => FsError::Unsupported(why),
            ntfs::Error::InvalidName(why) => FsError::InvalidName(why),
            other @ (ntfs::Error::Io(_) | ntfs::Error::Corrupt(_)) => FsError::Io(other.to_string()),
        }
    }
}

impl fmt::Display for FsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FsError::NoSpace(why) | FsError::ReadOnly(why) | FsError::TooLarge(why) | FsError::Unsupported(why) | FsError::InvalidName(why) | FsError::Io(why) => {
                write!(f, "{why} (errno {})", self.errno())
            }
            other => write!(f, "{other:?} (errno {})", self.errno()),
        }
    }
}

impl std::error::Error for FsError {}
