use mntr_fs::ItemId;

const ITEM: &[u8; 4] = b"MNTR";
const SIDECAR: &[u8; 4] = b"MNTX";
pub const LENGTH: usize = 28;

#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    Malformed,
    OtherVolume,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Item(ItemId),
    Sidecar(ItemId),
}

#[derive(Debug, Clone, Copy)]
pub struct Handles {
    serial: u64,
    secret: u64,
}

impl Handles {
    pub fn new(serial: u64, secret: u64) -> Self {
        Self { serial, secret }
    }

    fn with_magic(&self, magic: &[u8; 4], id: ItemId) -> [u8; LENGTH] {
        let mut handle = [0u8; LENGTH];
        handle[..4].copy_from_slice(magic);
        handle[4..12].copy_from_slice(&self.serial.to_be_bytes());
        handle[12..20].copy_from_slice(&id.0.to_be_bytes());
        handle[20..].copy_from_slice(&self.secret.to_be_bytes());
        handle
    }

    pub fn encode(&self, id: ItemId) -> [u8; LENGTH] {
        self.with_magic(ITEM, id)
    }

    pub fn encode_sidecar(&self, sibling: ItemId) -> [u8; LENGTH] {
        self.with_magic(SIDECAR, sibling)
    }

    pub fn decode(&self, handle: &[u8]) -> Result<Target, Refused> {
        if handle.len() != LENGTH {
            return Err(Refused::Malformed);
        }
        if handle[4..12] != self.serial.to_be_bytes() || handle[20..] != self.secret.to_be_bytes() {
            return Err(Refused::OtherVolume);
        }
        let id = ItemId(u64::from_be_bytes(handle[12..20].try_into().unwrap()));
        match &handle[..4] {
            magic if magic == ITEM => Ok(Target::Item(id)),
            magic if magic == SIDECAR => Ok(Target::Sidecar(id)),
            _ => Err(Refused::Malformed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_rejects_foreign_handles() {
        let handles = Handles::new(0x1122_3344_5566_7788, 42);
        let id = ItemId(0x0005_0000_0000_0005);
        assert_eq!(handles.decode(&handles.encode(id)), Ok(Target::Item(id)));
        assert_eq!(handles.decode(&handles.encode_sidecar(id)), Ok(Target::Sidecar(id)));
        assert_eq!(Handles::new(1, 42).decode(&handles.encode(id)), Err(Refused::OtherVolume));
        assert_eq!(Handles::new(0x1122_3344_5566_7788, 43).decode(&handles.encode(id)), Err(Refused::OtherVolume));
        assert_eq!(handles.decode(&handles.encode(id)[..27]), Err(Refused::Malformed));
    }
}
