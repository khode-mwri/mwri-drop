//! The transfer engine.
//!
//! One control connection carries the handshake, the manifest and the final
//! verification. N data connections carry disjoint sets of chunks, so a fast
//! link on one stream cannot starve the others and a slow stream cannot block
//! a chunk that another stream could have delivered.
//!
//! Invariants this module is responsible for:
//!
//! * a chunk is written only after its BLAKE3 matched;
//! * a verified chunk is never requested twice (resume);
//! * success is reported only after the whole-file hash matched;
//! * a partial file is renamed into place atomically, and only then;
//! * every read has a deadline, so a stalled peer cannot hang the transfer.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Mutex};
use tracing::{debug, info, warn};

use crate::chunk::ChunkPlan;
use crate::error::{Error, Result};
use crate::frame::{self, Frame, FrameType, CHUNK_SIZE};
use crate::handshake::{PairingCode, Receiver, Sender};
use crate::hash::Digest;
use crate::manifest::{self, FileEntry, Manifest};
use crate::pathsafe::{self, DestFs, HostOs, NameAllocator};

/// Parallel TCP connections by default on desktop.
pub const DEFAULT_STREAMS: usize = 4;

/// How many times a single chunk is retried before the transfer fails.
pub const CHUNK_RETRIES: u32 = 3;

/// How long a receiver will spend telling a sender why it gave up.
///
/// Deliberately short: this happens on the failure path, and a peer that has
/// already died must not be able to stall the shutdown for the full transfer
/// deadline.
pub const ERROR_NOTICE_DEADLINE: Duration = Duration::from_secs(2);

/// Payload ceiling for a data frame: 8 bytes of indices + 32-byte digest + chunk.
const CHUNK_FRAME_OVERHEAD: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Tcp,
    Quic,
}

impl std::str::FromStr for Transport {
    type Err = String;
    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.to_ascii_lowercase().as_str() {
            "tcp" => Ok(Transport::Tcp),
            "quic" => Ok(Transport::Quic),
            other => Err(format!("unknown transport {other:?} (want tcp or quic)")),
        }
    }
}

