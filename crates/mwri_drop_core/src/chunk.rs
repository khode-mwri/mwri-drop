//! Chunk arithmetic. All offsets and sizes are `u64`; files over 4 GiB are the
//! normal case, not an edge case.

use std::ops::Range;

use crate::frame::CHUNK_SIZE;

/// Maps a file of `file_size` bytes onto fixed-size chunks.
///
/// A zero-byte file has zero chunks. The transfer still carries its metadata
/// and the BLAKE3 of the empty string, so an empty file is a first-class
/// citizen rather than a special case in the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkPlan {
    pub file_size: u64,
    pub chunk_size: u64,
}

impl ChunkPlan {
    pub const fn new(file_size: u64) -> Self {
        Self {
            file_size,
            chunk_size: CHUNK_SIZE,
        }
    }

    pub const fn with_chunk_size(file_size: u64, chunk_size: u64) -> Self {
        Self {
            file_size,
            chunk_size,
        }
    }

    /// Number of chunks. Saturating so a pathological `file_size` cannot wrap.
    pub const fn count(&self) -> u64 {
        if self.chunk_size == 0 {
            return 0;
        }
        if self.file_size == 0 {
            0
        } else {
            (self.file_size - 1) / self.chunk_size + 1
        }
    }

    pub const fn is_empty(&self) -> bool {
        self.count() == 0
    }

    /// Byte range covered by `index`, or `None` if out of range.
    pub fn range(&self, index: u64) -> Option<Range<u64>> {
        if index >= self.count() {
            return None;
        }
        let start = index * self.chunk_size;
        let end = std::cmp::min(start + self.chunk_size, self.file_size);
        Some(start..end)
    }

    /// Length of chunk `index` in bytes.
    pub fn len_of(&self, index: u64) -> Option<u64> {
        self.range(index).map(|r| r.end - r.start)
    }

    /// Which chunk contains `offset`.
    pub fn index_of(&self, offset: u64) -> Option<u64> {
        if offset >= self.file_size || self.chunk_size == 0 {
            return None;
        }
        Some(offset / self.chunk_size)
    }

    /// Total bytes, i.e. the file size (kept as a method for symmetry).
    pub const fn total(&self) -> u64 {
        self.file_size
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1024 * 1024;

    #[test]
    fn empty_file_has_no_chunks() {
        let p = ChunkPlan::new(0);
        assert_eq!(p.count(), 0);
        assert!(p.is_empty());
        assert_eq!(p.range(0), None);
    }

    #[test]
    fn exact_multiple() {
        let p = ChunkPlan::with_chunk_size(8 * MIB, 4 * MIB);
        assert_eq!(p.count(), 2);
        assert_eq!(p.range(0), Some(0..4 * MIB));
        assert_eq!(p.range(1), Some(4 * MIB..8 * MIB));
        assert_eq!(p.range(2), None);
    }

    #[test]
    fn partial_last_chunk() {
        let p = ChunkPlan::with_chunk_size(4 * MIB + 17, 4 * MIB);
        assert_eq!(p.count(), 2);
        assert_eq!(p.len_of(0), Some(4 * MIB));
        assert_eq!(p.len_of(1), Some(17));
        assert_eq!(p.range(1), Some(4 * MIB..4 * MIB + 17));
    }

    #[test]
    fn single_byte_file() {
        let p = ChunkPlan::with_chunk_size(1, 4 * MIB);
        assert_eq!(p.count(), 1);
        assert_eq!(p.range(0), Some(0..1));
    }

    #[test]
    fn over_four_gib() {
        let size = 5 * 1024 * MIB;
        let p = ChunkPlan::new(size);
        assert_eq!(p.count(), 5 * 256);
        let last = p.range(p.count() - 1).unwrap();
        assert_eq!(last.end, size);
    }

    #[test]
    fn index_of_offset() {
        let p = ChunkPlan::with_chunk_size(10 * MIB, 4 * MIB);
        assert_eq!(p.index_of(0), Some(0));
        assert_eq!(p.index_of(4 * MIB - 1), Some(0));
        assert_eq!(p.index_of(4 * MIB), Some(1));
        assert_eq!(p.index_of(10 * MIB), None); // one past the end
    }

    #[test]
    fn chunks_are_disjoint_and_cover_file() {
        for size in [0u64, 1, 4095, 4096, 1_000_003, 5 * 1024 * MIB + 7] {
            let p = ChunkPlan::new(size);
            let mut covered = 0u64;
            let mut prev_end = 0u64;
            for i in 0..p.count() {
                let r = p.range(i).unwrap();
                assert_eq!(r.start, prev_end, "gap or overlap at chunk {i}");
                assert!(r.end > r.start);
                covered += r.end - r.start;
                prev_end = r.end;
            }
            assert_eq!(covered, size);
            assert_eq!(prev_end, size);
        }
    }
}
