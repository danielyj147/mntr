use crate::allocation::ClusterExtent;

pub struct FreeRuns {
    from: u64,
    to: u64,
    enough: u64,
    run_start: Option<u64>,
}

impl FreeRuns {
    pub fn new(from: u64, to: u64, enough: u64) -> Self {
        Self { from, to, enough, run_start: None }
    }

    pub fn feed(&mut self, first_byte: u64, bytes: &[u8], visit: &mut impl FnMut(ClusterExtent) -> bool) -> bool {
        let mut i = 0;
        while i < bytes.len() {
            let base = (first_byte + i as u64) * 8;
            if base >= self.from && base + 64 <= self.to && i + 8 <= bytes.len() {
                let word = u64::from_le_bytes(bytes[i..i + 8].try_into().expect("eight bytes"));
                let uniform = if self.run_start.is_some() { word == 0 } else { word == u64::MAX };
                if uniform {
                    i += 8;
                    if !self.offer_prefix(base + 64, visit) {
                        return false;
                    }
                    continue;
                }
            }
            let byte = bytes[i];
            i += 1;
            if byte == 0xFF && self.run_start.is_none() {
                continue;
            }
            for bit in 0..8u64 {
                let cluster = base + bit;
                if cluster < self.from || cluster >= self.to {
                    continue;
                }
                let used = byte & (1 << bit) != 0;
                match (used, self.run_start) {
                    (false, None) => self.run_start = Some(cluster),
                    (true, Some(start)) => {
                        self.run_start = None;
                        if cluster > start && !visit(ClusterExtent { lcn: start, length: cluster - start }) {
                            return false;
                        }
                    }
                    _ => {}
                }
            }
            if !self.offer_prefix((base + 8).min(self.to), visit) {
                return false;
            }
        }
        true
    }

    pub fn finish(self, scanned_to: u64, visit: &mut impl FnMut(ClusterExtent) -> bool) {
        let end = self.to.min(scanned_to);
        if let Some(start) = self.run_start.filter(|&start| end > start) {
            visit(ClusterExtent { lcn: start, length: end - start });
        }
    }

    fn offer_prefix(&mut self, end: u64, visit: &mut impl FnMut(ClusterExtent) -> bool) -> bool {
        match self.run_start {
            Some(start) if end > start && end - start >= self.enough => {
                self.run_start = Some(end);
                visit(ClusterExtent { lcn: start, length: end - start })
            }
            _ => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Random(u64);

    impl Random {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: u64) -> u64 {
            self.next() % bound
        }
    }

    fn bitmap(random: &mut Random, bytes: usize) -> Vec<u8> {
        let mut bits = vec![0u8; bytes];
        let mut cluster = 0;
        let mut used = random.below(2) == 0;
        while cluster < bytes * 8 {
            let longest = if random.below(4) == 0 { 2000 } else { 12 };
            let run = 1 + random.below(longest) as usize;
            for c in cluster..(cluster + run).min(bytes * 8) {
                if used {
                    bits[c / 8] |= 1 << (c % 8);
                }
            }
            cluster += run;
            used = !used;
        }
        bits
    }

    fn reference(bits: &[u8], from: u64, to: u64) -> Vec<ClusterExtent> {
        let mut runs: Vec<ClusterExtent> = Vec::new();
        for cluster in from..to.min(bits.len() as u64 * 8) {
            if bits[(cluster / 8) as usize] & (1 << (cluster % 8)) != 0 {
                continue;
            }
            match runs.last_mut() {
                Some(last) if last.lcn + last.length == cluster => last.length += 1,
                _ => runs.push(ClusterExtent { lcn: cluster, length: 1 }),
            }
        }
        runs
    }

    fn scanned(bits: &[u8], from: u64, to: u64, enough: u64, chunk: usize) -> Vec<ClusterExtent> {
        let mut seen = Vec::new();
        let mut visit = |extent| {
            seen.push(extent);
            true
        };
        let mut runs = FreeRuns::new(from, to, enough);
        let mut byte = (from / 8) as usize;
        while byte * 8 < to as usize && byte < bits.len() {
            let end = (byte + chunk).min(bits.len());
            assert!(runs.feed(byte as u64, &bits[byte..end], &mut visit));
            byte = end;
        }
        runs.finish(byte as u64 * 8, &mut visit);
        seen
    }

    fn merged(pieces: &[ClusterExtent]) -> Vec<ClusterExtent> {
        let mut runs: Vec<ClusterExtent> = Vec::new();
        for piece in pieces {
            match runs.last_mut() {
                Some(last) if last.lcn + last.length == piece.lcn => last.length += piece.length,
                _ => runs.push(*piece),
            }
        }
        runs
    }

    #[test]
    fn pieces_are_nonempty_ordered_disjoint_and_cover_exactly_the_free_clusters() {
        let mut random = Random(0x9E37_79B9_7F4A_7C15);
        for _ in 0..3000 {
            let bytes = 1 + random.below(600) as usize;
            let bits = bitmap(&mut random, bytes);
            let clusters = bits.len() as u64 * 8;
            let from = random.below(clusters);
            let to = from + 1 + random.below(clusters - from);
            let enough = [1, 2, 7, 64, 65, 300, u64::MAX][random.below(7) as usize];
            let chunk = 1 + random.below(80) as usize;
            let pieces = scanned(&bits, from, to, enough, chunk);
            let truth = reference(&bits, from, to);
            assert!(pieces.iter().all(|p| p.length > 0), "empty piece");
            assert!(pieces.windows(2).all(|w| w[0].lcn + w[0].length <= w[1].lcn), "unordered or overlapping");
            assert_eq!(merged(&pieces), truth, "union differs");
            for piece in &pieces {
                let whole_run = truth.iter().any(|run| run.lcn + run.length == piece.lcn + piece.length);
                assert!(piece.length >= enough || whole_run, "a short piece that does not end a run");
            }
            if enough == u64::MAX {
                assert_eq!(pieces, truth);
            }
        }
    }

    #[test]
    fn a_visitor_that_stops_is_not_called_again() {
        let bits = vec![0u8; 64];
        let mut calls = 0;
        let mut runs = FreeRuns::new(0, 512, 16);
        let keep_going = runs.feed(0, &bits, &mut |_| {
            calls += 1;
            false
        });
        assert!(!keep_going);
        assert_eq!(calls, 1);
    }
}
