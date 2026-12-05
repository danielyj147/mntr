pub struct Bits {
    words: Vec<u64>,
    len: u64,
}

impl Bits {
    pub fn new(len: u64) -> Self {
        Self { words: vec![0; len.div_ceil(64) as usize], len }
    }

    pub fn from_bytes(bytes: &[u8], len: u64) -> Self {
        let mut bits = Self::new(len);
        for (i, chunk) in bytes.chunks(8).enumerate().take(bits.words.len()) {
            let mut word = [0u8; 8];
            word[..chunk.len()].copy_from_slice(chunk);
            bits.words[i] = u64::from_le_bytes(word);
        }
        bits.clear_tail();
        bits
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn get(&self, index: u64) -> bool {
        index < self.len && self.words[(index / 64) as usize] & (1 << (index % 64)) != 0
    }

    pub fn set(&mut self, index: u64) {
        self.words[(index / 64) as usize] |= 1 << (index % 64);
    }

    pub fn count_set_in(&self, start: u64, length: u64) -> u64 {
        let end = (start + length).min(self.len);
        word_spans(start, end).map(|(word, mask)| (self.words[word] & mask).count_ones() as u64).sum()
    }

    pub fn set_range(&mut self, start: u64, length: u64) {
        for (word, mask) in word_spans(start, start + length) {
            self.words[word] |= mask;
        }
    }

    pub fn differences<'a>(&'a self, other: &'a Bits) -> impl Iterator<Item = (u64, bool)> + 'a {
        self.words.iter().zip(&other.words).enumerate().filter(|(_, (a, b))| a != b).flat_map(move |(w, (&a, &b))| {
            let mut diff = a ^ b;
            std::iter::from_fn(move || {
                if diff == 0 {
                    return None;
                }
                let bit = diff.trailing_zeros() as u64;
                diff &= diff - 1;
                Some((w as u64 * 64 + bit, a & (1 << bit) != 0))
            })
        })
    }

    fn clear_tail(&mut self) {
        let extra = self.words.len() as u64 * 64 - self.len;
        if extra > 0 {
            let last = self.words.len() - 1;
            self.words[last] &= u64::MAX >> extra;
        }
    }
}

fn word_spans(start: u64, end: u64) -> impl Iterator<Item = (usize, u64)> {
    let first = start / 64;
    let last = end.div_ceil(64);
    (first..last).filter(move |_| start < end).map(move |word| {
        let low = if word == first { start % 64 } else { 0 };
        let high = if word == end / 64 { end % 64 } else { 64 };
        let mask = if high == 64 { u64::MAX << low } else { (u64::MAX << low) & ((1u64 << high) - 1) };
        (word as usize, mask)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn naive_count(bits: &Bits, start: u64, length: u64) -> u64 {
        (start..start + length).filter(|&i| bits.get(i)).count() as u64
    }

    #[test]
    fn word_spans_match_bit_by_bit() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let mut fast = Bits::new(1000);
        let mut slow = Bits::new(1000);
        for _ in 0..400 {
            let start = next() % 1000;
            let length = next() % (1000 - start).min(150);
            fast.set_range(start, length);
            for i in start..start + length {
                slow.set(i);
            }
            assert_eq!(fast.words, slow.words);
            let (a, b) = (next() % 1000, next() % 200);
            let b = b.min(1000 - a);
            assert_eq!(fast.count_set_in(a, b), naive_count(&slow, a, b));
        }
        let mut other = Bits::new(1000);
        other.set_range(3, 70);
        let diffs: Vec<_> = fast.differences(&other).collect();
        let expected: Vec<_> = (0..1000).filter(|&i| fast.get(i) != other.get(i)).map(|i| (i, fast.get(i))).collect();
        assert_eq!(diffs, expected);
    }
}
