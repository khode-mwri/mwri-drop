//! BLAKE3 hashing: per-chunk integrity and whole-file verification.
//!
//! The receiver verifies every chunk before it writes it, and only reports
//! success when the whole-file hash the sender announced matches what was
//! assembled from verified chunks.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::error::{Error, Result};

/// A BLAKE3 digest, kept as raw bytes plus a hex view for logs and manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Digest(pub [u8; 32]);

impl Digest {
    pub fn of(bytes: &[u8]) -> Self {
        Self(*blake3::hash(bytes).as_bytes())
    }

    pub fn to_hex(self) -> String {
        hex::encode(self.0)
    }

    pub fn from_hex(s: &str) -> Result<Self> {
        let raw = hex::decode(s).map_err(|e| Error::Protocol(format!("bad hex digest: {e}")))?;
        if raw.len() != 32 {
            return Err(Error::Protocol(format!(
                "digest must be 32 bytes, got {}",
                raw.len()
            )));
        }
        let mut out = [0u8; 32];
        out.copy_from_slice(&raw);
        Ok(Self(out))
    }

    /// The digest of the empty input — what a zero-byte file must hash to.
    pub fn empty() -> Self {
        Self(*blake3::hash(b"").as_bytes())
    }
}

impl std::fmt::Display for Digest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.to_hex())
    }
}

/// Incremental whole-file hasher.
pub struct FileHasher(blake3::Hasher);

impl std::fmt::Debug for FileHasher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileHasher(..)")
    }
}

impl FileHasher {
    pub fn new() -> Self {
        Self(blake3::Hasher::new())
    }

    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub fn finish(self) -> Digest {
        Digest(*self.0.finalize().as_bytes())
    }
}

impl Default for FileHasher {
    fn default() -> Self {
        Self::new()
    }
}

/// Hash a byte slice (used for chunk verification on both ends).
pub fn hash_chunk(bytes: &[u8]) -> Digest {
    Digest::of(bytes)
}

/// Hash an entire file by streaming it — never loads the file into memory.
pub fn hash_file(path: &Path) -> Result<Digest> {
    let mut f = File::open(path).map_err(|e| Error::IoAt {
        path: path.to_path_buf(),
        source: e,
    })?;
    let mut hasher = FileHasher::new();
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| Error::IoAt {
            path: path.to_path_buf(),
            source: e,
        })?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finish())
}

/// Hash a byte range of a file without reading the rest of it.
pub fn hash_range(path: &Path, offset: u64, len: u64) -> Result<Digest> {
    let mut f = File::open(path).map_err(|e| Error::IoAt {
        path: path.to_path_buf(),
        source: e,
    })?;
    f.seek(SeekFrom::Start(offset)).map_err(|e| Error::IoAt {
        path: path.to_path_buf(),
        source: e,
    })?;
    let mut hasher = FileHasher::new();
    let mut remaining = len;
    let mut buf = vec![0u8; 1024 * 1024];
    while remaining > 0 {
        let want = std::cmp::min(remaining, buf.len() as u64) as usize;
        let n = f.read(&mut buf[..want]).map_err(|e| Error::IoAt {
            path: path.to_path_buf(),
            source: e,
        })?;
        if n == 0 {
            return Err(Error::Protocol(format!(
                "file ended early at offset {} while hashing {} bytes",
                offset + (len - remaining),
                len
            )));
        }
        hasher.update(&buf[..n]);
        remaining -= n as u64;
    }
    Ok(hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_digest_is_stable() {
        assert_eq!(Digest::of(b""), Digest::empty());
        assert_eq!(
            Digest::empty().to_hex(),
            "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
        );
    }

    #[test]
    fn hex_roundtrip() {
        let d = Digest::of(b"mwri-drop");
        assert_eq!(Digest::from_hex(&d.to_hex()).unwrap(), d);
    }

    #[test]
    fn bad_hex_length_rejected() {
        assert!(Digest::from_hex("abcd").is_err());
    }

    #[test]
    fn chunk_hash_matches_range_hash() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("f.bin");
        let data: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&p, &data).unwrap();

        let whole = hash_file(&p).unwrap();
        let range = hash_range(&p, 0, data.len() as u64).unwrap();
        assert_eq!(whole, range);

        let part = hash_range(&p, 1000, 5000).unwrap();
        assert_eq!(part, Digest::of(&data[1000..6000]));
    }
}