// ------------------------------------------------------------ wire structs

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloMsg {
    pub protocol: String,
    pub app: String,
    pub platform: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HelloAckMsg {
    pub protocol: String,
    pub app: String,
    pub platform: String,
    pub device_name: String,
    pub code_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestFile {
    pub rel_path: String,
    pub size: u64,
    pub mtime_unix_nanos: Option<i64>,
    pub mode: Option<u32>,
    pub chunk_size: u64,
    pub chunk_count: u64,
    pub digest: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestMsg {
    pub transfer_id: String,
    pub files: Vec<ManifestFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AckFile {
    pub rel_path: String,
    pub final_name: String,
    pub verified: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestAckMsg {
    pub accepted: bool,
    pub reason: Option<String>,
    pub data_port: u16,
    pub data_token: String,
    pub streams: usize,
    pub files: Vec<AckFile>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompleteMsg {
    pub ok: bool,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ErrorMsg {
    pub code: String,
    pub message: String,
    pub resumable: bool,
}

// --------------------------------------------------------------- sources

/// Reads source bytes at an absolute offset.
///
/// The Android app reads files through the Storage Access Framework, where a
/// file is a `content://` URI handled by a provider — there is no filesystem
/// path to open. Rather than special-case Android in the engine, every source
/// is a `FileReader`: the desktop implementation opens a file, the Android one
/// asks its content provider.
pub trait FileReader: Send + Sync + std::fmt::Debug {
    fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>>;
}

/// The ordinary desktop implementation: a file on disk.
#[derive(Debug)]
pub struct PathReader {
    path: PathBuf,
}

impl PathReader {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }
}

impl FileReader for PathReader {
    fn read_at(&self, offset: u64, len: u64) -> Result<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(&self.path).map_err(|e| Error::IoAt {
            path: self.path.clone(),
            source: e,
        })?;
        f.seek(SeekFrom::Start(offset)).map_err(|e| Error::IoAt {
            path: self.path.clone(),
            source: e,
        })?;
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf).map_err(|e| Error::IoAt {
            path: self.path.clone(),
            source: e,
        })?;
        Ok(buf)
    }
}

/// A file that will be sent, with everything the receiver needs to recreate it.
#[derive(Debug, Clone)]
pub struct SourceFile {
    pub rel_path: String,
    pub abs_path: Option<PathBuf>,
    pub size: u64,
    pub mtime_unix_nanos: Option<i64>,
    pub mode: Option<u32>,
    pub digest: Digest,
    pub reader: Arc<dyn FileReader>,
}

impl SourceFile {
    pub fn plan(&self) -> ChunkPlan {
        ChunkPlan::new(self.size)
    }
}

fn platform_tag() -> &'static str {
    crate::platform_tag()
}

fn mtime_nanos(md: &std::fs::Metadata) -> Option<i64> {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
}

#[cfg(unix)]
fn mode_bits(md: &std::fs::Metadata) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    Some(md.permissions().mode() & 0o7777)
}

#[cfg(not(unix))]
fn mode_bits(_md: &std::fs::Metadata) -> Option<u32> {
    // Windows has no POSIX mode; sending one would be a lie.
    None
}

/// Walk the given paths and produce a deterministic, sorted source list.
///
/// Symlinks are skipped unless `follow_symlinks`, and the skip is reported
/// through `warn` so the CLI can show it — a skipped file is never silent.
pub fn collect_sources(
    paths: &[PathBuf],
    follow_symlinks: bool,
    warn: &mut dyn FnMut(String),
) -> Result<Vec<SourceFile>> {
    let mut out: Vec<SourceFile> = Vec::new();

    for root in paths {
        let md = std::fs::symlink_metadata(root).map_err(|e| Error::IoAt {
            path: root.clone(),
            source: e,
        })?;

        if md.file_type().is_symlink() {
            if !follow_symlinks {
                warn(format!(
                    "skipping symlink {} (use --follow-symlinks to send its target)",
                    root.display()
                ));
                continue;
            }
            let target_md = std::fs::metadata(root).map_err(|e| Error::IoAt {
                path: root.clone(),
                source: e,
            })?;
            if target_md.is_dir() {
                let base = root
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .to_path_buf();
                walk_dir(root, &base, follow_symlinks, warn, &mut out)?;
            } else {
                let name = root
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                push_file(root, name, &mut out)?;
            }
            continue;
        }

        if md.is_dir() {
            let base = root
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf();
            walk_dir(root, &base, follow_symlinks, warn, &mut out)?;
        } else {
            let name = root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            push_file(root, name, &mut out)?;
        }
    }

    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    Ok(out)
}

fn walk_dir(
    dir: &Path,
    base: &Path,
    follow_symlinks: bool,
    warn: &mut dyn FnMut(String),
    out: &mut Vec<SourceFile>,
) -> Result<()> {
    let entries = std::fs::read_dir(dir).map_err(|e| Error::IoAt {
        path: dir.to_path_buf(),
        source: e,
    })?;

    // read_dir order is filesystem-dependent; sort so manifests are stable.
    let mut children: Vec<PathBuf> = Vec::new();
    for e in entries {
        let e = e.map_err(|e| Error::IoAt {
            path: dir.to_path_buf(),
            source: e,
        })?;
        children.push(e.path());
    }
    children.sort();

    for child in children {
        let md = std::fs::symlink_metadata(&child).map_err(|e| Error::IoAt {
            path: child.clone(),
            source: e,
        })?;

        if md.file_type().is_symlink() {
            if !follow_symlinks {
                warn(format!(
                    "skipping symlink {} (use --follow-symlinks to send its target)",
                    child.display()
                ));
                continue;
            }
            let target_md = std::fs::metadata(&child).map_err(|e| Error::IoAt {
                path: child.clone(),
                source: e,
            })?;
            if target_md.is_dir() {
                walk_dir(&child, base, follow_symlinks, warn, out)?;
            } else {
                push_file_with_base(&child, base, out)?;
            }
            continue;
        }

        if md.is_dir() {
            walk_dir(&child, base, follow_symlinks, warn, out)?;
        } else {
            push_file_with_base(&child, base, out)?;
        }
    }
    Ok(())
}

fn push_file_with_base(path: &Path, base: &Path, out: &mut Vec<SourceFile>) -> Result<()> {
    let rel = path
        .strip_prefix(base)
        .map_err(|_| {
            Error::Other(format!(
                "{} is not under {}",
                path.display(),
                base.display()
            ))
        })?
        .to_string_lossy()
        .replace('\\', "/");
    push_file(path, rel, out)
}

fn push_file(abs: &Path, rel: String, out: &mut Vec<SourceFile>) -> Result<()> {
    let md = std::fs::metadata(abs).map_err(|e| Error::IoAt {
        path: abs.to_path_buf(),
        source: e,
    })?;

    // Reject unsafe names at the source rather than discovering them later.
    pathsafe::validate_relative(&rel)?;

    let digest = crate::hash::hash_file(abs)?;
    out.push(SourceFile {
        rel_path: rel,
        abs_path: Some(abs.to_path_buf()),
        size: md.len(),
        mtime_unix_nanos: mtime_nanos(&md),
        mode: mode_bits(&md),
        digest,
        reader: Arc::new(PathReader::new(abs.to_path_buf())),
    });
    Ok(())
}

// -------------------------------------------------------------- progress

/// Snapshot of transfer progress, safe to read from any task.
#[derive(Debug, Default)]
pub struct Progress {
    bytes_done: AtomicU64,
    bytes_total: AtomicU64,
    files_done: AtomicU64,
    files_total: AtomicU64,
}

impl Progress {
    pub fn new(bytes_total: u64, files_total: u64) -> Arc<Self> {
        Arc::new(Self {
            bytes_done: AtomicU64::new(0),
            bytes_total: AtomicU64::new(bytes_total),
            files_done: AtomicU64::new(0),
            files_total: AtomicU64::new(files_total),
        })
    }

    pub fn add_bytes(&self, n: u64) {
        self.bytes_done.fetch_add(n, Ordering::Relaxed);
    }

    pub fn file_finished(&self) {
        self.files_done.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> ProgressSnapshot {
        ProgressSnapshot {
            bytes_done: self.bytes_done.load(Ordering::Relaxed),
            bytes_total: self.bytes_total.load(Ordering::Relaxed),
            files_done: self.files_done.load(Ordering::Relaxed),
            files_total: self.files_total.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProgressSnapshot {
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub files_done: u64,
    pub files_total: u64,
}

impl ProgressSnapshot {
    pub fn fraction(&self) -> f64 {
        if self.bytes_total == 0 {
            1.0
        } else {
            self.bytes_done as f64 / self.bytes_total as f64
        }
    }
}

// ---------------------------------------------------------------- config

#[derive(Debug, Clone)]
pub struct SendConfig {
    pub code: PairingCode,
    pub streams: usize,
    pub deadline: Duration,
    pub device_name: String,
    /// Test/fault-injection hook: drop the connection once this many bytes have
    /// been acknowledged. `None` in every real run. Used by the resume tests to
    /// kill a transfer at a deterministic point.
    pub interrupt_after_bytes: Option<u64>,
    /// Test/fault-injection hook: corrupt this chunk index the first time it is
    /// sent, leaving the advertised digest intact. The receiver must notice,
    /// ask for that chunk again, and the transfer must still end byte-perfect.
    /// `None` in every real run.
    pub corrupt_chunk_once: Option<u32>,
}

impl SendConfig {
    pub fn new(code: PairingCode) -> Self {
        Self {
            code,
            streams: DEFAULT_STREAMS,
            deadline: Duration::from_secs(60),
            device_name: hostname(),
            interrupt_after_bytes: None,
            corrupt_chunk_once: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReceiveConfig {
    pub code: PairingCode,
    pub out_dir: PathBuf,
    pub streams: usize,
    pub deadline: Duration,
    pub auto_accept: bool,
    pub device_name: String,
    pub host_os: HostOs,
}

impl ReceiveConfig {
    pub fn new(code: PairingCode, out_dir: PathBuf) -> Self {
        Self {
            code,
            out_dir,
            streams: DEFAULT_STREAMS,
            deadline: Duration::from_secs(120),
            auto_accept: false,
            device_name: hostname(),
            host_os: HostOs::current(),
        }
    }
}

fn hostname() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "mwri-drop".to_string())
}

#[derive(Debug, Clone)]
pub struct SendReport {
    pub files: Vec<SendFileResult>,
    pub bytes_sent: u64,
}

#[derive(Debug, Clone)]
pub struct SendFileResult {
    pub rel_path: String,
    pub final_name: String,
}

#[derive(Debug, Clone)]
pub struct ReceiveReport {
    pub files: Vec<ReceivedFile>,
    pub bytes_received: u64,
}

#[derive(Debug, Clone)]
pub struct ReceivedFile {
    pub rel_path: String,
    pub final_path: PathBuf,
    pub renamed_from: Option<String>,
    pub rename_reason: Option<String>,
}

// --------------------------------------------------------------- helpers
//
// These are generic over the stream type on purpose: the control channel works
// identically over a TCP socket and over a QUIC bidirectional stream, and the
// handshake must not be written twice.

async fn send_json<S, T>(stream: &mut S, ty: FrameType, value: &T, deadline: Duration) -> Result<()>
where
    S: AsyncWrite + Unpin,
    T: Serialize,
{
    let payload = serde_json::to_vec(value)
        .map_err(|e| Error::Protocol(format!("serialize {}: {e}", ty.name())))?;
    let f = Frame::new(ty, payload)?;
    frame::write_frame(stream, &f, deadline).await
}

async fn recv_expect<S>(stream: &mut S, want: FrameType, deadline: Duration) -> Result<Vec<u8>>
where
    S: AsyncRead + Unpin,
{
    let f = frame::read_frame(stream, deadline).await?;
    // A peer that stops mid-transfer says why in an ERROR frame. Treating that
    // as "wrong frame type" would turn "destination is not writable" into a
    // bare EOF the user cannot act on, so unwrap it first.
    if f.frame_type == FrameType::Error {
        return Err(peer_error(&f.payload));
    }
    if f.frame_type != want {
        return Err(Error::Protocol(format!(
            "expected {}, got {}",
            want.name(),
            f.frame_type.name()
        )));
    }
    Ok(f.payload)
}

/// Decode an `ERROR` frame payload into an error the user can read.
///
/// The framed message has a `code`, a human `message` and whether the peer
/// thinks the transfer can be resumed; all three are the receiver's knowledge,
/// not ours, so they are passed through verbatim.
pub fn peer_error(payload: &[u8]) -> Error {
    match serde_json::from_slice::<ErrorMsg>(payload) {
        Ok(m) => Error::PeerError {
            code: m.code,
            message: m.message,
            resumable: m.resumable,
        },
        Err(e) => Error::Protocol(format!(
            "peer sent an ERROR frame that does not decode ({e}); {} bytes",
            payload.len()
        )),
    }
}

/// Best-effort: tell the sender why this transfer is about to fail.
///
/// Only valid *after* the manifest has been acknowledged, because before that
/// the sender is still waiting for a frame of its own and an unexpected ERROR
/// would itself be a protocol violation. Every failure here is swallowed: the
/// original error is the one that matters, and the peer may already be gone.
pub(crate) async fn send_error_notice<S>(control: &mut S, e: &Error)
where
    S: AsyncWrite + Unpin,
{
    let msg = ErrorMsg {
        code: error_code(e).into(),
        message: e.to_string(),
        resumable: e.is_resumable(),
    };
    let _ = tokio::time::timeout(
        ERROR_NOTICE_DEADLINE,
        send_json(control, FrameType::Error, &msg, ERROR_NOTICE_DEADLINE),
    )
    .await;
}

fn tune_tcp(s: &TcpStream) {
    let _ = s.set_nodelay(true);
    // Buffers up to 4 MiB where the OS allows it; failures are non-fatal
    // because not every kernel will grant it.
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        let fd = s.as_raw_fd();
        let sz: libc::c_int = 4 * 1024 * 1024;
        unsafe {
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                &sz as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_RCVBUF,
                &sz as *const _ as *const libc::c_void,
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
    }
    let _ = s;
}

fn chunk_payload(file_idx: u32, chunk_idx: u32, digest: &Digest, bytes: &[u8]) -> Vec<u8> {
    let mut p = Vec::with_capacity(CHUNK_FRAME_OVERHEAD + bytes.len());
    p.extend_from_slice(&file_idx.to_be_bytes());
    p.extend_from_slice(&chunk_idx.to_be_bytes());
    p.extend_from_slice(&digest.0);
    p.extend_from_slice(bytes);
    p
}

fn parse_chunk_payload(payload: &[u8]) -> Result<(u32, u32, Digest, &[u8])> {
    if payload.len() < CHUNK_FRAME_OVERHEAD {
        return Err(Error::Protocol(format!(
            "CHUNK_DATA too short: {} bytes",
            payload.len()
        )));
    }
    let file_idx = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
    let chunk_idx = u32::from_be_bytes([payload[4], payload[5], payload[6], payload[7]]);
    let mut d = [0u8; 32];
    d.copy_from_slice(&payload[8..40]);
    Ok((
        file_idx,
        chunk_idx,
        Digest(d),
        &payload[CHUNK_FRAME_OVERHEAD..],
    ))
}

// ---------------------------------------------------------------- sender

/// What the sender learns from the control channel before any byte moves.
#[derive(Debug)]
pub(crate) struct SenderSession {
    pub(crate) mack: ManifestAckMsg,
    pub(crate) token: Vec<u8>,
    pub(crate) work: Vec<(u32, u32)>,
}

/// Handshake, pairing and manifest exchange over the control channel.
///
/// Deliberately generic over the stream: these bytes must be identical over a
/// TCP socket and over a QUIC bidirectional stream, and writing the handshake
/// twice is exactly how the two transports would drift apart.
pub(crate) async fn sender_negotiate<S>(
    control: &mut S,
    cfg: &SendConfig,
    files: &[SourceFile],
) -> Result<SenderSession>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello = HelloMsg {
        protocol: format!("{}.{}", frame::PROTO_MAJOR, frame::PROTO_MINOR),
        app: format!("mwri-drop {}", crate::VERSION),
        platform: platform_tag().into(),
        device_name: cfg.device_name.clone(),
    };
    let hello_bytes = serde_json::to_vec(&hello).map_err(|e| Error::Other(e.to_string()))?;
    send_json(control, FrameType::Hello, &hello, cfg.deadline).await?;
    let ack_raw = recv_expect(control, FrameType::HelloAck, cfg.deadline).await?;
    let ack: HelloAckMsg = serde_json::from_slice(&ack_raw)
        .map_err(|e| Error::Protocol(format!("bad HELLO_ACK: {e}")))?;
    debug!(peer = %ack.device_name, "hello ack");

    if ack.code_required {
        let (sender, msg_a) = Sender::begin(&cfg.code, &hello_bytes, &ack_raw)?;
        let f = Frame::new(FrameType::PairBegin, msg_a)?;
        frame::write_frame(control, &f, cfg.deadline).await?;

        let msg_b = recv_expect(control, FrameType::PairResponse, cfg.deadline).await?;
        let tag_r = recv_expect(control, FrameType::PairConfirm, cfg.deadline).await?;

        let (_session, tag_s) = sender.finish(&msg_b, &tag_r)?;
        let f = Frame::new(FrameType::PairConfirm, tag_s.to_vec())?;
        frame::write_frame(control, &f, cfg.deadline).await?;
    }

    let transfer_id = hex::encode(rand::random::<[u8; 16]>());
    let manifest = ManifestMsg {
        transfer_id,
        files: files
            .iter()
            .map(|f| ManifestFile {
                rel_path: f.rel_path.clone(),
                size: f.size,
                mtime_unix_nanos: f.mtime_unix_nanos,
                mode: f.mode,
                chunk_size: CHUNK_SIZE,
                chunk_count: f.plan().count(),
                digest: f.digest.to_hex(),
            })
            .collect(),
    };
    send_json(control, FrameType::Manifest, &manifest, cfg.deadline).await?;

    let ack_raw = recv_expect(control, FrameType::ManifestAck, cfg.deadline).await?;
    let mack: ManifestAckMsg = serde_json::from_slice(&ack_raw)
        .map_err(|e| Error::Protocol(format!("bad MANIFEST_ACK: {e}")))?;
    if !mack.accepted {
        // The receiver's own words, verbatim: it is the only side that knows
        // whether a human said no, or nothing was asked at all.
        let why = mack.reason.unwrap_or_else(|| "no reason given".into());
        return Err(Error::Other(format!(
            "the receiver declined the transfer: {why}"
        )));
    }

    let token = hex::decode(&mack.data_token)
        .map_err(|_| Error::Protocol("data_token is not hex".into()))?;
    if token.len() != 32 {
        return Err(Error::Protocol("data_token must be 32 bytes".into()));
    }

    // Which chunks still need sending, per the receiver's resume state.
    let mut verified: Vec<Vec<u32>> = vec![Vec::new(); files.len()];
    for ackf in &mack.files {
        if let Some(i) = files.iter().position(|f| f.rel_path == ackf.rel_path) {
            verified[i] = ackf.verified.clone();
        }
    }

    let mut work: Vec<(u32, u32)> = Vec::new();
    for (fi, f) in files.iter().enumerate() {
        let plan = f.plan();
        for ci in 0..plan.count() {
            if !verified[fi].contains(&(ci as u32)) {
                work.push((fi as u32, ci as u32));
            }
        }
    }
    info!(
        chunks = work.len(),
        streams = mack.streams,
        "control channel negotiated"
    );

    Ok(SenderSession { mack, token, work })
}

/// Announce each whole-file digest and require the receiver to confirm it.
///
/// Chunk-level success is never reported as transfer success; this is the step
/// that decides.
pub(crate) async fn sender_verify<S>(
    control: &mut S,
    cfg: &SendConfig,
    files: &[SourceFile],
    progress: &Progress,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    for (fi, f) in files.iter().enumerate() {
        let mut payload = Vec::with_capacity(36);
        payload.extend_from_slice(&(fi as u32).to_be_bytes());
        payload.extend_from_slice(&f.digest.0);
        let frame = Frame::new(FrameType::FileHash, payload)?;
        frame::write_frame(control, &frame, cfg.deadline).await?;

        let done = recv_expect(control, FrameType::FileDone, cfg.deadline).await?;
        if done.len() != 5 {
            return Err(Error::Protocol("FILE_DONE must be 5 bytes".into()));
        }
        let got_idx = u32::from_be_bytes([done[0], done[1], done[2], done[3]]);
        let status = done[4];
        if got_idx != fi as u32 {
            return Err(Error::Protocol("FILE_DONE out of order".into()));
        }
        if status != 0 {
            return Err(Error::FileHashMismatch {
                path: PathBuf::from(&f.rel_path),
                expected: f.digest.to_hex(),
                got: "receiver reported mismatch".into(),
            });
        }
        progress.file_finished();
    }

    send_json(
        control,
        FrameType::TransferComplete,
        &CompleteMsg {
            ok: true,
            detail: None,
        },
        cfg.deadline,
    )
    .await?;
    let _ = frame::read_frame(control, cfg.deadline).await;
    Ok(())
}

/// Send `files` to a receiver at `addr`, using `cfg.code` for pairing.
pub async fn send_to(
    addr: SocketAddr,
    files: Vec<SourceFile>,
    cfg: SendConfig,
    progress: Arc<Progress>,
) -> Result<SendReport> {
    let mut control = tokio::time::timeout(cfg.deadline, TcpStream::connect(addr))
        .await
        .map_err(|_| Error::Timeout(cfg.deadline))?
        .map_err(Error::Io)?;
    tune_tcp(&control);

    let session = sender_negotiate(&mut control, &cfg, &files).await?;
    let SenderSession { mack, token, work } = session;
    // ---- data connections ----
    let data_addr = SocketAddr::new(addr.ip(), mack.data_port);
    let nstreams = mack.streams.max(1);
    let work = Arc::new(work);
    let files = Arc::new(files);
    let token = Arc::new(token);
    let sent_counter = Arc::new(AtomicU64::new(0));

    let mut handles = Vec::new();
    for stream_id in 0..nstreams {
        let work = Arc::clone(&work);
        let files = Arc::clone(&files);
        let token = Arc::clone(&token);
        let progress = Arc::clone(&progress);
        let counter = Arc::clone(&sent_counter);
        let deadline = cfg.deadline;
        let interrupt = cfg.interrupt_after_bytes;
        let corrupt = cfg.corrupt_chunk_once;
        handles.push(tokio::spawn(async move {
            sender_stream(
                stream_id, nstreams, data_addr, token, work, files, deadline, progress, counter,
                interrupt, corrupt,
            )
            .await
        }));
    }

    let mut sent_bytes = 0u64;
    for h in handles {
        sent_bytes += h
            .await
            .map_err(|e| Error::Other(format!("stream task panicked: {e}")))??;
    }

    // ---- whole-file verification ----
    sender_verify(&mut control, &cfg, files.as_slice(), &progress).await?;

    Ok(SendReport {
        files: files
            .iter()
            .zip(mack.files.iter())
            .map(|(f, a)| SendFileResult {
                rel_path: f.rel_path.clone(),
                final_name: a.final_name.clone(),
            })
            .collect(),
        bytes_sent: sent_bytes,
    })
}

/// One TCP data connection: connect, then run the stream protocol on it.
#[allow(clippy::too_many_arguments)]
async fn sender_stream(
    stream_id: usize,
    nstreams: usize,
    addr: SocketAddr,
    token: Arc<Vec<u8>>,
    work: Arc<Vec<(u32, u32)>>,
    files: Arc<Vec<SourceFile>>,
    deadline: Duration,
    progress: Arc<Progress>,
    sent_counter: Arc<AtomicU64>,
    interrupt_after_bytes: Option<u64>,
    corrupt_chunk_once: Option<u32>,
) -> Result<u64> {
    let mut sock = TcpStream::connect(addr).await.map_err(Error::Io)?;
    tune_tcp(&sock);

    sender_stream_on(
        &mut sock,
        stream_id,
        nstreams,
        &token,
        work,
        files,
        deadline,
        progress,
        sent_counter,
        interrupt_after_bytes,
        corrupt_chunk_once,
    )
    .await
}

/// The data-stream protocol, over any bidirectional stream.
///
/// Shared by TCP and QUIC on purpose: a chunk is framed identically on both, so
/// this is where "disjoint chunk sets, verify before ack, retry only the bad
/// chunk" actually lives.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn sender_stream_on<S>(
    sock: &mut S,
    stream_id: usize,
    nstreams: usize,
    token: &[u8],
    work: Arc<Vec<(u32, u32)>>,
    files: Arc<Vec<SourceFile>>,
    deadline: Duration,
    progress: Arc<Progress>,
    sent_counter: Arc<AtomicU64>,
    interrupt_after_bytes: Option<u64>,
    corrupt_chunk_once: Option<u32>,
) -> Result<u64>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Identify this stream to the receiver.
    let mut hello = Vec::with_capacity(36);
    hello.extend_from_slice(token);
    hello.extend_from_slice(&(stream_id as u32).to_be_bytes());
    sock.write_all(&hello).await.map_err(Error::Io)?;

    let mut sent = 0u64;

    for (n, &(fi, ci)) in work.iter().enumerate() {
        if n % nstreams != stream_id {
            continue;
        }
        let file = &files[fi as usize];
        let plan = file.plan();
        let range = plan
            .range(ci as u64)
            .ok_or_else(|| Error::Protocol("chunk index out of range".into()))?;

        // Read the chunk through the source abstraction, off the reactor
        // thread: a file read (or an Android content provider call) blocks.
        let reader = Arc::clone(&file.reader);
        let (offset, len) = (range.start, range.end - range.start);
        let buf = tokio::task::spawn_blocking(move || reader.read_at(offset, len))
            .await
            .map_err(|e| Error::Other(format!("read task failed: {e}")))??;

        let digest = Digest::of(&buf);

        let mut attempt = 0u32;
        // Fault injection: corrupt this chunk's *bytes* on the first attempt
        // while leaving its advertised digest honest, so the receiver must
        // catch it and ask for the chunk again.
        let mut corrupted_already = false;
        loop {
            let payload = if !corrupted_already && corrupt_chunk_once == Some(ci) {
                corrupted_already = true;
                let mut c = buf.clone();
                if let Some(b) = c.first_mut() {
                    *b ^= 0xFF;
                }
                chunk_payload(fi, ci, &digest, &c)
            } else {
                chunk_payload(fi, ci, &digest, &buf)
            };
            let frame = Frame::new(FrameType::ChunkData, payload)?;
            frame::write_frame(sock, &frame, deadline).await?;

            let ack = recv_expect(sock, FrameType::ChunkAck, deadline).await?;
            if ack.len() != 9 {
                return Err(Error::Protocol("CHUNK_ACK must be 9 bytes".into()));
            }
            match ack[8] {
                0 => {
                    sent += len;
                    progress.add_bytes(len);
                    let total = sent_counter.fetch_add(len, Ordering::Relaxed) + len;
                    if let Some(limit) = interrupt_after_bytes {
                        if total >= limit {
                            return Err(Error::Other(
                                "simulated interruption (test fault injection)".into(),
                            ));
                        }
                    }
                    break;
                }
                1 => {
                    attempt += 1;
                    if attempt > CHUNK_RETRIES {
                        return Err(Error::ChunkMismatch {
                            index: ci,
                            expected: digest.to_hex(),
                            got: "receiver rejected after retries".into(),
                        });
                    }
                    warn!(chunk = ci, attempt, "retrying chunk after digest mismatch");
                }
                other => {
                    return Err(Error::Protocol(format!(
                        "receiver reported fatal write failure (status {other})"
                    )))
                }
            }
        }
    }

    Ok(sent)
}

/// What the receiver knows once the control channel has been negotiated.
pub(crate) struct ReceiverSession {
    pub(crate) plan: ReceivePlan,
    pub(crate) token: [u8; 32],
}

/// Receiver half of the control-channel exchange: greet, pair, take the
/// manifest, ask for consent, plan the destination, acknowledge.
///
/// `data_port` is how the sender learns where to open data connections. TCP
/// announces a real port; QUIC passes 0, because its streams live on the
/// connection it already has. Everything else is byte-identical, which is the
/// whole point of keeping this generic.
pub(crate) async fn receiver_negotiate<S>(
    control: &mut S,
    cfg: &ReceiveConfig,
    confirm: &(impl Fn(&ManifestMsg) -> bool + Send + Sync),
    data_port: u16,
) -> Result<ReceiverSession>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let hello_raw = recv_expect(control, FrameType::Hello, cfg.deadline).await?;
    let hello: HelloMsg = serde_json::from_slice(&hello_raw)
        .map_err(|e| Error::Protocol(format!("bad HELLO: {e}")))?;

    let our_hello = HelloAckMsg {
        protocol: format!("{}.{}", frame::PROTO_MAJOR, frame::PROTO_MINOR),
        app: format!("mwri-drop {}", crate::VERSION),
        platform: platform_tag().into(),
        device_name: cfg.device_name.clone(),
        code_required: true,
    };
    let our_hello_bytes =
        serde_json::to_vec(&our_hello).map_err(|e| Error::Other(e.to_string()))?;
    send_json(control, FrameType::HelloAck, &our_hello, cfg.deadline).await?;

    let msg_a = recv_expect(control, FrameType::PairBegin, cfg.deadline).await?;
    let (receiver, msg_b) = Receiver::begin(&cfg.code, &msg_a, &hello_raw, &our_hello_bytes)?;
    let f = Frame::new(FrameType::PairResponse, msg_b)?;
    frame::write_frame(control, &f, cfg.deadline).await?;

    let pending = receiver.accept()?;
    let tag_r = pending.tag_r;
    let f = Frame::new(FrameType::PairConfirm, tag_r.to_vec())?;
    frame::write_frame(control, &f, cfg.deadline).await?;

    let tag_s = recv_expect(control, FrameType::PairConfirm, cfg.deadline).await?;
    let _session = pending.verify_sender(&tag_s)?;
    info!(sender = %hello.device_name, "pairing confirmed");

    let manifest_raw = recv_expect(control, FrameType::Manifest, cfg.deadline).await?;
    let manifest: ManifestMsg = serde_json::from_slice(&manifest_raw)
        .map_err(|e| Error::Protocol(format!("bad MANIFEST: {e}")))?;

    // Build the destination plan: validate, sanitize, de-collide, check space.
    let plan = match build_plan(&manifest, cfg) {
        Ok(p) => p,
        Err(e) => {
            let msg = ErrorMsg {
                code: error_code(&e).into(),
                message: e.to_string(),
                resumable: e.is_resumable(),
            };
            let _ = send_json(control, FrameType::Error, &msg, cfg.deadline).await;
            return Err(e);
        }
    };

    if !cfg.auto_accept && !confirm(&manifest) {
        let ack = ManifestAckMsg {
            accepted: false,
            // "declined by receiver" made the sender print
            // "receiver declined the transfer: declined by receiver". Say
            // something the recipient can act on instead.
            reason: Some(
                "not accepted at the receiver's prompt; use --yes to accept unattended".into(),
            ),
            data_port: 0,
            data_token: String::new(),
            streams: 0,
            files: Vec::new(),
        };
        send_json(control, FrameType::ManifestAck, &ack, cfg.deadline).await?;
        return Err(Error::Cancelled);
    }

    // Only now, with consent given, may anything touch the destination.
    //
    // A failure here happens after the manifest was read, so the sender is
    // waiting for MANIFEST_ACK: without an explicit ERROR it would only ever
    // see the connection drop and report "early eof".
    if let Err(e) = prepare_destination(&plan, &cfg.out_dir) {
        send_error_notice(control, &e).await;
        return Err(e);
    }

    let token: [u8; 32] = rand::random();
    let ack = ManifestAckMsg {
        accepted: true,
        reason: None,
        data_port,
        data_token: hex::encode(token),
        streams: cfg.streams.max(1),
        files: plan
            .files
            .iter()
            .map(|p| AckFile {
                rel_path: p.entry.rel_path.clone(),
                final_name: p.final_name.clone(),
                verified: p.entry.verified.clone(),
            })
            .collect(),
    };
    send_json(control, FrameType::ManifestAck, &ack, cfg.deadline).await?;
    info!(port = data_port, streams = ack.streams, "manifest accepted");

    Ok(ReceiverSession { plan, token })
}

/// Verify each whole file as the sender announces it, then acknowledge the
/// transfer as a whole. Generic for the same reason as the sender side.
pub(crate) async fn receiver_verify<S>(
    control: &mut S,
    state: &Arc<ReceiverState>,
    cfg: &ReceiveConfig,
) -> Result<Vec<ReceivedFile>>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    let mut received = Vec::new();
    loop {
        let f = frame::read_frame(control, cfg.deadline).await?;
        match f.frame_type {
            FrameType::FileHash => {
                if f.payload.len() != 36 {
                    return Err(Error::Protocol("FILE_HASH must be 36 bytes".into()));
                }
                let fi =
                    u32::from_be_bytes([f.payload[0], f.payload[1], f.payload[2], f.payload[3]]);
                let mut want = [0u8; 32];
                want.copy_from_slice(&f.payload[4..36]);
                let want = Digest(want);

                let entry = match finalize_file(state, fi, &want).await {
                    Ok(e) => e,
                    Err(e) => {
                        warn!(file = fi, error = %e, "final verification failed");
                        return Err(e);
                    }
                };
                received.push(entry);

                let mut done = Vec::with_capacity(5);
                done.extend_from_slice(&fi.to_be_bytes());
                done.push(0u8);
                let frame = Frame::new(FrameType::FileDone, done)?;
                frame::write_frame(control, &frame, cfg.deadline).await?;
            }
            FrameType::TransferComplete => {
                send_json(
                    control,
                    FrameType::TransferComplete,
                    &CompleteMsg {
                        ok: true,
                        detail: None,
                    },
                    cfg.deadline,
                )
                .await?;
                break;
            }
            other => {
                return Err(Error::Protocol(format!(
                    "unexpected {} during verification",
                    other.name()
                )))
            }
        }
    }
    Ok(received)
}

/// Accept one transfer on `listener` and write it under `cfg.out_dir`.
pub async fn receive_on(
    listener: TcpListener,
    cfg: ReceiveConfig,
    progress: Arc<Progress>,
    confirm: impl Fn(&ManifestMsg) -> bool + Send + Sync + 'static,
) -> Result<ReceiveReport> {
    let (control, peer) = listener.accept().await.map_err(Error::Io)?;
    receive_control(control, peer, &cfg, progress, &confirm).await
}

/// Serve transfer after transfer on the same listener, until the process is
/// interrupted.
///
/// A receiver that exits after one transfer makes the *second* send fail with
/// "connection refused", and the user has to restart the receiver and read out
/// a new code. The pairing code therefore stays valid for the lifetime of the
/// process: it gates the first pairing, and nothing was restarted in between.
///
/// A failed transfer is reported and the receiver keeps serving; only an error
/// on the listener itself (which means it can never accept again) ends the
/// loop.
pub async fn receive_loop(
    listener: TcpListener,
    cfg: ReceiveConfig,
    confirm: impl Fn(&ManifestMsg) -> bool + Send + Sync,
    mut on_result: impl FnMut(Result<ReceiveReport>),
) -> Result<()> {
    loop {
        let (control, peer) = listener.accept().await.map_err(Error::Io)?;
        let progress = Progress::new(0, 0);
        let result = receive_control(control, peer, &cfg, progress, &confirm).await;
        on_result(result);
    }
}

/// One transfer, on a control connection that has already been accepted.
pub async fn receive_control(
    mut control: TcpStream,
    peer: SocketAddr,
    cfg: &ReceiveConfig,
    progress: Arc<Progress>,
    confirm: &(impl Fn(&ManifestMsg) -> bool + Send + Sync),
) -> Result<ReceiveReport> {
    tune_tcp(&control);
    info!(%peer, "control connection accepted");

    // Bind the data listener before negotiating. It is only a socket, and
    // keeping it out of the negotiation is what lets QUIC - which has no port
    // of its own - share exactly the same exchange.
    let bind_ip: IpAddr = match control.local_addr() {
        Ok(a) if a.ip().is_unspecified() => peer.ip(),
        Ok(a) => a.ip(),
        Err(_) => peer.ip(),
    };
    let data_listener = TcpListener::bind(SocketAddr::new(bind_ip, 0))
        .await
        .map_err(Error::Io)?;
    let data_port = data_listener.local_addr().map_err(Error::Io)?.port();

    let session = receiver_negotiate(&mut control, cfg, confirm, data_port).await?;
    let ReceiverSession { plan, token } = session;

    // ---- data phase ----
    let state = Arc::new(ReceiverState::new(plan).await?);
    let (write_tx, write_rx) = mpsc::channel::<WriteJob>(1024);
    let writer_state = Arc::clone(&state);
    let writer = tokio::spawn(async move { writer_loop(writer_state, write_rx).await });

    let nstreams = cfg.streams.max(1);
    let mut data_tasks = Vec::new();
    for _ in 0..nstreams {
        let (sock, _peer) = tokio::time::timeout(cfg.deadline, data_listener.accept())
            .await
            .map_err(|_| Error::Timeout(cfg.deadline))?
            .map_err(Error::Io)?;
        tune_tcp(&sock);

        let state = Arc::clone(&state);
        let write_tx = write_tx.clone();
        let deadline = cfg.deadline;
        let progress = Arc::clone(&progress);
        data_tasks.push(tokio::spawn(async move {
            receiver_stream(sock, token, state, write_tx, deadline, progress).await
        }));
    }
    drop(write_tx);

    // Drain every data task and the writer before returning, even on failure.
    //
    // Leaving the writer alive after a failed data task let a *finished*
    // transfer keep mutating the destination: it went on writing chunks and
    // rewriting the sidecar manifest while the next attempt was reading them.
    // That produced a resume state which claimed chunks the file did not have,
    // and the following verification failed with an empty error on the wire.
    let mut first_err: Option<Error> = None;
    for t in data_tasks {
        match t.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(join) => {
                if first_err.is_none() {
                    first_err = Some(Error::Other(format!("data task panicked: {join}")));
                }
            }
        }
    }
    if let Err(join) = writer.await {
        if first_err.is_none() {
            first_err = Some(Error::Other(format!("writer panicked: {join}")));
        }
    }
    if let Some(e) = first_err {
        // The data phase failed after the manifest was acknowledged, so the
        // sender is waiting on the control channel for FILE_DONE or
        // TRANSFER_COMPLETE. Say why instead of hanging up on it.
        send_error_notice(&mut control, &e).await;
        return Err(e);
    }

    // ---- whole-file verification ----
    let received = match receiver_verify(&mut control, &state, cfg).await {
        Ok(r) => r,
        Err(e) => {
            send_error_notice(&mut control, &e).await;
            return Err(e);
        }
    };
    let bytes_received = state.bytes_written.load(Ordering::Relaxed);
    Ok(ReceiveReport {
        files: received,
        bytes_received,
    })
}

fn error_code(e: &Error) -> &'static str {
    match e {
        Error::UnsafePath(_) => "unsafe_path",
        Error::DestinationTooSmall { .. } => "destination_too_small",
        Error::PairingRejected => "pairing_rejected",
        Error::UnsupportedVersion { .. } => "unsupported_version",
        Error::Timeout(_) => "timeout",
        Error::DiskFull { .. } => "disk_full",
        Error::DestinationBusy { .. } => "destination_busy",
        Error::SourceChanged { .. } => "source_changed",
        Error::Cancelled => "cancelled",
        // A filesystem error the receiver could not attribute any more
        // precisely: a read-only directory, a full volume that did not report
        // ENOSPC, a path the OS refuses. It has to be distinguishable from
        // `internal`, which means "a bug", so the sender can tell the user
        // something actionable.
        Error::Io(_) | Error::IoAt { .. } => "io_error",
        _ => "internal",
    }
}

