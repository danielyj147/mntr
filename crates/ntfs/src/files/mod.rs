mod create;
mod data;
mod duplicated;
mod metadata;
mod names;
mod remove;
mod rename;
mod security;
mod time;

pub use create::Kind;
pub use duplicated::{Duplicated, duplicated_of};
pub use metadata::Times;
pub use names::{namespace_for, validate_name};
pub(crate) use security::InheritedSecurity;
pub use time::nt_now;

use crate::Volume;
use crate::error::{Error, Result};

pub(crate) const I30: [u16; 4] = ['$' as u16, 'I' as u16, '3' as u16, '0' as u16];

impl Volume {
    pub(crate) fn require_transaction(&self) -> Result<()> {
        if self.disk.is_staging() { Ok(()) } else { Err(Error::ReadOnly("metadata changes must run inside Volume::transaction".into())) }
    }
}
