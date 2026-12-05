use crate::Volume;
use crate::error::Result;

#[derive(Default)]
pub struct FreeClusters {
    committed: Option<u64>,
    operation: i64,
}

impl Volume {
    pub fn free_clusters_now(&self) -> Result<u64> {
        if let Some(free) = self.free_space().committed {
            return Ok(free);
        }
        let counted = self.free_cluster_count()?;
        let mut space = self.free_space();
        Ok(*space.committed.get_or_insert(counted))
    }

    pub(crate) fn note_cluster_change(&self, count: u64, allocated: bool) {
        let delta = count as i64;
        self.free_space().operation += if allocated { -delta } else { delta };
    }

    pub(crate) fn begin_space_operation(&self) {
        self.free_space().operation = 0;
    }

    pub(crate) fn finish_space_operation(&self, kept: bool) {
        let mut space = self.free_space();
        let delta = std::mem::take(&mut space.operation);
        if let (true, Some(free)) = (kept, space.committed.as_mut()) {
            *free = free.saturating_add_signed(delta);
        }
    }

    fn free_space(&self) -> std::sync::MutexGuard<'_, FreeClusters> {
        self.free_clusters.lock().unwrap_or_else(|p| p.into_inner())
    }
}