/// One destination file, fully planned before a byte moves.
#[derive(Debug)]
pub struct PlannedFile {
    pub entry: FileEntry,
    pub final_name: String,
    pub final_path: PathBuf,
    pub partial_path: PathBuf,
    pub manifest_path: PathBuf,
    pub renamed_from: Option<String>,
    pub rename_reason: Option<String>,
}

#[derive(Debug)]
pub struct ReceivePlan {
    pub transfer_id: String,
    pub files: Vec<PlannedFile>,
}

/// Validate every path, sanitize every name, seed collisions from disk and
/// from the manifest, and refuse before starting if the destination cannot
/// hold the data.
fn build_plan(manifest: &ManifestMsg, cfg: &ReceiveConfig) -> Result<ReceivePlan> {
    if !cfg.out_dir.exists() {
        std::fs::create_dir_all(&cfg.out_dir).map_err(|e| Error::IoAt {
            path: cfg.out_dir.clone(),
            source: e,
        })?;
    }

    // Everything already present at the top level of the output dir competes
    // for names, so a second transfer never clobbers the first.
    let mut existing: Vec<String> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&cfg.out_dir) {
        for e in rd.flatten() {
            if let Some(n) = e.file_name().to_str() {
                existing.push(n.to_string());
            }
        }
    }

    let mut alloc = NameAllocator::new(cfg.host_os);
    alloc.seed(existing);

    // Windows enforces MAX_PATH unless the machine has opted into long paths.
    // A file written past that limit *exists* but is invisible to normal Win32
    // APIs (Explorer, .NET's File.Exists), which is worse than refusing or
    // shortening. One cap for the whole transfer keeps two files from the same
    // source folder in the same destination folder after shortening.
    let out_dir_len = pathsafe::projected_path_len(&cfg.out_dir);
    let dir_cap = if cfg.host_os == HostOs::Windows {
        let rel_paths: Vec<&str> = manifest.files.iter().map(|f| f.rel_path.as_str()).collect();
        pathsafe::windows_dir_component_cap(&rel_paths, out_dir_len)?
    } else {
        usize::MAX
    };

    let mut files = Vec::with_capacity(manifest.files.len());
    let mut total: u64 = 0;

    for mf in &manifest.files {
        let comps = pathsafe::validate_relative(&mf.rel_path)?;

        // Every component except the last must already be a directory; the
        // last one is the file and goes through sanitizing + allocation.
        let mut dir_path = cfg.out_dir.clone();
        let mut dir_reasons: Vec<pathsafe::RenameReason> = Vec::new();
        let mut dirs_shortened = false;
        let mut path_len = out_dir_len;
        for c in &comps[..comps.len() - 1] {
            let mut s = pathsafe::sanitize_component(c, cfg.host_os);
            if s.result.len() > dir_cap {
                let from = s.result.len();
                s.result = pathsafe::shorten_component(&s.result, dir_cap);
                s.reasons.push(pathsafe::RenameReason::PathTooLong {
                    from,
                    to: s.result.len(),
                });
                dirs_shortened = true;
            }
            path_len += 1 + s.result.len();
            dir_path.push(&s.result);
            dir_reasons.extend(s.reasons);
        }
        let original_name = comps
            .last()
            .expect("validate_relative guarantees one")
            .clone();
        let sanitized = pathsafe::sanitize_component(&original_name, cfg.host_os);
        // What the projection above leaves for this file's name — including the
        // room the partial file and its sidecar need.
        let name_budget = if cfg.host_os == HostOs::Windows {
            let budget = pathsafe::WINDOWS_MAX_FINAL_PATH.saturating_sub(path_len + 1);
            if budget < 12 {
                return Err(Error::Other(format!(
                    "destination path for {} is too deep for Windows: no room is left for a \
                     file name under {} bytes; choose a shorter --out directory",
                    mf.rel_path,
                    pathsafe::WINDOWS_MAX_PATH
                )));
            }
            budget
        } else {
            usize::MAX
        };
        let (final_name, collision_reasons) = alloc.allocate_within(&sanitized.result, name_budget);

        let mut reasons: Vec<String> = sanitized.reasons.iter().map(|r| r.to_string()).collect();
        reasons.extend(collision_reasons.iter().map(|r| r.to_string()));
        reasons.extend(dir_reasons.iter().map(|r| r.to_string()));
        let renamed_from = if final_name != original_name {
            Some(original_name.clone())
        } else if dirs_shortened {
            // The file kept its own name but its directory was shortened; log
            // the path the sender used so the entry means something.
            Some(mf.rel_path.clone())
        } else {
            None
        };

        let final_path = dir_path.join(&final_name);
        let partial = manifest::partial_path(&final_path);
        let man = manifest::manifest_path(&final_path);

        // Resume: trust only chunks already recorded as verified.
        let mut entry = FileEntry {
            rel_path: mf.rel_path.clone(),
            size: mf.size,
            mtime_unix_nanos: mf.mtime_unix_nanos,
            mode: mf.mode,
            chunk_size: mf.chunk_size,
            chunk_count: mf.chunk_count,
            file_digest: mf.digest.clone(),
            verified: Vec::new(),
        };
        if let Some(existing_manifest) = Manifest::load(&man)? {
            if let Some(prev) = existing_manifest.get(&mf.rel_path) {
                if prev.size == mf.size && prev.file_digest == mf.digest {
                    entry.verified = prev.verified.clone();
                    entry.prune();
                }
            }
        }

        // NOTE: planning is deliberately side-effect free. Nothing is created
        // on disk until the receiver has accepted the transfer — a declined
        // transfer must leave the destination untouched.

        total = total.saturating_add(mf.size);
        files.push(PlannedFile {
            entry,
            final_name,
            final_path,
            partial_path: partial,
            manifest_path: man,
            renamed_from,
            rename_reason: if reasons.is_empty() {
                None
            } else {
                Some(reasons.join("; "))
            },
        });
    }

    // Refuse before starting if the filesystem cannot hold the data.
    let fs = fs_caps(&cfg.out_dir);
    pathsafe::check_destination_capacity(
        fs,
        files.iter().map(|f| (f.final_name.clone(), f.entry.size)),
        free_space(&cfg.out_dir),
    )?;

    Ok(ReceivePlan {
        transfer_id: manifest.transfer_id.clone(),
        files,
    })
}

