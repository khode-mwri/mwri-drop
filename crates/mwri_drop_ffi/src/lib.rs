//! UniFFI surface for the Android app.
//!
//! The Kotlin side owns the platform bits — SAF document handles, MediaStore,
//! the foreground service, the WifiLock — and this crate owns the protocol.
//! Nothing about the wire format is reimplemented in Kotlin: the Kotlin test
//! suite drives `verify_frame_hex` on the very same `mwri_drop_core` decoder
//! the desktop CLI uses, which is what makes "any desktop talks to any
//! Android" a build-time property instead of a promise.

uniffi::setup_scaffolding!();

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use mwri_drop_core::discovery;
use mwri_drop_core::frame::{check_version, decode_header, FrameType, HEADER_LEN};
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{self, FileReader, Progress, ReceiveConfig, SendConfig, SourceFile};

/// Errors crossing the FFI boundary. Kotlin sees a sealed exception type.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum FfiError {
    #[error("{msg}")]
    Failure { msg: String },
    #[error("cancelled")]
    Cancelled,
}

impl From<mwri_drop_core::Error> for FfiError {
    fn from(e: mwri_drop_core::Error) -> Self {
        if matches!(e, mwri_drop_core::Error::Cancelled) {
            FfiError::Cancelled
        } else {
            FfiError::Failure { msg: e.to_string() }
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ProgressUpdate {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SentFile {
    pub rel_path: String,
    pub final_name: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ReceivedFile {
    pub rel_path: String,
    pub final_path: String,
    pub renamed_from: Option<String>,
    pub rename_reason: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TransferSummary {
    pub bytes: u64,
    pub files: Vec<SentFile>,
}

/// A source file the Android app has opened through SAF.
///
/// Kotlin implements this over a `content://` URI: `read_range` seeks with
/// `ContentResolver.openFileDescriptor` and reads exactly `len` bytes. Rust
/// never assumes a filesystem path exists.
#[uniffi::export(with_foreign)]
pub trait SourceFileProvider: Send + Sync {
    fn rel_path(&self) -> String;
    fn size(&self) -> u64;
    fn mtime_unix_nanos(&self) -> Option<i64>;
    fn read_range(&self, offset: u64, len: u64) -> Result<Vec<u8>, FfiError>;
}

/// Progress callback into Kotlin. Kept coarse on purpose: crossing the FFI
/// boundary per chunk would cost more than the transfer.
#[uniffi::export(with_foreign)]
pub trait ProgressListener: Send + Sync {
    fn on_progress(&self, update: ProgressUpdate);
}

/// Bridges a Kotlin SAF source into the core's `FileReader`.
struct ProviderReader(Arc<dyn SourceFileProvider>);

impl std::fmt::Debug for ProviderReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ProviderReader(..)")
    }
}

impl FileReader for ProviderReader {
    fn read_at(&self, offset: u64, len: u64) -> mwri_drop_core::Result<Vec<u8>> {
        self.0
            .read_range(offset, len)
            .map_err(|e| mwri_drop_core::Error::Other(e.to_string()))
    }
}

struct ListenerProgress(Arc<dyn ProgressListener>);

impl std::fmt::Debug for ListenerProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ListenerProgress(..)")
    }
}

impl ListenerProgress {
    fn emit(&self, p: mwri_drop_core::transfer::ProgressSnapshot) {
        self.0.on_progress(ProgressUpdate {
            bytes_done: p.bytes_done,
            bytes_total: p.bytes_total,
            files_done: p.files_done,
            files_total: p.files_total,
        });
    }
}

/// The one object Android holds.
#[derive(uniffi::Object)]
pub struct DropClient;

// `send` and `receive` are `async` and drive a Tokio reactor directly
// (`tokio::spawn`, `tokio::time::sleep`, `TcpListener::bind`). UniFFI only
// enters a runtime context for the future when it is told which one to use;
// without this argument the future is polled with no reactor installed and the
// first Tokio call panics, which on Android is a process-wide SIGABRT.
#[uniffi::export(async_runtime = "tokio")]
impl DropClient {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self)
    }

    /// Core version, shown in the Android about screen.
    pub fn version(&self) -> String {
        mwri_drop_core::VERSION.to_string()
    }

