//! The sidecar manifest that makes resume possible.
//!
//! For every destination file we keep `<name>.mwridrop-partial` (the bytes)
//! and `<name>.mwridrop-manifest.json` (which chunks are verified). Because
//! the manifest only ever records chunks whose BLAKE3 matched, a resume can
//! trust every entry in it: no verified chunk is ever re-sent.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::chunk::ChunkPlan;
use crate::error::{Error, Result};
use crate::hash::Digest;

pub const MANIFEST_VERSION: u32 = 1;
pub const PARTIAL_SUFFIX: &str = ".mwridrop-partial";
pub const MANIFEST_SUFFIX: &str = ".mwridrop-manifest.json";

/// One file inside a transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Relative path as sent by the sender, before destination sanitizing.
    pub rel_path: String,
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch, when known.
    pub mtime_unix_nanos: Option<i64>,
    /// Unix permission bits, when the sender knows them.
    pub mode: Option<u32>,
    pub chunk_size: u64,
    pub chunk_count: u64,
    /// Whole-file BLAKE3, announced by the sender.
    pub file_digest: String,
    /// Indices of chunks that were received and verified.
    pub verified: Vec<u32>,
}

impl FileEntry {
    pub fn new(rel_path: String, size: u64, file_digest: Digest) -> Self {
        let plan = ChunkPlan::new(size);
        Self {
            rel_path,
            size,
            mtime_unix_nanos: None,
            mode: None,
            chunk_size: plan.chunk_size,
            chunk_count: plan.count(),
            file_digest: file_digest.to_hex(),
            verified: Vec::new(),
        }
    }

    pub fn plan(&self) -> ChunkPlan {
        ChunkPlan::with_chunk_size(self.size, self.chunk_size)
    }

    pub fn is_complete(&self) -> bool {
        self.verified.len() as u64 >= self.chunk_count
    }

    pub fn verified_count(&self) -> usize {
        self.verified.len()
    }

    /// Total bytes already safely on disk. Used for progress and for the
    /// "resumed from X" line the CLI prints.
    pub fn verified_bytes(&self) -> u64 {
        let plan = self.plan();
        self.verified
            .iter()
            .filter_map(|&i| plan.len_of(i as u64))
            .sum()
    }

    /// Record a chunk as verified. Idempotent and order-insensitive.
    pub fn mark_verified(&mut self, index: u32) -> bool {
        if self.verified.contains(&index) {
            return false;
        }
        self.verified.push(index);
        true
    }

    /// Indices still missing, in ascending order — the work list for resume.
    pub fn missing(&self) -> Vec<u32> {
        let mut seen = vec![false; self.chunk_count as usize];
        for &i in &self.verified {
            if (i as u64) < self.chunk_count {
                seen[i as usize] = true;
            }
        }
        seen.iter()
            .enumerate()
            .filter_map(|(i, v)| if *v { None } else { Some(i as u32) })
            .collect()
    }

    /// Drop indices that cannot exist (corrupt or stale manifest).
    pub fn prune(&mut self) {
        let n = self.chunk_count;
        self.verified.retain(|&i| (i as u64) < n);
        self.verified.sort_unstable();
        self.verified.dedup();
    }
}

/// The whole-transfer manifest, one per transfer, written next to the partial file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// Random id tying a manifest to one sender attempt.
    pub transfer_id: String,
    pub files: Vec<FileEntry>,
}