/// Create the directories and pre-allocate the partial files for an accepted
/// transfer.
///
/// Pre-allocation is not merely an optimisation: a zero-chunk file (an empty
/// file) would otherwise never be created, and the end-of-file hash check
/// would fail on a file that does not exist. It also surfaces "destination is
/// full" before the transfer rather than in the middle of it.
fn prepare_destination(plan: &ReceivePlan, out_dir: &Path) -> Result<()> {
    std::fs::create_dir_all(out_dir).map_err(|e| Error::IoAt {
        path: out_dir.to_path_buf(),
        source: e,
    })?;

    for pf in &plan.files {
        if let Some(parent) = pf.final_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::IoAt {
                path: parent.to_path_buf(),
                source: e,
            })?;
        }

        // Never shrink a partial file that a previous attempt filled with
        // verified chunks — that is exactly the data we want to keep.
        let existing_len = std::fs::metadata(&pf.partial_path)
            .map(|m| m.len())
            .unwrap_or(0);

        let f = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false) // never discard verified chunks from a previous attempt
            .write(true)
            .open(&pf.partial_path)
            .map_err(|e| Error::IoAt {
                path: pf.partial_path.clone(),
                source: e,
            })?;
        if existing_len < pf.entry.size {
            f.set_len(pf.entry.size).map_err(|e| Error::IoAt {
                path: pf.partial_path.clone(),
                source: e,
            })?;
        }
    }
    Ok(())
}

