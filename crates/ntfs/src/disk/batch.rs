use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;
use std::time::Instant;

pub type Image = Arc<[u8]>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Phase {
    pub writes: Vec<(u64, Vec<u8>)>,
}

impl Phase {
    pub fn bytes(&self) -> u64 {
        self.writes.iter().map(|(_, data)| data.len() as u64).sum()
    }

    fn from_blocks(blocks: &BTreeMap<u64, Image>) -> Self {
        let mut writes: Vec<(u64, Vec<u8>)> = Vec::new();
        for (&at, data) in blocks {
            match writes.last_mut() {
                Some((start, run)) if *start + run.len() as u64 == at => run.extend_from_slice(data),
                _ => writes.push((at, data.to_vec())),
            }
        }
        Self { writes }
    }
}

pub struct Placed {
    pub blocks: BTreeMap<u64, Image>,
    pub after: BTreeSet<u64>,
    pub changed: BTreeSet<u64>,
}

#[derive(Default)]
pub struct Batch {
    levels: Vec<BTreeMap<u64, Image>>,
    latest: BTreeMap<u64, Image>,
    last_level: HashMap<u64, usize>,
    changed_level: HashMap<u64, usize>,
    bytes: u64,
    started: Option<Instant>,
}

impl Batch {
    pub fn latest(&self, block: u64) -> Option<&Image> {
        self.latest.get(&block)
    }

    pub fn has_latest(&self) -> bool {
        !self.latest.is_empty()
    }

    pub fn latest_in(&self, start: u64, end: u64) -> impl Iterator<Item = (&u64, &Image)> {
        self.latest.range(start..end)
    }

    pub fn levels(&self) -> usize {
        self.levels.len()
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn age_seconds(&self) -> f64 {
        self.started.map_or(0.0, |s| s.elapsed().as_secs_f64())
    }

    pub fn merge(&mut self, phases: Vec<Placed>, terminal: bool) {
        let mut floor = if terminal { self.levels.len() } else { 0 };
        for Placed { blocks: phase, after, changed } in phases.into_iter().filter(|p| !p.blocks.is_empty()) {
            let inside = |chunk: &u64| phase.range(..=*chunk).next_back().is_some_and(|(at, image)| *chunk < at + image.len() as u64);
            let after_others = after.iter().filter(|c| !inside(c)).filter_map(|c| self.changed_level.get(c)).map(|&l| l + 1);
            let level = phase.keys().filter_map(|b| self.last_level.get(b)).copied().chain(after_others).fold(floor, usize::max);
            while self.levels.len() <= level {
                self.levels.push(BTreeMap::new());
            }
            for (block, image) in phase {
                if self.levels[level].insert(block, image.clone()).is_none() {
                    self.bytes += image.len() as u64;
                }
                self.last_level.insert(block, level);
                self.latest.insert(block, image);
            }
            for chunk in changed {
                self.changed_level.insert(chunk, level);
            }
            floor = level + 1;
        }
        if !self.levels.is_empty() && self.started.is_none() {
            self.started = Some(Instant::now());
        }
    }

    pub fn place_unordered(&mut self, block: u64, image: Image) {
        let level = self.last_level.get(&block).copied().unwrap_or(0);
        if self.levels.is_empty() {
            self.levels.push(BTreeMap::new());
            self.started.get_or_insert_with(Instant::now);
        }
        if self.levels[level].insert(block, image.clone()).is_none() {
            self.bytes += image.len() as u64;
        }
        self.last_level.insert(block, level);
        self.latest.insert(block, image);
    }

    pub fn phases(&self) -> Vec<Phase> {
        self.levels.iter().map(Phase::from_blocks).collect()
    }
}
