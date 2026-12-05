use std::cmp::Ordering;

use crate::error::{Result, corrupt};

pub struct UpcaseTable {
    table: Vec<u16>,
}

impl UpcaseTable {
    pub fn identity() -> Self {
        Self { table: (0..=u16::MAX).collect() }
    }

    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() != 65536 * 2 {
            return corrupt(format!("$UpCase is {} bytes, expected 131072", bytes.len()));
        }
        Ok(Self { table: bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect() })
    }

    pub fn upcase(&self, unit: u16) -> u16 {
        self.table[unit as usize]
    }

    pub fn compare_ignoring_case(&self, a: &[u16], b: &[u16]) -> Ordering {
        for (&x, &y) in a.iter().zip(b) {
            match self.upcase(x).cmp(&self.upcase(y)) {
                Ordering::Equal => continue,
                other => return other,
            }
        }
        a.len().cmp(&b.len())
    }

    pub fn collate(&self, a: &[u16], b: &[u16]) -> Ordering {
        self.compare_ignoring_case(a, b).then_with(|| a.cmp(b))
    }
}