fn fs_caps(dir: &Path) -> DestFs {
    // A conservative default: no per-file cap unless we can prove one.
    let _ = dir;
    DestFs {
        max_file_size: u64::MAX,
        is_case_insensitive: HostOs::current().is_case_insensitive(),
        normalizes_unicode: HostOs::current().normalizes_unicode(),
    }
}

fn free_space(dir: &Path) -> Option<u64> {
    let _ = dir;
    // Not portably available without extra crates; the capacity check still
    // enforces per-file limits, and a real disk-full is caught at write time.
    None
}

/// Shared receiver state: where chunks go and what has been written.
pub(crate) struct ReceiverState {
    plan: Mutex<ReceivePlan>,
    files: Mutex<HashMap<u32, Option<tokio::fs::File>>>,
    bytes_written: AtomicU64,
}

impl std::fmt::Debug for ReceiverState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReceiverState(..)")
    }
}

impl ReceiverState {
    /// Total bytes written to disk so far, for the final report.
    pub(crate) fn bytes_received(&self) -> u64 {
        self.bytes_written.load(Ordering::Relaxed)
    }

    pub(crate) async fn new(plan: ReceivePlan) -> Result<Self> {
        Ok(Self {
            plan: Mutex::new(plan),
            files: Mutex::new(HashMap::new()),
            bytes_written: AtomicU64::new(0),
        })
    }

