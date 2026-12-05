use crate::Volume;
use crate::allocation::BitmapFile;
use crate::error::{Error, Result};
use crate::mft::{AttributeType, well_known};
use crate::transaction::DeferredFree;

const SCAN_CHUNK_BYTES: usize = 64 * 1024;
const LARGEST_GOAL_BYTES: u64 = 1 << 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClusterExtent {
    pub lcn: u64,
    pub length: u64,
}

impl Volume {
    pub fn allocate_clusters(&self, count: u64, near: Option<u64>) -> Result<Vec<ClusterExtent>> {
        self.allocate_growth(count, near, count)
    }

    pub fn allocate_growth(&self, count: u64, near: Option<u64>, current: u64) -> Result<Vec<ClusterExtent>> {
        let total = self.boot.total_clusters();
        let zone = self.mft_zone();
        let start = near.unwrap_or_else(|| *self.cluster_cursor.lock().unwrap()).min(total);
        let known_largest = self.largest_free_hint.lock().unwrap_or_else(|p| p.into_inner()).unwrap_or(u64::MAX);
        let goal = count.max(current).min(LARGEST_GOAL_BYTES / self.cluster_size() as u64).min(known_largest).max(1);
        let adjacent = near.map(|at| Pass { from: at, to: at.saturating_add(count).min(total), avoid: Some(zone.clone()), shortest: 1, contiguous_at: Some(at) });
        let passes: Vec<Pass> = adjacent
            .into_iter()
            .chain([
                Pass { from: start, to: total, avoid: Some(zone.clone()), shortest: goal, contiguous_at: None },
                Pass { from: 0, to: start, avoid: Some(zone.clone()), shortest: goal, contiguous_at: None },
            ])
            .collect();
        let mut found = Vec::new();
        let mut remaining = count;
        let mut largest_seen = 0;
        for pass in passes.iter().filter(|p| p.from < p.to) {
            if remaining == 0 {
                break;
            }
            self.collect_free(pass, &mut remaining, &mut found, &mut largest_seen)?;
        }
        if remaining > 0 {
            self.take_largest_first(&zone, &mut remaining, &mut found)?;
        }
        if remaining > 0 {
            let inside = Pass { from: zone.start, to: zone.end, avoid: None, shortest: 1, contiguous_at: None };
            self.collect_free(&inside, &mut remaining, &mut found, &mut largest_seen)?;
        }
        self.claim(count, remaining, found, true)
    }

    fn take_largest_first(&self, zone: &std::ops::Range<u64>, remaining: &mut u64, found: &mut Vec<ClusterExtent>) -> Result<()> {
        let mut candidates = Vec::new();
        self.scan_free(0, self.boot.total_clusters(), |extent| {
            candidates.extend(outside(extent, zone).into_iter().filter(|piece| !claimed(found, *piece)));
            true
        })?;
        candidates.sort_by(|a, b| b.length.cmp(&a.length).then(a.lcn.cmp(&b.lcn)));
        let mut leftover = 0;
        for piece in candidates {
            if *remaining == 0 {
                leftover = leftover.max(piece.length);
                continue;
            }
            let take = piece.length.min(*remaining);
            found.push(ClusterExtent { lcn: piece.lcn, length: take });
            *remaining -= take;
            leftover = leftover.max(piece.length - take);
        }
        *self.largest_free_hint.lock().unwrap_or_else(|p| p.into_inner()) = Some(leftover);
        Ok(())
    }

    pub fn allocate_mft_clusters(&self, count: u64, near: u64) -> Result<Vec<ClusterExtent>> {
        let total = self.boot.total_clusters();
        let zone = self.mft_zone();
        let any = |from, to| Pass { from, to, avoid: None, shortest: 1, contiguous_at: None };
        let mut found = Vec::new();
        let mut remaining = count;
        let mut largest_seen = 0;
        for pass in [any(near.max(zone.start), zone.end), any(zone.end, total), any(0, zone.start)] {
            if remaining > 0 && pass.from < pass.to {
                self.collect_free(&pass, &mut remaining, &mut found, &mut largest_seen)?;
            }
        }
        self.claim(count, remaining, found, false)
    }

    fn claim(&self, count: u64, remaining: u64, found: Vec<ClusterExtent>, advance_cursor: bool) -> Result<Vec<ClusterExtent>> {
        if remaining > 0 {
            return Err(Error::NoSpace(format!("{count} clusters requested, {} free", count - remaining)));
        }
        let bitmap = BitmapFile::new(self, well_known::BITMAP, AttributeType::DATA, &[]);
        for extent in &found {
            bitmap.set_range(extent.lcn, extent.length, true)?;
        }
        if let (Some(last), true) = (found.last(), advance_cursor) {
            *self.cluster_cursor.lock().unwrap() = last.lcn + last.length;
        }
        Ok(found)
    }