    /// Decode one protocol test vector.
    ///
    /// Returns `None` when the bytes are a valid v1 frame, or the name of the
    /// error variant that rejected them (`BadMagic`, `HeaderChecksum`,
    /// `FrameTooLarge`, `InvalidFlags`, `UnknownFrameType`,
    /// `UnsupportedVersion`). This is what lets the Kotlin test suite prove
    /// wire compatibility without a second implementation of the protocol.
    pub fn verify_frame_hex(&self, hex: String) -> Option<String> {
        let bytes = match hex_decode(&hex) {
            Some(b) => b,
            None => return Some("BadHex".to_string()),
        };
        if bytes.len() < HEADER_LEN {
            return Some("Truncated".to_string());
        }
        let mut hbuf = [0u8; HEADER_LEN];
        hbuf.copy_from_slice(&bytes[..HEADER_LEN]);

        let hdr = match decode_header(&hbuf) {
            Ok((h, _)) => h,
            Err(e) => return Some(error_name(&e)),
        };
        if let Err(e) = check_version(hdr.proto_major) {
            return Some(error_name(&e));
        }
        if bytes.len() != HEADER_LEN + hdr.payload_len as usize {
            return Some("LengthMismatch".to_string());
        }
        let _ = FrameType::try_from(hdr.frame_type.as_u8());
        None
    }

    /// Build the QR payload a receiver shows (used when Android is receiving).
    pub fn qr_payload(&self, address: String, code: String) -> Result<String, FfiError> {
        let addr: SocketAddr = address.parse().map_err(|_| FfiError::Failure {
            msg: format!("bad address {address:?}"),
        })?;
        Ok(discovery::qr_payload(addr, &code))
    }

    /// Render a QR code as block characters.
    ///
    /// The Android UI draws this in a monospace `Text`, which scans fine and
    /// avoids pulling a QR library into the app for one screen.
    pub fn qr_ascii(&self, text: String) -> Result<String, FfiError> {
        Ok(discovery::qr_to_string(&text)?)
    }

    /// Discover receivers over mDNS. Blocking; call from a background thread.
    pub fn discover(&self, timeout_ms: u64) -> Result<Vec<String>, FfiError> {
        let peers = discovery::discover(Duration::from_millis(timeout_ms))?;
        Ok(peers
            .into_iter()
            .map(|p| format!("{}|{}|{}", p.addr, p.name, p.platform))
            .collect())
    }

