use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use mntr_fs::ItemId;

const REMEMBERED: usize = 65_536;
const NAMED: u64 = 1 << 63;

pub const DOT: u64 = 1;
pub const DOT_DOT: u64 = 2;

pub fn of(name: &str) -> u64 {
    let hash = name.bytes().fold(0xcbf2_9ce4_8422_2325u64, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x100_0000_01b3));
    NAMED | (hash >> 1)
}

type PageEnd = (u64, u64);

#[derive(Default)]
pub struct Cookies {
    remembered: Mutex<(HashMap<PageEnd, String>, VecDeque<PageEnd>)>,
}

impl Cookies {
    pub fn remember(&self, directory: ItemId, cookie: u64, name: &str) {
        let mut guard = self.remembered.lock().unwrap_or_else(|p| p.into_inner());
        let (names, order) = &mut *guard;
        if names.insert((directory.0, cookie), name.to_string()).is_none() {
            order.push_back((directory.0, cookie));
        }
        while order.len() > REMEMBERED {
            if let Some(oldest) = order.pop_front() {
                names.remove(&oldest);
            }
        }
    }

    pub fn name(&self, directory: ItemId, cookie: u64) -> Option<String> {
        self.remembered.lock().unwrap_or_else(|p| p.into_inner()).0.get(&(directory.0, cookie)).cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_cookies_never_collide_with_dot_entries() {
        for name in ["", "a", "file-0001.txt"] {
            assert!(of(name) > DOT_DOT);
        }
        assert_ne!(of("a"), of("b"));
    }
}