    async fn file_for(&self, fi: u32) -> Result<tokio::fs::File> {
        let mut guard = self.files.lock().await;
        if let Some(maybe) = guard.get_mut(&fi) {
            if let Some(h) = maybe.as_ref() {
                return h.try_clone().await.map_err(Error::Io);
            }
        }
        let plan = self.plan.lock().await;
        let pf = plan
            .files
            .get(fi as usize)
            .ok_or_else(|| Error::Protocol(format!("file index {fi} out of range")))?;
        let path = pf.partial_path.clone();
        let size = pf.entry.size;
        drop(plan);

        let file = tokio::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .read(true)
            .open(&path)
            .await
            .map_err(|e| Error::IoAt {
                path: path.clone(),
                source: e,
            })?;

        // Pre-allocate to the final size where the filesystem supports it.
        if let Ok(md) = file.metadata().await {
            if md.len() < size {
                let _ = file.set_len(size).await;
            }
        }

        let clone = file.try_clone().await.map_err(Error::Io)?;
        guard.insert(fi, Some(file));
        Ok(clone)
    }
}

pub(crate) struct WriteJob {
    file_idx: u32,
    chunk_idx: u32,
    offset: u64,
    data: Vec<u8>,
    resp: oneshot::Sender<Result<()>>,
}