    /// Send files that the app has opened through SAF.
    pub async fn send(
        &self,
        address: String,
        code: String,
        files: Vec<Arc<dyn SourceFileProvider>>,
        streams: u16,
        listener: Option<Arc<dyn ProgressListener>>,
    ) -> Result<TransferSummary, FfiError> {
        let addr: SocketAddr = address.parse().map_err(|_| FfiError::Failure {
            msg: format!("bad receiver address {address:?}"),
        })?;
        let code = PairingCode::parse(&code)?;

        let sources: Vec<SourceFile> = files
            .into_iter()
            .map(|f| {
                let rel = f.rel_path();
                let size = f.size();
                SourceFile {
                    rel_path: rel.clone(),
                    // No filesystem path exists for a content:// URI, and the
                    // engine must not pretend otherwise.
                    abs_path: None,
                    size,
                    mtime_unix_nanos: mtime_unix_nanos_for(f.as_ref()),
                    // SAF documents carry no POSIX mode.
                    mode: None,
                    digest: mwri_drop_core::hash::Digest::empty(),
                    reader: Arc::new(ProviderReader(f)),
                }
            })
            .collect();

        // The whole-file digest is required up front by the protocol. Reading
        // and hashing here costs one extra pass but keeps the receiver's
        // verification honest; the alternative is trusting the sender.
        let mut sources = sources;
        for s in &mut sources {
            let mut hasher = mwri_drop_core::hash::FileHasher::new();
            let mut off = 0u64;
            while off < s.size {
                let len = std::cmp::min(4 * 1024 * 1024, s.size - off);
                let chunk = s.reader.read_at(off, len)?;
                hasher.update(&chunk);
                off += len;
            }
            s.digest = hasher.finish();
        }

        let total: u64 = sources.iter().map(|f| f.size).sum();
        let nfiles = sources.len() as u64;
        let progress = Progress::new(total, nfiles);

        let cfg = SendConfig {
            code,
            streams: (streams as usize).max(1),
            deadline: Duration::from_secs(60),
            device_name: device_name(),
            interrupt_after_bytes: None,
            corrupt_chunk_once: None,
        };

        // Pump progress to Kotlin while the transfer runs.
        let pump = listener.as_ref().map(|l| {
            let l = ListenerProgress(Arc::clone(l));
            let p = Arc::clone(&progress);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    l.emit(p.snapshot());
                }
            })
        });

        let report = transfer::send_to(addr, sources, cfg, Arc::clone(&progress)).await;
        if let Some(h) = pump {
            h.abort();
        }

        let report = report?;
        if let Some(l) = listener {
            ListenerProgress(l).emit(progress.snapshot());
        }

        Ok(TransferSummary {
            bytes: report.bytes_sent,
            files: report
                .files
                .into_iter()
                .map(|f| SentFile {
                    rel_path: f.rel_path,
                    final_name: f.final_name,
                })
                .collect(),
        })
    }

    /// Receive one transfer into `out_dir`.
    ///
    /// `out_dir` is an app-owned directory. The Kotlin side publishes the
    /// result into MediaStore afterwards — see `docs/ANDROID.md`.
    pub async fn receive(
        &self,
        port: u16,
        out_dir: String,
        code: String,
        streams: u16,
        auto_accept: bool,
        listener: Option<Arc<dyn ProgressListener>>,
    ) -> Result<Vec<ReceivedFile>, FfiError> {
        let code = PairingCode::parse(&code)?;
        let listener_ = tokio::net::TcpListener::bind(("0.0.0.0", port))
            .await
            .map_err(|e| FfiError::Failure {
                msg: format!("cannot listen on {port}: {e}"),
            })?;

        let cfg = ReceiveConfig {
            code,
            out_dir: std::path::PathBuf::from(out_dir),
            streams: (streams as usize).max(1),
            deadline: Duration::from_secs(120),
            auto_accept,
            device_name: device_name(),
            host_os: mwri_drop_core::pathsafe::HostOs::Android,
        };

        let progress = Progress::new(0, 0);
        let pump = listener.as_ref().map(|l| {
            let l = ListenerProgress(Arc::clone(l));
            let p = Arc::clone(&progress);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    l.emit(p.snapshot());
                }
            })
        });

        let report = transfer::receive_on(listener_, cfg, Arc::clone(&progress), |_m| true).await;
        if let Some(h) = pump {
            h.abort();
        }

        let report = report?;
        Ok(report
            .files
            .into_iter()
            .map(|f| ReceivedFile {
                rel_path: f.rel_path,
                final_path: f.final_path.display().to_string(),
                renamed_from: f.renamed_from,
                rename_reason: f.rename_reason,
            })
            .collect())
    }
}

fn mtime_unix_nanos_for(p: &dyn SourceFileProvider) -> Option<i64> {
    p.mtime_unix_nanos()
}

fn device_name() -> String {
    "android".to_string()
}

fn error_name(e: &mwri_drop_core::Error) -> String {
    use mwri_drop_core::Error::*;
    match e {
        BadMagic { .. } => "BadMagic",
        HeaderChecksum { .. } => "HeaderChecksum",
        FrameTooLarge { .. } => "FrameTooLarge",
        UnknownFrameType(_) => "UnknownFrameType",
        InvalidFlags(_) => "InvalidFlags",
        UnsupportedVersion { .. } => "UnsupportedVersion",
        _ => "Other",
    }
    .to_string()
}

fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out.push((hi * 16 + lo) as u8);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_vector_passes() {
        let c = DropClient::new();
        // PING with no payload, from the generated vectors.
        assert_eq!(
            c.verify_frame_hex("4d57524400010f000000000053f73509".into()),
            None
        );
    }

    #[test]
    fn bad_crc_is_named() {
        let c = DropClient::new();
        let got = c.verify_frame_hex("4d57524400010f000000000053f73508".into());
        assert_eq!(got.as_deref(), Some("HeaderChecksum"));
    }

    #[test]
    fn bad_magic_is_named() {
        let c = DropClient::new();
        let got =
            c.verify_frame_hex("4d57524400010f000000000053f73509".replace("4d575244", "58585858"));
        assert_eq!(got.as_deref(), Some("BadMagic"));
    }

    #[test]
    fn non_hex_rejected() {
        let c = DropClient::new();
        assert_eq!(c.verify_frame_hex("zz".into()).as_deref(), Some("BadHex"));
    }
}
