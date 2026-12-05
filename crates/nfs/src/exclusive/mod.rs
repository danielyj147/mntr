use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use mntr_fs::ItemId;

const REMEMBERED: usize = 4096;

#[derive(Default)]
pub struct Exclusive {
    inner: Mutex<(HashMap<u64, u64>, VecDeque<u64>)>,
}

impl Exclusive {
    pub fn remember(&self, id: ItemId, verifier: u64) {
        let mut guard = self.inner.lock().unwrap_or_else(|p| p.into_inner());
        let (verifiers, order) = &mut *guard;
        verifiers.insert(id.0, verifier);
        order.push_back(id.0);
        while order.len() > REMEMBERED {
            if let Some(oldest) = order.pop_front() {
                verifiers.remove(&oldest);
            }
        }
    }

    pub fn matches(&self, id: ItemId, verifier: u64) -> bool {
        self.inner.lock().unwrap_or_else(|p| p.into_inner()).0.get(&id.0) == Some(&verifier)
    }
}
