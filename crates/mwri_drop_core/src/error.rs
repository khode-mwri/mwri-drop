//! Error types shared by the whole core.
//!
//! Every error is designed so that a receiver can decide, without guessing,
//! whether the transfer is retryable (resume from verified chunks) or fatal.

use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),

    #[error("i/o error at {path}: {source}")]
    IoAt {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    // ---- framing ----
    #[error("bad magic: expected {expected:?}, got {got:?}")]
    BadMagic { expected: [u8; 4], got: [u8; 4] },

    #[error("header checksum mismatch: stored {stored:#010x}, computed {computed:#010x}")]
    HeaderChecksum { stored: u32, computed: u32 },

    #[error("frame payload length {len} exceeds maximum {max}")]
    FrameTooLarge { len: u64, max: u64 },

    #[error("unknown frame type {0:#04x}")]
    UnknownFrameType(u8),

    #[error("invalid frame flags {0:#010b}")]
    InvalidFlags(u8),

    // ---- handshake / protocol ----
    #[error(
        "peer speaks protocol major {peer}, this build supports major {supported}; update required"
    )]
    UnsupportedVersion { peer: u16, supported: u16 },

    #[error("handshake failed: {0}")]
    Handshake(String),

    #[error("pairing code rejected by peer")]
    PairingRejected,

    #[error("peer timed out after {0:?}")]
    Timeout(std::time::Duration),

    #[error("connection closed by peer during {stage}")]
    ConnectionClosed { stage: &'static str },

    #[error("protocol violation: {0}")]
    Protocol(String),

    // ---- transfer ----
    #[error("chunk {index} failed verification: expected {expected}, got {got}")]
    ChunkMismatch {
        index: u32,
        expected: String,
        got: String,
    },

    #[error("whole-file hash mismatch for {path}: expected {expected}, got {got}")]
    FileHashMismatch {
        path: PathBuf,
        expected: String,
        got: String,
    },

    #[error("destination filesystem cannot hold {needed} bytes: {reason}")]
    DestinationTooSmall { needed: u64, reason: String },

    #[error("destination file is busy (locked by another process): {path}")]
    DestinationBusy { path: PathBuf },

    #[error("disk full while writing {path}")]
    DiskFull { path: PathBuf },

    #[error("source changed during transfer: {path} (size {before} -> {after})")]
    SourceChanged {
        path: PathBuf,
        before: u64,
        after: u64,
    },

    // ---- paths ----
    #[error("unsafe path rejected: {0}")]
    UnsafePath(String),

    #[error("name collision could not be resolved for {0}")]
    CollisionUnresolvable(String),

    /// The peer sent an `ERROR` frame instead of the frame we were waiting for.
    ///
    /// Carries the peer's own reason verbatim: the receiver knows *why* it
    /// stopped (an unwritable destination, a full disk, a hash mismatch) and
    /// the sender cannot work that out from a dropped connection. `resumable`
    /// is the peer's answer to "can this be retried from verified chunks?".
    #[error("receiver error ({code}): {message}")]
    PeerError {
        code: String,
        message: String,
        resumable: bool,
    },

    #[error("transfer cancelled")]
    Cancelled,

    #[error("{0}")]
    Other(String),
}

impl Error {
    /// `true` when the caller can safely resume from the sidecar manifest
    /// instead of restarting from byte zero.
    pub fn is_resumable(&self) -> bool {
        match self {
            Error::Io(_)
            | Error::IoAt { .. }
            | Error::Timeout(_)
            | Error::ConnectionClosed { .. }
            | Error::ChunkMismatch { .. }
            | Error::DestinationBusy { .. }
            | Error::SourceChanged { .. }
            | Error::DiskFull { .. } => true,
            // The peer decided; do not second-guess it.
            Error::PeerError { resumable, .. } => *resumable,
            _ => false,
        }
    }

    /// `true` when retrying the exact same operation may succeed
    /// (transient lock, antivirus scan, indexer holding the file).
    pub fn is_transient(&self) -> bool {
        matches!(self, Error::DestinationBusy { .. } | Error::Timeout(_))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumable_classification() {
        assert!(Error::Timeout(std::time::Duration::from_secs(1)).is_resumable());
        assert!(Error::DestinationBusy {
            path: PathBuf::from("x")
        }
        .is_resumable());
        assert!(Error::DestinationBusy {
            path: PathBuf::from("x")
        }
        .is_transient());
        assert!(!Error::UnsafePath("..".into()).is_resumable());
        assert!(!Error::BadMagic {
            expected: *b"MWRD",
            got: *b"XXXX"
        }
        .is_resumable());
    }
}
