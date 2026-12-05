use crate::directory::Namespace;
use crate::error::{Error, Result};

const WIN32_FORBIDDEN: &[u16] = &[b'"' as u16, b'*' as u16, b':' as u16, b'<' as u16, b'>' as u16, b'?' as u16, b'\\' as u16, b'|' as u16];

pub fn validate_name(name: &str) -> Result<Vec<u16>> {
    let units: Vec<u16> = name.encode_utf16().collect();
    if units.is_empty() || name == "." || name == ".." {
        return Err(Error::InvalidName(format!("{name:?} is reserved")));
    }
    if units.len() > 255 {
        return Err(Error::InvalidName(format!("{} UTF-16 units exceeds 255", units.len())));
    }
    if units.iter().any(|&u| u == 0 || u == b'/' as u16) {
        return Err(Error::InvalidName("contains NUL or '/'".into()));
    }
    Ok(units)
}

pub fn namespace_for(units: &[u16]) -> Namespace {
    let trailing = units.last().is_some_and(|&u| u == b' ' as u16 || u == b'.' as u16);
    let forbidden = units.iter().any(|&u| u < 0x20 || WIN32_FORBIDDEN.contains(&u));
    if trailing || forbidden { Namespace::Posix } else { Namespace::Win32 }
}
