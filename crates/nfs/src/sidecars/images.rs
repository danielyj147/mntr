use std::collections::{HashMap, VecDeque};

const BUDGET: usize = 16 << 20;

pub struct Image {
    pub bytes: Vec<u8>,
    pub lengths: Vec<(String, u64)>,
    generation: u64,
}

#[derive(Default)]
pub struct Images {
    kept: HashMap<u64, Image>,
    order: VecDeque<(u64, u64)>,
    held: usize,
    generation: u64,
}

impl Images {
    pub fn keep(&mut self, sibling: u64, bytes: Vec<u8>, lengths: Vec<(String, u64)>) {
        self.forget(sibling);
        self.generation += 1;
        self.held += bytes.len();
        self.kept.insert(sibling, Image { bytes, lengths, generation: self.generation });
        self.order.push_back((sibling, self.generation));
        while self.held > BUDGET {
            let Some((oldest, generation)) = self.order.pop_front() else { break };
            if self.kept.get(&oldest).is_some_and(|image| image.generation == generation) {
                self.forget(oldest);
            }
        }
    }

    pub fn get(&self, sibling: u64) -> Option<&Image> {
        self.kept.get(&sibling)
    }

    pub fn forget(&mut self, sibling: u64) {
        if let Some(gone) = self.kept.remove(&sibling) {
            self.held -= gone.bytes.len();
        }
        if self.order.len() > 2 * self.kept.len() + 64 {
            let kept = &self.kept;
            self.order.retain(|(id, generation)| kept.get(id).is_some_and(|image| image.generation == *generation));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_newest_images_within_the_budget() {
        let mut images = Images::default();
        let size = BUDGET / 4;
        for sibling in 0..6 {
            images.keep(sibling, vec![sibling as u8; size], Vec::new());
        }
        assert!(images.held <= BUDGET);
        assert!(images.get(0).is_none() && images.get(1).is_none());
        assert!((2..6).all(|sibling| images.get(sibling).is_some()));
    }

    #[test]
    fn replacing_an_image_keeps_it_newest() {
        let mut images = Images::default();
        let size = BUDGET / 4;
        for sibling in 0..4 {
            images.keep(sibling, vec![0; size], Vec::new());
        }
        images.keep(0, vec![1; size], Vec::new());
        images.keep(9, vec![2; size], Vec::new());
        assert_eq!(images.get(0).map(|image| image.bytes[0]), Some(1));
        assert!(images.get(1).is_none());
        assert_eq!(images.held, 4 * size);
    }
}
