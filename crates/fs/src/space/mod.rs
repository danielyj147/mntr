use crate::errors::FsResult;
use crate::mount::Filesystem;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    pub cluster_size: u32,
    pub total_clusters: u64,
    pub free_clusters: u64,
}

impl Filesystem {
    pub fn space(&self) -> FsResult<Space> {
        let _reader = self.shared.read();
        let volume = &self.shared.volume;
        Ok(Space { cluster_size: volume.cluster_size(), total_clusters: volume.boot.total_clusters(), free_clusters: volume.free_clusters_now()? })
    }
}
