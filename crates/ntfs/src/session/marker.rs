use crate::Volume;
use crate::error::{Error, Result};
use crate::mft::{AttributeType, well_known};

const JOURNAL_HEAD: usize = 8192;

pub const MARKER_STREAM: &str = "mntr.session";

fn marker_name() -> Vec<u16> {
    MARKER_STREAM.encode_utf16().collect()
}

impl Volume {
    pub fn journal_fingerprint(&self) -> Result<u64> {
        let log = self.inode(well_known::LOG_FILE)?;
        let mut head = vec![0u8; JOURNAL_HEAD];
        let read = self.read_data(&log, &[], 0, &mut head)?;
        Ok(head[..read].iter().fold(0xcbf2_9ce4_8422_2325u64, |hash, &byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3)))
    }

    pub(crate) fn session_marker(&self) -> Result<Option<u64>> {
        let root = self.inode(well_known::ROOT)?;
        let Some(stream) = root.stream(AttributeType::DATA, &marker_name())? else { return Ok(None) };
        let mut value = [0u8; 8];
        if stream.read(&self.disk, self.cluster_size(), 0, &mut value)? != 8 {
            return Ok(None);
        }
        Ok(Some(u64::from_le_bytes(value)))
    }

    pub(crate) fn write_session_marker(&self, fingerprint: u64) -> Result<()> {
        let root = self.inode(well_known::ROOT)?.base.reference();
        self.write_stream(root, &marker_name(), 0, &fingerprint.to_le_bytes())
    }

    pub(crate) fn remove_session_marker(&self) -> Result<()> {
        let root = self.inode(well_known::ROOT)?.base.reference();
        match self.remove_stream(root, &marker_name()) {
            Err(Error::NotFound) => Ok(()),
            other => other,
        }
    }
}
