//! A fast, non-cryptographic hasher for maps keyed by small integers and short names, where
//! the standard library's SipHash costs more than the lookup. Not for keys an outsider
//! chooses and could use to force collisions on purpose.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, BuildHasherDefault, Hash, Hasher};
use std::path::PathBuf;

const SEED: u64 = 0x51_7c_c1_b7_27_22_0a_95;

#[derive(Default, Clone, Copy)]
pub struct FxHasher {
    hash: u64,
}

impl FxHasher {
    #[inline]
    fn add(&mut self, word: u64) {
        self.hash = (self.hash.rotate_left(5) ^ word).wrapping_mul(SEED);
    }
}

impl Hasher for FxHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        let mut chunks = bytes.chunks_exact(8);
        for chunk in &mut chunks {
            self.add(u64::from_le_bytes(chunk.try_into().expect("8 bytes")));
        }
        let rest = chunks.remainder();
        if !rest.is_empty() {
            // The bytes that are left as one number, the first the lowest: most names are shorter than eight bytes, so this is most of the work.
            let n = rest.len();
            let word = if n >= 4 {
                let four = |at: usize| u64::from(u32::from_le_bytes(rest[at..at + 4].try_into().expect("4 bytes")));
                four(0) | four(n - 4) << (8 * (n - 4))
            } else {
                u64::from(rest[0]) | u64::from(rest[n / 2]) << (8 * (n / 2)) | u64::from(rest[n - 1]) << (8 * (n - 1))
            };
            self.add(word);
        }
    }

    #[inline]
    fn write_u8(&mut self, n: u8) {
        self.add(n as u64);
    }

    #[inline]
    fn write_u32(&mut self, n: u32) {
        self.add(n as u64);
    }

    #[inline]
    fn write_u64(&mut self, n: u64) {
        self.add(n);
    }

    #[inline]
    fn write_usize(&mut self, n: usize) {
        self.add(n as u64);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.hash
    }
}

pub type FastMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;
pub type FastSet<K> = HashSet<K, BuildHasherDefault<FxHasher>>;

/// A path with its hash, for the maps that several threads share: the hash of a path goes over all its parts, and is worked out before the lock of
/// the map is taken.
#[derive(Clone, Debug)]
pub struct HashedPath {
    hash: u64,
    pub path: PathBuf,
}

impl HashedPath {
    pub fn new(path: PathBuf) -> HashedPath {
        HashedPath { hash: BuildHasherDefault::<FxHasher>::default().hash_one(&path), path }
    }

    /// Which of `n` maps it belongs in. (The lowest bits are what the map itself goes by, and the highest.)
    pub fn part(&self, n: usize) -> usize {
        (self.hash >> 32) as usize % n
    }
}

impl PartialEq for HashedPath {
    fn eq(&self, other: &HashedPath) -> bool {
        // The same text is the same path, and that is quicker to see; `a//b` is `a/b` too.
        self.hash == other.hash && (self.path.as_os_str() == other.path.as_os_str() || self.path == other.path)
    }
}

impl Eq for HashedPath {}

impl Hash for HashedPath {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bytes_left_over_count_as_one_number() {
        for n in 0..24usize {
            let bytes: Vec<u8> = (0..n).map(|i| (i * 37 + 200) as u8).collect();
            let mut slow = FxHasher::default();
            for eight in bytes.chunks(8) {
                slow.add(eight.iter().rev().fold(0, |word, &b| word << 8 | u64::from(b)));
            }
            let mut fast = FxHasher::default();
            fast.write(&bytes);
            assert_eq!(fast.hash, slow.hash, "{n}");
        }
    }
}
