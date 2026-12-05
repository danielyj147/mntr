use crate::disk::bytes::{le16, le64};
use crate::error::{Result, corrupt};

#[derive(Debug, Clone)]
pub struct BootSector {
    pub bytes_per_sector: u32,
    pub cluster_size: u32,
    pub total_sectors: u64,
    pub mft_lcn: u64,
    pub mftmirr_lcn: u64,
    pub record_size: u32,
    pub index_block_size: u32,
    pub serial: u64,
}

impl BootSector {
    pub fn parse(sector: &[u8]) -> Result<Self> {
        if sector.len() < 512 || &sector[3..11] != b"NTFS    " {
            return corrupt("boot sector lacks NTFS signature");
        }
        if le16(sector, 510)? != 0xAA55 {
            return corrupt("boot sector lacks 0x55AA end marker");
        }
        let bytes_per_sector = le16(sector, 0x0B)? as u32;
        if !(256..=4096).contains(&bytes_per_sector) || !bytes_per_sector.is_power_of_two() {
            return corrupt(format!("invalid bytes per sector {bytes_per_sector}"));
        }
        let sectors_per_cluster = match sector[0x0D] {
            raw @ 1..=0x80 => raw as u32,
            raw @ 0xF4..=0xFF => 1u32 << (256 - raw as u32),
            raw => return corrupt(format!("invalid sectors per cluster code {raw:#x}")),
        };
        let cluster_size = bytes_per_sector * sectors_per_cluster;
        if !cluster_size.is_power_of_two() || cluster_size > 2 * 1024 * 1024 {
            return corrupt(format!("invalid cluster size {cluster_size}"));
        }
        let record_size = Self::scaled_size(sector[0x40] as i8, cluster_size)?;
        let index_block_size = Self::scaled_size(sector[0x44] as i8, cluster_size)?;
        if !(256..=65536).contains(&record_size) {
            return corrupt(format!("invalid file record size {record_size}"));
        }
        let boot = Self {
            bytes_per_sector,
            cluster_size,
            total_sectors: le64(sector, 0x28)?,
            mft_lcn: le64(sector, 0x30)?,
            mftmirr_lcn: le64(sector, 0x38)?,
            record_size,
            index_block_size,
            serial: le64(sector, 0x48)?,
        };
        if boot.mft_lcn >= boot.total_clusters() || boot.mftmirr_lcn >= boot.total_clusters() {
            return corrupt("$MFT or $MFTMirr location outside the volume");
        }
        Ok(boot)
    }

    pub fn total_clusters(&self) -> u64 {
        self.total_sectors * self.bytes_per_sector as u64 / self.cluster_size as u64
    }

    pub fn volume_size(&self) -> u64 {
        self.total_clusters() * self.cluster_size as u64
    }

    fn scaled_size(code: i8, cluster_size: u32) -> Result<u32> {
        match code {
            c if c > 0 => Ok(c as u32 * cluster_size),
            c if (-31..0).contains(&c) => Ok(1u32 << (-(c as i32)) as u32),
            c => corrupt(format!("invalid structure size code {c}")),
        }
    }
}