impl Manifest {
    pub fn new(transfer_id: String) -> Self {
        Self {
            version: MANIFEST_VERSION,
            transfer_id,
            files: Vec::new(),
        }
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.size).sum()
    }

    pub fn verified_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.verified_bytes()).sum()
    }

    pub fn is_complete(&self) -> bool {
        self.files.iter().all(|f| f.is_complete())
    }

    pub fn get(&self, rel_path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|f| f.rel_path == rel_path)
    }

    pub fn get_mut(&mut self, rel_path: &str) -> Option<&mut FileEntry> {
        self.files.iter_mut().find(|f| f.rel_path == rel_path)
    }

    /// Parse and sanity-check. A manifest from a future version is refused
    /// rather than half-understood.
    pub fn from_json(s: &str) -> Result<Self> {
        let m: Manifest = serde_json::from_str(s)
            .map_err(|e| Error::Protocol(format!("manifest is not valid JSON: {e}")))?;
        if m.version > MANIFEST_VERSION {
            return Err(Error::Protocol(format!(
                "manifest version {} is newer than supported {}",
                m.version, MANIFEST_VERSION
            )));
        }
        let mut m = m;
        for f in &mut m.files {
            f.prune();
        }
        Ok(m)
    }

    pub fn to_json(&self) -> Result<String> {
        serde_json::to_string_pretty(self)
            .map_err(|e| Error::Protocol(format!("manifest serialization failed: {e}")))
    }

    /// Load a manifest, returning `None` if it does not exist.
    pub fn load(path: &Path) -> Result<Option<Self>> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(Some(Self::from_json(&s)?)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(Error::IoAt {
                path: path.to_path_buf(),
                source: e,
            }),
        }
    }

    /// Write atomically: temp file + rename, so a crash mid-write cannot
    /// leave a half-parsed manifest behind.
    ///
    /// The temp name carries a random suffix. A fixed one meant two writers
    /// aiming at the same manifest — a failed transfer's writer that had not
    /// yet stopped, and the next attempt's — could interleave, and one could
    /// rename the other's half-written file into place.
    pub fn save_atomic(&self, path: &Path) -> Result<()> {
        let json = self.to_json()?;
        let mut suffix = std::ffi::OsString::from(".");
        suffix.push(hex::encode(rand::random::<[u8; 6]>()));
        suffix.push(".tmp");
        let tmp = path.with_extension(suffix);
        std::fs::write(&tmp, json.as_bytes()).map_err(|e| Error::IoAt {
            path: tmp.clone(),
            source: e,
        })?;
        std::fs::rename(&tmp, path).map_err(|e| Error::IoAt {
            path: path.to_path_buf(),
            source: e,
        })?;
        Ok(())
    }
}

/// `foo.txt` -> `foo.txt.mwridrop-partial`, in the same directory.
pub fn partial_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(PARTIAL_SUFFIX);
    PathBuf::from(s)
}

/// `foo.txt` -> `foo.txt.mwridrop-manifest.json`.
pub fn manifest_path(final_path: &Path) -> PathBuf {
    let mut s = final_path.as_os_str().to_os_string();
    s.push(MANIFEST_SUFFIX);
    PathBuf::from(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(size: u64) -> FileEntry {
        FileEntry::new("a.bin".into(), size, Digest::of(b"x"))
    }

    #[test]
    fn sidecar_suffixes() {
        let p = Path::new("/out/foo.txt");
        assert_eq!(partial_path(p), Path::new("/out/foo.txt.mwridrop-partial"));
        assert_eq!(
            manifest_path(p),
            Path::new("/out/foo.txt.mwridrop-manifest.json")
        );
    }

    #[test]
    fn verified_and_missing() {
        let mut e = entry(8 * 1024 * 1024); // 2 chunks
        assert_eq!(e.chunk_count, 2);
        assert_eq!(e.missing(), vec![0, 1]);
        assert!(e.mark_verified(1));
        assert!(!e.mark_verified(1), "mark must be idempotent");
        assert_eq!(e.missing(), vec![0]);
        assert_eq!(e.verified_bytes(), 4 * 1024 * 1024);
        assert!(!e.is_complete());
        e.mark_verified(0);
        assert!(e.is_complete());
    }

    #[test]
    fn empty_file_is_complete_immediately() {
        let e = entry(0);
        assert_eq!(e.chunk_count, 0);
        assert!(e.is_complete());
        assert!(e.missing().is_empty());
    }

    #[test]
    fn corrupt_indices_pruned() {
        let mut e = entry(4 * 1024 * 1024); // 1 chunk
        e.verified = vec![0, 99, 0];
        e.prune();
        assert_eq!(e.verified, vec![0]);
    }

    #[test]
    fn json_roundtrip() {
        let mut m = Manifest::new("abc123".into());
        let mut e = entry(9 * 1024 * 1024);
        e.mark_verified(0);
        m.files.push(e);
        let json = m.to_json().unwrap();
        let back = Manifest::from_json(&json).unwrap();
        assert_eq!(m, back);
    }

    #[test]
    fn newer_manifest_version_refused() {
        let mut m = Manifest::new("x".into());
        m.version = MANIFEST_VERSION + 1;
        let json = serde_json::to_string(&m).unwrap();
        assert!(Manifest::from_json(&json).is_err());
    }

    #[test]
    fn junk_json_refused() {
        assert!(Manifest::from_json("{not json}").is_err());
        assert!(Manifest::from_json("[]").is_err());
    }

    #[test]
    fn save_and_load_atomic() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("m.json");
        let m = Manifest::new("t1".into());
        m.save_atomic(&p).unwrap();
        assert_eq!(Manifest::load(&p).unwrap().unwrap(), m);
        assert!(Manifest::load(&dir.path().join("nope.json"))
            .unwrap()
            .is_none());
    }

    #[test]
    fn total_bytes_sums_files() {
        let mut m = Manifest::new("t".into());
        m.files.push(entry(100));
        m.files.push(entry(200));
        assert_eq!(m.total_bytes(), 300);
    }
}
