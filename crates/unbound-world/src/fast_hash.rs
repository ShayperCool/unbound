//! Fast zero-dependency `u64` hasher for handle and content-hash lookup tables.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};

#[derive(Clone, Copy, Default)]
pub(crate) struct FastU64BuildHasher;

#[derive(Clone, Copy, Default)]
pub(crate) struct FastU64Hasher(u64);

impl Hasher for FastU64Hasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline(always)]
    fn write(&mut self, bytes: &[u8]) {
        let mut h = self.0;
        for &b in bytes {
            h = (h ^ (b as u64)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        self.0 = h;
    }

    #[inline(always)]
    fn write_u32(&mut self, i: u32) {
        let x = (i as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
        self.0 = x ^ (x >> 32);
    }

    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        let x = i.wrapping_mul(0x517c_c1b7_2722_0a95);
        self.0 = x ^ (x >> 32);
    }
}

impl BuildHasher for FastU64BuildHasher {
    type Hasher = FastU64Hasher;

    #[inline(always)]
    fn build_hasher(&self) -> Self::Hasher {
        FastU64Hasher(0)
    }
}

pub(crate) type FastU32Map<V> = HashMap<u32, V, FastU64BuildHasher>;
pub(crate) type FastU64Map<V> = HashMap<u64, V, FastU64BuildHasher>;
pub(crate) type FastU64Set = HashSet<u64, FastU64BuildHasher>;