pub(crate) async fn writer_loop(
    state: Arc<ReceiverState>,
    mut rx: mpsc::Receiver<WriteJob>,
) -> Result<()> {
    while let Some(job) = rx.recv().await {
        let res = async {
            let mut f = state.file_for(job.file_idx).await?;
            use tokio::io::{AsyncSeekExt, AsyncWriteExt};
            f.seek(std::io::SeekFrom::Start(job.offset))
                .await
                .map_err(Error::Io)?;
            f.write_all(&job.data).await.map_err(Error::Io)?;
            Ok::<(), Error>(())
        }
        .await;

        match &res {
            Ok(()) => {
                state
                    .bytes_written
                    .fetch_add(job.data.len() as u64, Ordering::Relaxed);
                // Record the chunk as verified only now — after the bytes
                // actually landed — and persist it immediately, so a kill at
                // any point leaves a manifest that matches the partial file.
                let save = {
                    let mut plan = state.plan.lock().await;
                    let tid = plan.transfer_id.clone();
                    if let Some(pf) = plan.files.get_mut(job.file_idx as usize) {
                        pf.entry.mark_verified(job.chunk_idx);
                        Some((
                            Manifest {
                                version: manifest::MANIFEST_VERSION,
                                transfer_id: tid,
                                files: vec![pf.entry.clone()],
                            },
                            pf.manifest_path.clone(),
                        ))
                    } else {
                        None
                    }
                };
                if let Some((m, path)) = save {
                    // Blocking file I/O belongs off the reactor thread.
                    let _ = tokio::task::spawn_blocking(move || m.save_atomic(&path)).await;
                }
            }
            Err(e) => debug!(error = %e, "write failed"),
        }
        let _ = job.resp.send(res);
    }
    Ok(())
}

/// The receiving half of the data-stream protocol, over any bidirectional
/// stream - the same frames arrive whether they came from a TCP socket or a
/// QUIC stream.
pub(crate) async fn receiver_stream<S>(
    mut sock: S,
    expected_token: [u8; 32],
    state: Arc<ReceiverState>,
    write_tx: mpsc::Sender<WriteJob>,
    deadline: Duration,
    progress: Arc<Progress>,
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    // Stream preamble: 32-byte token + 4-byte stream id.
    let mut head = [0u8; 36];
    tokio::time::timeout(deadline, sock.read_exact(&mut head))
        .await
        .map_err(|_| Error::Timeout(deadline))??;

    let mut tok = [0u8; 32];
    tok.copy_from_slice(&head[..32]);
    if tok != expected_token {
        return Err(Error::Handshake("data stream token mismatch".into()));
    }

    loop {
        let f = match frame::read_frame(&mut sock, deadline).await {
            Ok(f) => f,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(e) => return Err(e),
        };

        match f.frame_type {
            FrameType::ChunkData => {
                let (fi, ci, digest, bytes) = parse_chunk_payload(&f.payload)?;

                // Verify before writing. A mismatch asks for exactly this chunk again.
                let computed = Digest::of(bytes);
                let status = if computed != digest {
                    warn!(file = fi, chunk = ci, "chunk digest mismatch");
                    1u8
                } else {
                    let plan = state.plan.lock().await;
                    let pf = plan
                        .files
                        .get(fi as usize)
                        .ok_or_else(|| Error::Protocol(format!("file {fi} out of range")))?;
                    let chunk_plan = pf.entry.plan();
                    let offset = chunk_plan
                        .range(ci as u64)
                        .ok_or_else(|| Error::Protocol(format!("chunk {ci} out of range")))?
                        .start;
                    drop(plan);

                    let (tx, rx) = oneshot::channel();
                    write_tx
                        .send(WriteJob {
                            file_idx: fi,
                            chunk_idx: ci,
                            offset,
                            data: bytes.to_vec(),
                            resp: tx,
                        })
                        .await
                        .map_err(|_| Error::Other("writer task gone".into()))?;
                    match rx.await {
                        Ok(Ok(())) => {
                            progress.add_bytes(bytes.len() as u64);
                            0u8
                        }
                        Ok(Err(e)) => {
                            warn!(file = fi, chunk = ci, error = %e, "write failed");
                            2u8
                        }
                        Err(_) => 2u8,
                    }
                };

                let mut ack = Vec::with_capacity(9);
                ack.extend_from_slice(&fi.to_be_bytes());
                ack.extend_from_slice(&ci.to_be_bytes());
                ack.push(status);
                let frame = Frame::new(FrameType::ChunkAck, ack)?;
                frame::write_frame(&mut sock, &frame, deadline).await?;
            }
            FrameType::Ping => {
                let f = Frame::new(FrameType::Pong, Vec::new())?;
                frame::write_frame(&mut sock, &f, deadline).await?;
            }
            other => {
                return Err(Error::Protocol(format!(
                    "unexpected {} on a data stream",
                    other.name()
                )))
            }
        }
    }
}

