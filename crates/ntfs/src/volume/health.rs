use crate::disk::{apply_fixups, le16, le32, le64};
use crate::error::{Error, Result, corrupt};
use crate::mft::{AttributeType, well_known};
use crate::volume::Volume;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JournalState {
    Clean,
    Empty,
    NeedsReplay,
    FastStartup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HibernationState {
    NotHibernated,
    Hibernated,
}

#[derive(Debug, Clone)]
pub struct Health {
    pub label: String,
    pub version: (u8, u8),
    pub dirty: bool,
    pub journal: JournalState,
    pub hibernation: HibernationState,
}

const VOLUME_IS_DIRTY: u16 = 0x0001;
const RESTART_VOLUME_IS_CLEAN: u16 = 0x0002;
const NO_CLIENT: u16 = 0xFFFF;

impl Health {
    pub fn writable(&self) -> std::result::Result<(), String> {
        if self.hibernation == HibernationState::Hibernated {
            return Err("Windows is hibernated or used Fast Startup on this volume; shut Windows down fully (Shift+Shut Down) to allow writes".into());
        }
        if self.journal == JournalState::FastStartup {
            return Err("Windows Fast Startup left this volume's journal open; shut Windows down fully (Shift+Shut Down) to allow writes".into());
        }
        if self.journal == JournalState::NeedsReplay {
            return Err("the NTFS journal holds unreplayed changes; reconnect the drive to Windows and eject it cleanly".into());
        }
        Ok(())
    }
}

impl Volume {
    pub fn health(&self) -> Result<Health> {
        let volume = self.inode(well_known::VOLUME)?;
        let info = match volume.find(AttributeType::VOLUME_INFORMATION, &[])?.first() {
            Some(a) => a.resident_value()?.to_vec(),
            None => return corrupt("$Volume has no $VOLUME_INFORMATION"),
        };
        let label = match volume.find(AttributeType::VOLUME_NAME, &[])?.first() {
            Some(a) => {
                let raw = a.resident_value()?;
                String::from_utf16_lossy(&raw.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>())
            }
            None => String::new(),
        };
        Ok(Health { label, version: (info[8], info[9]), dirty: le16(&info, 0x0A)? & VOLUME_IS_DIRTY != 0, journal: self.journal_state()?, hibernation: self.hibernation_state()? })
    }

    fn journal_state(&self) -> Result<JournalState> {
        let log = self.inode(well_known::LOG_FILE)?;
        let stream = log.stream(AttributeType::DATA, &[])?.ok_or_else(|| Error::Corrupt("$LogFile has no data".into()))?;
        let mut head = vec![0u8; 8192];
        let read = stream.read(&self.disk, self.cluster_size(), 0, &mut head)?;
        head.truncate(read);
        if head.iter().all(|&b| b == 0xFF) {
            return Ok(JournalState::Empty);
        }
        let mut best: Option<(u64, bool, u16)> = None;
        let page_size = le32(&head, 0x10).unwrap_or(4096) as usize;
        for start in [0usize, page_size] {
            if start + page_size > head.len() || !page_size.is_power_of_two() {
                continue;
            }
            let mut page = head[start..start + page_size].to_vec();
            if apply_fixups(&mut page, b"RSTR").is_err() {
                continue;
            }
            let major = le16(&page, 0x1C)?;
            let area = le16(&page, 0x18)? as usize;
            let current_lsn = le64(&page, area)?;
            let in_use = le16(&page, area + 0x0C)?;
            let flags = le16(&page, area + 0x0E)?;
            let clean = in_use == NO_CLIENT || flags & RESTART_VOLUME_IS_CLEAN != 0;
            if best.is_none_or(|(lsn, _, _)| current_lsn > lsn) {
                best = Some((current_lsn, clean, major));
            }
        }
        match best {
            Some((_, _, 2)) => Ok(JournalState::FastStartup),
            Some((_, true, _)) => Ok(JournalState::Clean),
            Some((_, false, _)) => Ok(JournalState::NeedsReplay),
            None => corrupt("$LogFile has no valid restart page"),
        }
    }

    fn hibernation_state(&self) -> Result<HibernationState> {
        let root = self.root()?;
        let reference = match self.lookup(&root, "hiberfil.sys") {
            Ok(r) => r,
            Err(Error::NotFound) => return Ok(HibernationState::NotHibernated),
            Err(e) => return Err(e),
        };
        let file = self.inode_by_reference(reference)?;
        let mut head = [0u8; 4096];
        let read = self.read_data(&file, &[], 0, &mut head)?;
        let signature = &head[..read.min(4)];
        if read < head.len() || signature.eq_ignore_ascii_case(b"hibr") { Ok(HibernationState::Hibernated) } else { Ok(HibernationState::NotHibernated) }
    }
}
