//! Sets and maps of item numbers. The standard hasher guards against keys chosen to collide, which the numbers this
//! program gives out are not, and takes most of the time where tens of thousands of them are looked up.

use std::{
    collections::{HashMap, HashSet},
    hash::{BuildHasherDefault, Hasher},
};

pub type IdBuildHasher = BuildHasherDefault<IdHasher>;
pub type IdSet<T = u64> = HashSet<T, IdBuildHasher>;
pub type IdMap<K, V> = HashMap<K, V, IdBuildHasher>;

/// One multiplication for each word, folded so that the top bits of a number (those of a piece) and the low ones (the
/// count) both reach all of the hash: the table takes its place from one end of it and its tag from the other.
#[derive(Clone, Copy, Debug, Default)]
pub struct IdHasher(u64);

impl IdHasher {
    #[inline]
    fn word(&mut self, word: u64) {
        let wide = u128::from(self.0 ^ word ^ 0x243f_6a88_85a3_08d3) * 0x9e37_79b9_7f4a_7c15;
        self.0 = wide as u64 ^ (wide >> 64) as u64;
    }
}
impl Hasher for IdHasher {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.word(u64::from_le_bytes(word));
        }
        self.word(bytes.len() as u64);
    }
    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.word(n.into());
    }
    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.word(n);
    }
    #[inline]
    fn write_i32(&mut self, n: i32) {
        self.word(n as u32 as u64);
    }
    #[inline]
    fn write_i64(&mut self, n: i64) {
        self.word(n as u64);
    }
    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.word(n as u64);
    }
    #[inline]
    fn finish(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::{BuildHasher, Hash};

    #[test]
    fn numbers_in_a_row_and_those_of_pieces_spread_over_the_table() {
        let build = IdBuildHasher::default();
        // Counted up, many apart, and told apart only by the top half.
        let kinds: [fn(u64) -> u64; 4] = [|i| i, |i| i << 12, |i| i << 40, |i| 1 << 51 | i << 32 | 7];
        for of in kinds {
            let hashes: Vec<u64> = (0..1 << 16).map(|i| build.hash_one(of(i))).collect();
            for shift in [0, 64 - 12] {
                let mut slots = vec![0; 1 << 12];
                hashes.iter().for_each(|h| slots[(h >> shift) as usize & 0xfff] += 1);
                // Sixteen in each on average.
                assert!(slots.iter().all(|n| *n < 64), "{:?}", slots.iter().max());
            }
        }
    }
    #[test]
    fn other_keys_hash_too_and_the_set_holds_what_a_standard_one_does() {
        let build = IdBuildHasher::default();
        let of = |text: &str| build.hash_one(text);
        assert!(of("GND") != of("GND1") && of("") != of("\0") && of("12345678") != of("123456780"));
        let mut h = IdHasher::default();
        (1u64, 2u32).hash(&mut h);
        assert_ne!(h.finish(), build.hash_one((2u64, 1u32)));
        let ids = || (0..5000u64).map(|i| i * 7919 % 3001);
        let (fast, slow): (IdSet, HashSet<u64>) = (ids().collect(), ids().collect());
        assert!(fast.len() == slow.len() && (0..4000).all(|i| fast.contains(&i) == slow.contains(&i)));
    }
}