/// Verify the whole file, then rename the partial into place atomically.
async fn finalize_file(state: &Arc<ReceiverState>, fi: u32, want: &Digest) -> Result<ReceivedFile> {
    let (partial, final_path, rel_path, renamed_from, rename_reason) = {
        let plan = state.plan.lock().await;
        let pf = &plan.files[fi as usize];
        (
            pf.partial_path.clone(),
            pf.final_path.clone(),
            pf.entry.rel_path.clone(),
            pf.renamed_from.clone(),
            pf.rename_reason.clone(),
        )
    };

    // Flush and close our handle before hashing the file.
    {
        let mut files = state.files.lock().await;
        if let Some(Some(f)) = files.remove(&fi) {
            f.sync_all().await.map_err(|e| Error::IoAt {
                path: partial.clone(),
                source: e,
            })?;
        }
    }

    let got = crate::hash::hash_file(&partial)?;
    if got != *want {
        return Err(Error::FileHashMismatch {
            path: final_path,
            expected: want.to_hex(),
            got: got.to_hex(),
        });
    }

    // Never overwrite: if the final name appeared while we were transferring,
    // pick a fresh one.
    let target = if final_path.exists() {
        let mut alloc = NameAllocator::new(HostOs::current());
        if let Some(name) = final_path.file_name().and_then(|s| s.to_str()) {
            alloc.seed(vec![name.to_string()]);
        }
        let base = final_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("file");
        let (new_name, _) = alloc.allocate(base);
        final_path.with_file_name(new_name)
    } else {
        final_path.clone()
    };

    std::fs::rename(&partial, &target).map_err(|e| Error::IoAt {
        path: target.clone(),
        source: e,
    })?;

    // The sidecar is no longer needed once the file is final.
    let _ = std::fs::remove_file(manifest::manifest_path(&target));

    Ok(ReceivedFile {
        rel_path,
        final_path: target,
        renamed_from,
        rename_reason,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_payload_roundtrip() {
        let bytes = vec![7u8; 1024];
        let d = Digest::of(&bytes);
        let p = chunk_payload(3, 9, &d, &bytes);
        let (fi, ci, got_d, got_bytes) = parse_chunk_payload(&p).unwrap();
        assert_eq!((fi, ci), (3, 9));
        assert_eq!(got_d, d);
        assert_eq!(got_bytes, &bytes[..]);
    }

    #[test]
    fn short_chunk_payload_rejected() {
        assert!(parse_chunk_payload(&[0u8; 10]).is_err());
    }

    #[test]
    fn progress_snapshot() {
        let p = Progress::new(100, 2);
        p.add_bytes(40);
        let s = p.snapshot();
        assert_eq!(s.bytes_done, 40);
        assert!((s.fraction() - 0.4).abs() < 1e-9);
        p.file_finished();
        assert_eq!(p.snapshot().files_done, 1);
    }

    #[test]
    fn empty_transfer_is_complete() {
        let p = Progress::new(0, 0);
        assert_eq!(p.snapshot().fraction(), 1.0);
    }

    #[test]
    fn error_frame_round_trips_to_a_readable_error() {
        let msg = ErrorMsg {
            code: "internal".into(),
            message: "i/o error at /out/a.bin.mwridrop-partial: Access is denied. (os error 5)"
                .into(),
            resumable: true,
        };
        let payload = serde_json::to_vec(&msg).unwrap();

        let e = peer_error(&payload);
        let text = e.to_string();
        // The point of the frame: the sender repeats the receiver's reason
        // instead of inventing one from a dropped connection.
        assert!(text.contains("receiver error (internal)"), "{text}");
        assert!(text.contains("Access is denied"), "{text}");
        assert!(text.contains("mwridrop-partial"), "{text}");
        // The peer's own resumability verdict is carried through.
        assert!(e.is_resumable());

        let not_resumable = serde_json::to_vec(&ErrorMsg {
            code: "unsafe_path".into(),
            message: "unsafe path rejected: ../x".into(),
            resumable: false,
        })
        .unwrap();
        assert!(!peer_error(&not_resumable).is_resumable());
    }

    #[test]
    fn undecodable_error_frame_is_a_protocol_error() {
        // A hostile or truncated ERROR frame must not panic or be mistaken for
        // a usable reason.
        let e = peer_error(b"not json");
        assert!(matches!(e, Error::Protocol(_)), "{e}");
        assert!(!e.is_resumable());
    }

    fn windows_cfg(out: PathBuf) -> ReceiveConfig {
        ReceiveConfig {
            code: PairingCode::parse("123456").unwrap(),
            out_dir: out,
            streams: 1,
            deadline: Duration::from_secs(5),
            auto_accept: true,
            device_name: "plan-test".into(),
            host_os: HostOs::Windows,
        }
    }

    fn manifest_with(rel: &str, size: u64) -> ManifestMsg {
        ManifestMsg {
            transfer_id: "0123456789abcdef".into(),
            files: vec![ManifestFile {
                rel_path: rel.to_string(),
                size,
                mtime_unix_nanos: None,
                mode: None,
                chunk_size: CHUNK_SIZE,
                chunk_count: ChunkPlan::new(size).count(),
                digest: Digest::of(b"data").to_hex(),
            }],
        }
    }

    /// A deep tree must land *inside* MAX_PATH on Windows, with the rename
    /// reported — the sender's path would otherwise be written and then be
    /// unreachable through normal Windows APIs.
    #[test]
    fn windows_deep_tree_is_shortened_below_max_path() {
        let dir = tempfile::tempdir().unwrap();
        let rel = format!(
            "{}/{}/{}/payload.bin",
            "d".repeat(90),
            "e".repeat(90),
            "f".repeat(90)
        );
        let manifest = manifest_with(&rel, 4);

        let plan = build_plan(&manifest, &windows_cfg(dir.path().to_path_buf())).unwrap();
        let f = &plan.files[0];

        let final_len = f.final_path.to_string_lossy().len();
        assert!(
            final_len <= pathsafe::WINDOWS_MAX_FINAL_PATH,
            "final path is {final_len} bytes ({}), over {}",
            f.final_path.display(),
            pathsafe::WINDOWS_MAX_FINAL_PATH
        );
        // The sidecars are written before the rename, so they must fit too.
        assert!(
            f.partial_path.to_string_lossy().len() < pathsafe::WINDOWS_MAX_PATH,
            "partial path over MAX_PATH: {}",
            f.partial_path.display()
        );
        assert!(
            f.manifest_path.to_string_lossy().len() < pathsafe::WINDOWS_MAX_PATH,
            "manifest path over MAX_PATH: {}",
            f.manifest_path.display()
        );

        // Shortening is visible, never silent.
        let reason = f.rename_reason.as_deref().unwrap_or("");
        assert!(
            reason.contains("MAX_PATH"),
            "no reason recorded: {reason:?}"
        );
        assert_eq!(
            f.renamed_from.as_deref(),
            Some(rel.as_str()),
            "the original path must be reported"
        );
        // The readable tail of the name survives, so the file is recognisable.
        assert!(
            f.final_name.ends_with(".bin") || f.final_name.contains('.'),
            "final name {} lost its extension",
            f.final_name
        );
    }

    /// The same deep tree on a non-Windows receiver is left alone: MAX_PATH is
    /// a Windows rule, not a protocol rule.
    #[test]
    fn non_windows_receiver_keeps_deep_paths_verbatim() {
        let dir = tempfile::tempdir().unwrap();
        let rel = format!(
            "{}/{}/{}/payload.bin",
            "d".repeat(90),
            "e".repeat(90),
            "f".repeat(90)
        );
        let manifest = manifest_with(&rel, 4);
        let mut cfg = windows_cfg(dir.path().to_path_buf());
        cfg.host_os = HostOs::Linux;

        let plan = build_plan(&manifest, &cfg).unwrap();
        let f = &plan.files[0];
        assert_eq!(f.final_name, "payload.bin");
        assert!(f.renamed_from.is_none(), "nothing was renamed");
        assert!(
            f.final_path
                .to_string_lossy()
                .ends_with(&rel.replace('/', "\\"))
                || f.final_path.to_string_lossy().ends_with(&rel)
        );
    }

    #[test]
    fn collect_sources_sorts_and_hashes() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("b.txt"), b"bee").unwrap();
        std::fs::write(dir.path().join("a.txt"), b"ay").unwrap();
        let mut warns = Vec::new();
        let files =
            collect_sources(&[dir.path().to_path_buf()], false, &mut |w| warns.push(w)).unwrap();
        let names: Vec<_> = files.iter().map(|f| f.rel_path.clone()).collect();
        assert_eq!(names.len(), 2);
        assert!(names[0] < names[1], "sources must be sorted");
        assert_eq!(files[0].digest, Digest::of(b"ay"));
        assert!(warns.is_empty());
    }
}
