mod marker;

pub use marker::MARKER_STREAM;

use crate::Volume;
use crate::check::{Repair, Severity, check};
use crate::error::{Error, Result};
use crate::mft::{AttributeType, resident_attribute, well_known};

const VOLUME_IS_DIRTY: u16 = 0x0001;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirtyOrigin {
    Clean,
    InterruptedMntrSession,
    Foreign,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Session {
    pub origin: DirtyOrigin,
    pub repaired: usize,
    pub unrepaired: Vec<String>,
    pub left_for_chkdsk: usize,
}

impl Session {
    pub fn was_dirty(&self) -> bool {
        self.origin != DirtyOrigin::Clean
    }
}

impl Volume {
    pub fn begin_session(&self) -> Result<Session> {
        let health = self.health()?;
        health.writable().map_err(Error::ReadOnly)?;
        let fingerprint = self.journal_fingerprint()?;
        let origin = match (health.dirty, self.session_marker()? == Some(fingerprint)) {
            (false, _) => DirtyOrigin::Clean,
            (true, true) => DirtyOrigin::InterruptedMntrSession,
            (true, false) => DirtyOrigin::Foreign,
        };
        let mut session = Session { origin, repaired: 0, unrepaired: Vec::new(), left_for_chkdsk: 0 };
        if session.was_dirty() {
            let report = check(self)?;
            if !report.is_clean() {
                return Err(Error::ReadOnly(format!("the volume is marked dirty and the consistency check found {} errors; run chkdsk on Windows", report.errors())));
            }
            let leaks: Vec<_> = report.findings.iter().filter(|f| f.severity == Severity::Leak).collect();
            let allowed = |f: &&&crate::check::Finding| session.origin == DirtyOrigin::InterruptedMntrSession || !destroys_data(f.repair.as_ref());
            let (safe, withheld): (Vec<_>, Vec<_>) = leaks.iter().partition(allowed);
            let repaired = self.repair(safe.into_iter().copied())?;
            session.repaired = repaired.applied;
            session.unrepaired = repaired.skipped;
            session.left_for_chkdsk = withheld.len();
        }
        self.transaction(|v| v.mark_open(fingerprint))?;
        self.sync()?;
        Ok(session)
    }

    pub fn end_session(&self, session: &Session) -> Result<()> {
        self.sync()?;
        self.transaction(|v| v.mark_closed(session.left_for_chkdsk > 0))?;
        self.sync()?;
        Ok(())
    }

    pub fn mark_open(&self, fingerprint: u64) -> Result<()> {
        self.require_transaction()?;
        self.write_session_marker(fingerprint)?;
        self.barrier();
        self.set_dirty(true)
    }

    pub fn mark_closed(&self, keep_dirty: bool) -> Result<()> {
        self.require_transaction()?;
        if !keep_dirty {
            self.set_dirty(false)?;
        }
        self.barrier();
        self.remove_session_marker()
    }

    pub fn is_dirty(&self) -> Result<bool> {
        Ok(self.volume_flags()? & VOLUME_IS_DIRTY != 0)
    }

    fn volume_flags(&self) -> Result<u16> {
        let record = self.record(well_known::VOLUME)?;
        let slot = record.slot(AttributeType::VOLUME_INFORMATION, &[])?.ok_or(Error::NotFound)?;
        let value = attribute_value(record.bytes(), slot.offset);
        Ok(u16::from_le_bytes([value[0x0A], value[0x0B]]))
    }

    fn set_dirty(&self, dirty: bool) -> Result<()> {
        let mut record = self.record(well_known::VOLUME)?;
        let slot = record.slot(AttributeType::VOLUME_INFORMATION, &[])?.ok_or(Error::NotFound)?;
        let mut value = attribute_value(record.bytes(), slot.offset);
        let flags = u16::from_le_bytes([value[0x0A], value[0x0B]]);
        let updated = if dirty { flags | VOLUME_IS_DIRTY } else { flags & !VOLUME_IS_DIRTY };
        if updated == flags {
            return Ok(());
        }
        value[0x0A..0x0C].copy_from_slice(&updated.to_le_bytes());
        record.replace_attribute(&slot, resident_attribute(AttributeType::VOLUME_INFORMATION, &[], &value, false))?;
        self.write_record(&record)
    }
}

fn destroys_data(repair: Option<&Repair>) -> bool {
    matches!(repair, Some(Repair::Orphan { .. } | Repair::DropName { .. } | Repair::ReleaseExtension { .. }))
}

fn attribute_value(bytes: &[u8], offset: usize) -> Vec<u8> {
    let length = u32::from_le_bytes(bytes[offset + 0x10..offset + 0x14].try_into().unwrap()) as usize;
    let start = offset + u16::from_le_bytes([bytes[offset + 0x14], bytes[offset + 0x15]]) as usize;
    bytes[start..start + length].to_vec()
}
