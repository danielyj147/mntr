pub const FINDER_INFO: &str = "com.apple.FinderInfo";
pub const RESOURCE_FORK: &str = "com.apple.ResourceFork";
pub const AFP_INFO_STREAM: &str = "AFP_AfpInfo";
pub const AFP_RESOURCE_STREAM: &str = "AFP_Resource";

const AFP_INFO_LENGTH: usize = 60;
const SIGNATURE: [u8; 4] = *b"AFP\0";
const VERSION: [u8; 4] = [0, 0, 1, 0];
const BACKUP_NEVER: [u8; 4] = [0x80, 0, 0, 0];
const FINDER_INFO_AT: usize = 16;
pub const FINDER_INFO_LENGTH: usize = 32;

pub fn finder_info(afp_info: &[u8]) -> Option<&[u8]> {
    (afp_info.len() == AFP_INFO_LENGTH && afp_info[..4] == SIGNATURE).then(|| &afp_info[FINDER_INFO_AT..FINDER_INFO_AT + FINDER_INFO_LENGTH])
}

pub fn with_finder_info(existing: Option<&[u8]>, finder_info: &[u8]) -> Vec<u8> {
    let mut afp_info = match existing {
        Some(bytes) if self::finder_info(bytes).is_some() => bytes.to_vec(),
        _ => {
            let mut fresh = vec![0u8; AFP_INFO_LENGTH];
            fresh[0..4].copy_from_slice(&SIGNATURE);
            fresh[4..8].copy_from_slice(&VERSION);
            fresh[12..16].copy_from_slice(&BACKUP_NEVER);
            fresh
        }
    };
    afp_info[FINDER_INFO_AT..FINDER_INFO_AT + FINDER_INFO_LENGTH].copy_from_slice(finder_info);
    afp_info
}

pub fn stream_for(xattr: &str) -> Option<&'static str> {
    match xattr {
        FINDER_INFO => Some(AFP_INFO_STREAM),
        RESOURCE_FORK => Some(AFP_RESOURCE_STREAM),
        _ => None,
    }
}

pub fn xattr_for(stream: &str) -> Option<&'static str> {
    match stream {
        AFP_INFO_STREAM => Some(FINDER_INFO),
        AFP_RESOURCE_STREAM => Some(RESOURCE_FORK),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finder_info_round_trips_through_afp_info() {
        let wanted: Vec<u8> = (1..=32).collect();
        let afp = with_finder_info(None, &wanted);
        assert_eq!(afp.len(), 60);
        assert_eq!(&afp[..8], b"AFP\0\0\0\x01\0");
        assert_eq!(finder_info(&afp), Some(&wanted[..]));
        let mut prodos = afp.clone();
        prodos[48] = 9;
        assert_eq!(with_finder_info(Some(&prodos), &[0; 32])[48], 9);
    }
}