    pub fn free_clusters(&self, extents: &[ClusterExtent]) -> Result<()> {
        for extent in extents.iter().filter(|e| e.length > 0) {
            self.defer_free(DeferredFree::Clusters(*extent));
        }
        Ok(())
    }

    pub fn free_cluster_count(&self) -> Result<u64> {
        let total = self.boot.total_clusters();
        let mut free = 0;
        self.scan_free(0, total, |extent| {
            free += extent.length;
            true
        })?;
        Ok(free)
    }

    fn mft_zone(&self) -> std::ops::Range<u64> {
        let start = self.boot.mft_lcn;
        start..(start + self.boot.total_clusters() / 8).min(self.boot.total_clusters())
    }

    pub(crate) fn forget_largest_free(&self) {
        *self.largest_free_hint.lock().unwrap_or_else(|p| p.into_inner()) = None;
    }

    fn collect_free(&self, pass: &Pass, remaining: &mut u64, found: &mut Vec<ClusterExtent>, largest_seen: &mut u64) -> Result<()> {
        let Some(near) = pass.contiguous_at else {
            return self.collect_pieces(pass, remaining, found, largest_seen);
        };
        let mut piece = None;
        self.scan_free(pass.from, pass.to, |extent| {
            piece = Some(extent);
            false
        })?;
        let pieces = match (&pass.avoid, piece) {
            (_, None) => Vec::new(),
            (Some(zone), Some(extent)) => outside(extent, zone),
            (None, Some(extent)) => vec![extent],
        };
        if let Some(adjacent) = pieces.into_iter().find(|p| p.lcn == near) {
            let take = adjacent.length.min(*remaining);
            found.push(ClusterExtent { lcn: adjacent.lcn, length: take });
            *remaining -= take;
        }
        Ok(())
    }

    fn collect_pieces(&self, pass: &Pass, remaining: &mut u64, found: &mut Vec<ClusterExtent>, largest_seen: &mut u64) -> Result<()> {
        self.scan_free(pass.from, pass.to, |extent| {
            let mut pieces = vec![extent];
            if let Some(zone) = &pass.avoid {
                pieces = outside(extent, zone);
            }
            for piece in pieces {
                if *remaining == 0 {
                    break;
                }
                if claimed(found, piece) {
                    continue;
                }
                *largest_seen = (*largest_seen).max(piece.length);
                if piece.length < pass.shortest {
                    continue;
                }
                let take = piece.length.min(*remaining);
                match found.last_mut() {
                    Some(last) if last.lcn + last.length == piece.lcn => last.length += take,
                    _ => found.push(ClusterExtent { lcn: piece.lcn, length: take }),
                }
                *remaining -= take;
            }
            *remaining > 0
        })
    }

    fn scan_free(&self, from: u64, to: u64, mut visit: impl FnMut(ClusterExtent) -> bool) -> Result<()> {
        let bitmap = BitmapFile::new(self, well_known::BITMAP, AttributeType::DATA, &[]);
        let mut chunk = vec![0u8; SCAN_CHUNK_BYTES];
        let mut run_start: Option<u64> = None;
        let mut byte_index = from / 8;
        while byte_index * 8 < to {
            let read = bitmap.read(byte_index, &mut chunk)?;
            if read == 0 {
                break;
            }
            for (i, &byte) in chunk[..read].iter().enumerate() {
                let base = (byte_index + i as u64) * 8;
                if byte == 0xFF && run_start.is_none() {
                    continue;
                }
                for bit in 0..8u64 {
                    let cluster = base + bit;
                    if cluster < from || cluster >= to {
                        continue;
                    }
                    let used = byte & (1 << bit) != 0;
                    match (used, run_start) {
                        (false, None) => run_start = Some(cluster),
                        (true, Some(start)) => {
                            run_start = None;
                            if !visit(ClusterExtent { lcn: start, length: cluster - start }) {
                                return Ok(());
                            }
                        }
                        _ => {}
                    }
                }
            }
            byte_index += read as u64;
        }
        if let Some(start) = run_start {
            visit(ClusterExtent { lcn: start, length: to.min(byte_index * 8) - start });
        }
        Ok(())
    }
}

struct Pass {
    from: u64,
    to: u64,
    avoid: Option<std::ops::Range<u64>>,
    shortest: u64,
    contiguous_at: Option<u64>,
}

fn claimed(found: &[ClusterExtent], piece: ClusterExtent) -> bool {
    found.iter().any(|f| piece.lcn < f.lcn + f.length && f.lcn < piece.lcn + piece.length)
}

fn outside(extent: ClusterExtent, zone: &std::ops::Range<u64>) -> Vec<ClusterExtent> {
    let end = extent.lcn + extent.length;
    let mut out = Vec::new();
    if extent.lcn < zone.start {
        out.push(ClusterExtent { lcn: extent.lcn, length: end.min(zone.start) - extent.lcn });
    }
    if end > zone.end {
        let lcn = extent.lcn.max(zone.end);
        out.push(ClusterExtent { lcn, length: end - lcn });
    }
    out
}
