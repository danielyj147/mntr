use crate::Volume;
use crate::allocation::BitmapFile;
use crate::error::{Error, Result};
use crate::mft::{AttributeType, FileRecord, well_known};
use crate::transaction::DeferredFree;

const FIRST_ALLOCATABLE: u64 = 64;

impl Volume {
    pub fn allocate_record(&self) -> Result<FileRecord> {
        match self.find_free_record()? {
            Some(record) => Ok(record),
            None => {
                self.grow_mft()?;
                self.find_free_record()?.ok_or_else(|| Error::NoSpace("no free MFT record after growth".into()))
            }
        }
    }

    fn find_free_record(&self) -> Result<Option<FileRecord>> {
        let bitmap = BitmapFile::new(self, well_known::MFT, AttributeType::BITMAP, &[]);
        let records = self.record_count();
        let mut chunk = vec![0u8; 4096];
        let mut byte = FIRST_ALLOCATABLE / 8;
        while byte * 8 < records {
            let read = bitmap.read(byte, &mut chunk)?;
            if read == 0 {
                break;
            }
            for (i, &value) in chunk[..read].iter().enumerate() {
                if value == 0xFF {
                    continue;
                }
                for bit in 0..8 {
                    let number = (byte + i as u64) * 8 + bit;
                    if number < FIRST_ALLOCATABLE || number >= records || value & (1 << bit) != 0 {
                        continue;
                    }
                    bitmap.set_range(number, 1, true)?;
                    return Ok(Some(self.fresh_record(number)));
                }
            }
            byte += read as u64;
        }
        Ok(None)
    }

    pub fn release_record(&self, record: &mut FileRecord) -> Result<()> {
        let next = match record.sequence().wrapping_add(1) {
            0 => 1,
            s => s,
        };
        record.set_sequence(next);
        record.set_flags(0);
        self.write_record(record)?;
        self.defer_free(DeferredFree::Record(record.number));
        Ok(())
    }

    fn fresh_record(&self, number: u64) -> FileRecord {
        let sequence = match self.record(number) {
            Ok(old) if old.sequence() != 0 => old.sequence(),
            _ => 1,
        };
        FileRecord::blank(number, self.record_size() as usize, sequence)
    }
}
