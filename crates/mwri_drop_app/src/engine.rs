//! Everything that is not drawing: settings on disk, and the transfers
//! themselves.
//!
//! The UI polls [`Engine::snapshot`] on a timer and never blocks. All the work
//! happens on background threads that own their own Tokio runtimes, which is
//! not a stylistic choice: the core asks a human to confirm a transfer through
//! a *blocking* callback, and running that on a shared runtime froze the entire
//! window in the browser version of this interface. A dedicated thread per role
//! makes that impossible.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;

use mwri_drop_core::discovery;
use mwri_drop_core::error::Error;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{
    self, Progress, ProgressSnapshot, ReceiveConfig, SendConfig, Transport,
};

const CONFIRM_TIMEOUT_SECS: u64 = 300;

// ------------------------------------------------------------------ settings

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub out_dir: String,
    pub port: u16,
    pub streams: usize,
    pub transport: String,
    pub auto_accept: bool,
    pub follow_symlinks: bool,
    pub lang: String,
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            out_dir: default_downloads_dir(),
            port: mwri_drop_core::DEFAULT_PORT,
            streams: 4,
            transport: "tcp".into(),
            auto_accept: false,
            follow_symlinks: false,
            lang: "fa".into(),
            theme: "dark".into(),
        }
    }
}

impl Settings {
    /// Keep the values the engine can actually honour inside sane bounds, so a
    /// hand-edited settings file cannot make the app refuse to start.
    pub fn sanitised(mut self) -> Self {
        self.port = if self.port < 1024 {
            mwri_drop_core::DEFAULT_PORT
        } else {
            self.port
        };
        self.streams = self.streams.clamp(1, 16);
        if self.transport != "quic" {
            self.transport = "tcp".into();
        }
        if self.lang != "en" {
            self.lang = "fa".into();
        }
        if self.theme != "light" {
            self.theme = "dark".into();
        }
        if self.out_dir.trim().is_empty() {
            self.out_dir = default_downloads_dir();
        }
        self
    }
}

fn default_downloads_dir() -> String {
    let base = if cfg!(windows) {
        std::env::var("USERPROFILE").map(PathBuf::from)
    } else {
        std::env::var("HOME").map(PathBuf::from)
    };
    base.map(|p| p.join("Downloads").to_string_lossy().to_string())
        .unwrap_or_else(|_| ".".into())
}

pub fn settings_path() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var("LOCALAPPDATA").map(PathBuf::from).ok()
    } else if cfg!(target_os = "macos") {
        std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support"))
            .ok()
    } else {
        std::env::var("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .ok()
            .or_else(|| {
                std::env::var("HOME")
                    .map(|h| PathBuf::from(h).join(".config"))
                    .ok()
            })
    };
    base.unwrap_or_else(|| PathBuf::from("."))
        .join("mwri-drop")
        .join("app-settings.json")
}

pub fn load_settings() -> Settings {
    match std::fs::read_to_string(settings_path()) {
        Ok(s) => serde_json::from_str::<Settings>(&s)
            .unwrap_or_default()
            .sanitised(),
        Err(_) => Settings::default(),
    }
}

pub fn save_settings(s: &Settings) {
    let p = settings_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        // Write-then-rename so a crash cannot leave a half-written file that
        // makes the next launch lose every setting.
        let tmp = p.with_extension("json.tmp");
        if std::fs::write(&tmp, json.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &p);
        }
    }
}

// --------------------------------------------------------------------- state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Idle,
    Receiving,
    Sending,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRow {
    pub rel_path: String,
    pub size: u64,
    pub state: RowState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // `Failed` is set by the retry work in progress
pub enum RowState {
    Pending,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Ok,
    Warn,
    Error,
}

#[derive(Debug, Clone)]
pub struct LogLine {
    pub at: std::time::SystemTime,
    pub level: Level,
    pub text: String,
}

/// A QR code ready to be turned into an image handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Qr {
    pub width: u32,
    pub height: u32,
    /// RGBA, row-major, `width * height * 4` bytes.
    pub pixels: Vec<u8>,
}

/// An immutable copy of everything the UI needs to draw one frame.
#[derive(Debug, Clone)]
pub struct Snapshot {
    pub mode: Mode,
    pub code: Option<String>,
    pub address: Option<String>,
    pub qr: Option<Qr>,
    pub awaiting_confirm: bool,
    pub confirm_files: Vec<FileRow>,
    pub confirm_total: u64,
    pub progress: Option<ProgressSnapshot>,
    pub rows: Vec<FileRow>,
    pub log: Vec<LogLine>,
    pub devices: Vec<String>,
    pub error: Option<String>,
    pub busy_discovering: bool,
    /// When the current run began, for an elapsed-time readout.
    #[allow(dead_code)]
    pub started: Option<std::time::Instant>,
}

struct Pending {
    files: Vec<FileRow>,
    total: u64,
    reply: std::sync::mpsc::Sender<bool>,
}

struct Inner {
    mode: Mode,
    code: Option<String>,
    address: Option<String>,
    qr: Option<Qr>,
    pending: Option<Pending>,
    progress: Option<ProgressSnapshot>,
    rows: Vec<FileRow>,
    log: VecDeque<LogLine>,
    devices: Vec<String>,
    error: Option<String>,
    busy_discovering: bool,
    started: Option<std::time::Instant>,
}

impl Inner {
    fn new() -> Self {
        Self {
            mode: Mode::Idle,
            code: None,
            address: None,
            qr: None,
            pending: None,
            progress: None,
            rows: Vec::new(),
            log: VecDeque::new(),
            devices: Vec::new(),
            error: None,
            busy_discovering: false,
            started: None,
        }
    }

    fn log(&mut self, level: Level, text: impl Into<String>) {
        self.log.push_back(LogLine {
            at: std::time::SystemTime::now(),
            level,
            text: text.into(),
        });
        while self.log.len() > 500 {
            self.log.pop_front();
        }
    }
}

// -------------------------------------------------------------------- engine

pub struct Engine {
    inner: Arc<Mutex<Inner>>,
    receiving: Arc<AtomicBool>,
    /// Fires when the user presses Stop. The receiver races it against the
    /// transfer, so stopping mid-flight actually stops instead of quietly
    /// finishing into an "idle" window.
    ///
    /// One `Notify` per receiving session, replaced on every start. A `Notify`
    /// keeps a permit when it is notified with nobody waiting, so a single
    /// long-lived one let a Stop pressed between transfers cancel the *next*
    /// session's first transfer: the receiver was in `accept`, not in a
    /// transfer, so nothing consumed the permit until a transfer began.
    stop_signal: Arc<Mutex<Option<Arc<tokio::sync::Notify>>>>,
    /// Fires when the receiver thread has returned and dropped its listener.
    /// `stop_receive` waits on it, because a listener that is still held for a
    /// moment after "stop" makes the next "start" fail on the same port.
    receiver_stopped: Arc<Mutex<Option<std::sync::mpsc::Receiver<()>>>>,
    send_job: Arc<Mutex<Option<SendJob>>>,
    send_seq: Arc<AtomicU64>,
}

/// A running send: the cancel channel, plus the id that decides which job is
/// allowed to write the final state (a new send must not be overwritten by the
/// one it replaced).
struct SendJob {
    id: u64,
    cancel: tokio::sync::watch::Sender<bool>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Engine")
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self::new()
    }
}

impl Engine {
    pub fn new() -> Self {
        let inner = Arc::new(Mutex::new(Inner::new()));
        {
            let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
            g.log(
                Level::Info,
                format!("mwri-drop {} ready", mwri_drop_core::VERSION),
            );
        }
        Self {
            inner,
            receiving: Arc::new(AtomicBool::new(false)),
            stop_signal: Arc::new(Mutex::new(None)),
            receiver_stopped: Arc::new(Mutex::new(None)),
            send_job: Arc::new(Mutex::new(None)),
            send_seq: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn snapshot(&self) -> Snapshot {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let (confirm_files, confirm_total) = match &g.pending {
            Some(p) => (p.files.clone(), p.total),
            None => (Vec::new(), 0),
        };
        Snapshot {
            mode: g.mode,
            code: g.code.clone(),
            address: g.address.clone(),
            qr: g.qr.clone(),
            awaiting_confirm: g.pending.is_some(),
            confirm_files,
            confirm_total,
            progress: g.progress,
            rows: g.rows.clone(),
            log: g.log.iter().cloned().collect(),
            devices: g.devices.clone(),
            error: g.error.clone(),
            busy_discovering: g.busy_discovering,
            started: g.started,
        }
    }

    pub fn clear_log(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.log.clear();
    }

    pub fn clear_error(&self) {
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.error = None;
    }

    // --------------------------------------------------------------- receive

    /// Start listening. Returns immediately; the result shows up in snapshots.
    pub fn start_receive(&self, settings: &Settings) {
        if self.receiving.load(Ordering::SeqCst) {
            return;
        }
        // The mirror of the check in `send`: a receiver started during a send
        // would overwrite the mode and, when the send finished, go idle with a
        // live listener behind it.
        if self.inner.lock().unwrap_or_else(|e| e.into_inner()).mode == Mode::Sending {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.error = Some("a send is in progress; wait or cancel it first".into());
            g.log(Level::Error, "cannot receive while sending");
            return;
        }

        let out_path = PathBuf::from(&settings.out_dir);
        if let Err(e) = std::fs::create_dir_all(&out_path) {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.error = Some(format!("{}: {e}", out_path.display()));
            g.log(
                Level::Error,
                format!("cannot create {}: {e}", out_path.display()),
            );
            return;
        }

        let code = PairingCode::generate();
        let code_str = code.as_str().to_string();

        // Bind on a temporary runtime so a port clash is reported before the
        // UI says "listening" and the user reads out a code nobody can reach.
        let bind = std::net::TcpListener::bind(SocketAddr::new(
            IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            settings.port,
        ));
        let std_listener = match bind {
            Ok(l) => l,
            Err(e) => {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.error = Some(format!("port {}: {e}", settings.port));
                g.log(
                    Level::Error,
                    format!("cannot listen on {}: {e}", settings.port),
                );
                return;
            }
        };
        let _ = std_listener.set_nonblocking(true);
        let bound = std_listener
            .local_addr()
            .map(|a| a.port())
            .unwrap_or(settings.port);

        let ip = local_ip().unwrap_or(IpAddr::from([127, 0, 0, 1]));
        let addr = SocketAddr::new(ip, bound);
        let qr = qr_pixels(&discovery::qr_payload(addr, code.as_str()), 4);

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.mode = Mode::Receiving;
            g.code = Some(code_str.clone());
            g.address = Some(addr.to_string());
            g.qr = qr;
            g.error = None;
            g.progress = None;
            g.rows.clear();
            g.pending = None;
            g.started = Some(std::time::Instant::now());
            g.log(Level::Info, format!("listening on {addr}"));
        }

        let cfg = ReceiveConfig {
            code,
            out_dir: out_path,
            streams: settings.streams,
            deadline: std::time::Duration::from_secs(120),
            auto_accept: settings.auto_accept,
            device_name: device_name(),
            host_os: mwri_drop_core::pathsafe::HostOs::current(),
        };

        self.receiving.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.receiving);
        // A fresh notifier for this session: no permit from an earlier Stop can
        // leak in. See the field comment.
        let stop_signal = Arc::new(tokio::sync::Notify::new());
        *self.stop_signal.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Arc::clone(&stop_signal));
        let inner = Arc::clone(&self.inner);
        let progress = Progress::new(0, 0);

        let (stopped_tx, stopped_rx) = std::sync::mpsc::channel::<()>();
        *self
            .receiver_stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(stopped_rx);

        let spawned = std::thread::Builder::new()
            .name("mwri-drop-receiver".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.error = Some(e.to_string());
                        g.log(Level::Error, format!("receiver runtime: {e}"));
                        running.store(false, Ordering::SeqCst);
                        let _ = stopped_tx.send(());
                        return;
                    }
                };

                let inner_in = Arc::clone(&inner);
                let running_in = Arc::clone(&running);
                rt.block_on(async move {
                    let listener = match TcpListener::from_std(std_listener) {
                        Ok(l) => l,
                        Err(e) => {
                            let mut g = inner_in.lock().unwrap_or_else(|e| e.into_inner());
                            g.error = Some(e.to_string());
                            g.log(Level::Error, format!("listener: {e}"));
                            return;
                        }
                    };

                    // Held for the lifetime of the receiver, so the service is
                    // discoverable for exactly as long as it can be reached.
                    let _advertiser = discovery::advertise(bound, &device_name()).ok();

                    // Progress is polled rather than pushed: the core reports
                    // through an atomic counter, and a 300 ms sample is smooth
                    // enough to read while costing nothing.
                    let pump = {
                        let inner_in = Arc::clone(&inner_in);
                        let progress = Arc::clone(&progress);
                        tokio::spawn(async move {
                            loop {
                                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                                let snap = progress.snapshot();
                                let mut g = inner_in.lock().unwrap_or_else(|e| e.into_inner());
                                if g.progress.map(|p| p.bytes_done) != Some(snap.bytes_done) {
                                    g.progress = Some(snap);
                                }
                            }
                        })
                    };

                    loop {
                        if !running_in.load(Ordering::SeqCst) {
                            break;
                        }
                        // A short window is what makes Stop work: a bare
                        // accept() would hold the port until the process ends.
                        let accepted = tokio::time::timeout(
                            std::time::Duration::from_millis(400),
                            listener.accept(),
                        )
                        .await;
                        let (control, peer) = match accepted {
                            Ok(Ok(v)) => v,
                            _ => continue,
                        };

                        let confirm = {
                            let inner_c = Arc::clone(&inner_in);
                            move |manifest: &transfer::ManifestMsg| -> bool {
                                let files: Vec<FileRow> = manifest
                                    .files
                                    .iter()
                                    .map(|f| FileRow {
                                        rel_path: f.rel_path.clone(),
                                        size: f.size,
                                        state: RowState::Pending,
                                    })
                                    .collect();
                                let total: u64 = manifest.files.iter().map(|f| f.size).sum();
                                let (tx, rx) = std::sync::mpsc::channel::<bool>();
                                {
                                    let mut g = inner_c.lock().unwrap_or_else(|e| e.into_inner());
                                    g.pending = Some(Pending {
                                        files: files.clone(),
                                        total,
                                        reply: tx,
                                    });
                                    g.rows = files;
                                    g.progress = None;
                                    g.log(
                                        Level::Info,
                                        format!(
                                            "incoming: {} file(s), {}",
                                            manifest.files.len(),
                                            human(total)
                                        ),
                                    );
                                }
                                let decision = rx
                                    .recv_timeout(std::time::Duration::from_secs(
                                        CONFIRM_TIMEOUT_SECS,
                                    ))
                                    .unwrap_or(false);
                                let mut g = inner_c.lock().unwrap_or_else(|e| e.into_inner());
                                g.pending = None;
                                if decision {
                                    g.started = Some(std::time::Instant::now());
                                } else {
                                    g.log(Level::Warn, "declined by the user");
                                }
                                decision
                            }
                        };

                        // Dropping the future is the only cancellation the core
                        // offers, and it closes the control connection, which is
                        // what makes the sender report a failure instead of the
                        // disk filling up behind an "idle" window.
                        let outcome = tokio::select! {
                            biased;
                            _ = stop_signal.notified() => {
                                Err(mwri_drop_core::error::Error::Cancelled)
                            }
                            res = transfer::receive_control(
                                control,
                                peer,
                                &cfg,
                                Arc::clone(&progress),
                                &confirm,
                            ) => res,
                        };

                        match outcome {
                            Ok(report) => {
                                let bytes = report.bytes_received;
                                let count = report.files.len();
                                let mut g = inner_in.lock().unwrap_or_else(|e| e.into_inner());
                                g.error = None;
                                // The report names the files it stored but does
                                // not repeat their sizes; the manifest rows
                                // still hold them. Done rows claiming "0 B"
                                // told the user every file was empty.
                                let sizes: std::collections::HashMap<String, u64> = g
                                    .rows
                                    .iter()
                                    .map(|r| (r.rel_path.clone(), r.size))
                                    .collect();
                                g.rows = report
                                    .files
                                    .iter()
                                    .map(|f| FileRow {
                                        rel_path: f.rel_path.clone(),
                                        size: sizes.get(&f.rel_path).copied().unwrap_or(0),
                                        state: RowState::Done,
                                    })
                                    .collect();
                                g.progress = Some(ProgressSnapshot {
                                    bytes_done: bytes,
                                    bytes_total: bytes,
                                    files_done: count as u64,
                                    files_total: count as u64,
                                });
                                g.log(
                                    Level::Ok,
                                    format!("received {count} file(s), {}", human(bytes)),
                                );
                            }
                            // Cancelled means the user pressed Stop, or the
                            // user declined the prompt; the core uses the same
                            // variant for both. Neither is a failure, so the
                            // window must not put a red error banner up for an
                            // action the user chose on purpose.
                            Err(Error::Cancelled) => {
                                let mut g = inner_in.lock().unwrap_or_else(|e| e.into_inner());
                                g.log(Level::Info, "transfer cancelled");
                            }
                            Err(e) => {
                                let mut g = inner_in.lock().unwrap_or_else(|e| e.into_inner());
                                g.error = Some(e.to_string());
                                g.log(Level::Error, format!("transfer failed: {e}"));
                            }
                        }
                    }

                    pump.abort();
                });

                running.store(false, Ordering::SeqCst);
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.mode == Mode::Receiving {
                    g.mode = Mode::Idle;
                    g.code = None;
                    g.address = None;
                    g.qr = None;
                    g.progress = None;
                    g.pending = None;
                }
                drop(g);
                // The listener is gone now; the port is free again.
                let _ = stopped_tx.send(());
            });

        if let Err(e) = spawned {
            self.receiving.store(false, Ordering::SeqCst);
            let _ = self
                .receiver_stopped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.mode = Mode::Idle;
            g.code = None;
            g.address = None;
            g.qr = None;
            g.error = Some(format!("could not start the receiver thread: {e}"));
            g.log(Level::Error, format!("receiver thread: {e}"));
        }
    }

    pub fn stop_receive(&self) {
        self.receiving.store(false, Ordering::SeqCst);
        // Interrupt a transfer that is already running; without this the bytes
        // keep landing while the window says it is idle. Take the session's
        // notifier so a second Stop has nothing to signal.
        let signal = self
            .stop_signal
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(signal) = signal {
            signal.notify_one();
        }
        // Release anyone blocked on the confirmation prompt first: it holds the
        // receiver thread, and the thread holds the listening socket.
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.pending.is_some() {
                g.pending = None;
            }
        }
        // Wait (briefly) for the receiver to drop its listener. Without this,
        // Start right after Stop reported "port already in use" against the
        // app's own socket: the accept loop only notices the stop within one of
        // its 400 ms windows.
        let stopped = self
            .receiver_stopped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        if let Some(stopped) = stopped {
            let _ = stopped.recv_timeout(std::time::Duration::from_secs(1));
        }
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.mode = Mode::Idle;
        g.code = None;
        g.address = None;
        g.qr = None;
        g.progress = None;
        g.log(Level::Warn, "receiver stopped");
    }

    pub fn confirm(&self, accept: bool) {
        let tx = {
            let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.pending.as_ref().map(|p| p.reply.clone())
        };
        if let Some(tx) = tx {
            let _ = tx.send(accept);
        }
    }

    // ------------------------------------------------------------------ send

    /// Begin sending. `paths` are absolute.
    ///
    /// Returns immediately. Resolving the receiver (up to four seconds of mDNS
    /// discovery, or a DNS lookup) and collecting the source tree (a large
    /// directory takes seconds) both run on the sender thread. They used to run
    /// on the caller's thread, which froze the whole window for the duration:
    /// the "leave the address blank to find automatically" path was a
    /// guaranteed four-second hang on every send.
    pub fn send(&self, paths: Vec<String>, to: Option<String>, code: String, settings: &Settings) {
        let code = match PairingCode::parse(&code) {
            Ok(c) => c,
            Err(e) => {
                let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                g.error = Some(e.to_string());
                g.log(Level::Error, e.to_string());
                return;
            }
        };

        if paths.is_empty() {
            return;
        }

        // One mode at a time. The window has a single mode, so starting a send
        // while a receiver is live used to overwrite "Receiving" with
        // "Sending": the receive screen then showed its idle card and hid the
        // code and Stop button from a receiver that was still listening — and
        // when the send finished the mode went idle while the receiver stayed
        // bound until the process ended.
        if self.receiving.load(Ordering::SeqCst) {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.error = Some("the receiver is running; stop it before sending".into());
            g.log(Level::Error, "cannot send while receiving");
            return;
        }

        let transport = if settings.transport == "quic" {
            Transport::Quic
        } else {
            Transport::Tcp
        };
        let streams = settings.streams;
        let follow = settings.follow_symlinks;

        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.mode = Mode::Sending;
            g.error = None;
            g.rows.clear();
            g.progress = None;
            g.started = None;
            g.log(Level::Info, "preparing the transfer");
        }

        let id = self.send_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let (cancel, cancel_rx) = tokio::sync::watch::channel(false);
        let job = Arc::clone(&self.send_job);
        {
            let mut slot = job.lock().unwrap_or_else(|e| e.into_inner());
            *slot = Some(SendJob { id, cancel });
        }

        let inner = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("mwri-drop-sender".into())
            .spawn(move || {
                // Preparation is the part that can take seconds. It runs here,
                // never on the thread that draws the window.
                let prepared: std::result::Result<
                    (SocketAddr, Vec<transfer::SourceFile>, Vec<String>),
                    String,
                > = (|| {
                    let addr = match to.as_deref() {
                        Some(s) if !s.trim().is_empty() => {
                            parse_addr(s).map_err(|e| e.to_string())?
                        }
                        _ => {
                            let found = discovery::discover(std::time::Duration::from_secs(4))
                                .unwrap_or_default();
                            match found.first() {
                                Some(p) => p.addr,
                                None => return Err("no receiver found; enter an address".into()),
                            }
                        }
                    };
                    let roots: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
                    let mut warns = Vec::new();
                    let files = transfer::collect_sources(&roots, follow, &mut |w| warns.push(w))
                        .map_err(|e| e.to_string())?;
                    if files.is_empty() {
                        return Err("nothing to send in the chosen paths".into());
                    }
                    Ok((addr, files, warns))
                })();

                // The newest send owns the visible state. If the user cancelled
                // while this job was still preparing, `cancel_send` has taken
                // the slot and already said its piece. Check, do not take: the
                // slot holds the cancel channel that cancels a running transfer.
                let owned = |job: &Arc<Mutex<Option<SendJob>>>| -> bool {
                    job.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_ref()
                        .map(|j| j.id)
                        == Some(id)
                };
                if !owned(&job) {
                    return;
                }

                let (addr, files, warns) = match prepared {
                    Ok(v) => v,
                    Err(msg) => {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.mode = Mode::Idle;
                        g.progress = None;
                        g.error = Some(msg.clone());
                        g.log(Level::Error, msg);
                        return;
                    }
                };

                let total: u64 = files.iter().map(|f| f.size).sum();
                let count = files.len();
                let done_rows: Vec<FileRow> = files
                    .iter()
                    .map(|f| FileRow {
                        rel_path: f.rel_path.clone(),
                        size: f.size,
                        state: RowState::Pending,
                    })
                    .collect();
                {
                    let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                    g.rows = done_rows.clone();
                    g.progress = Some(ProgressSnapshot {
                        bytes_done: 0,
                        bytes_total: total,
                        files_done: 0,
                        files_total: count as u64,
                    });
                    g.started = Some(std::time::Instant::now());
                    for w in &warns {
                        g.log(Level::Warn, w.clone());
                    }
                    g.log(
                        Level::Info,
                        format!("sending {count} file(s), {} to {addr}", human(total)),
                    );
                }

                // A dedicated thread with its own runtime, exactly like the
                // receiver. The obvious `tokio::spawn` here panicked with
                // "there is no reactor running" the moment the engine was driven
                // from anywhere that is not already inside a Tokio runtime —
                // which is every test, and any other front end sharing this
                // engine.
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                        g.mode = Mode::Idle;
                        g.error = Some(e.to_string());
                        g.log(Level::Error, format!("sender runtime: {e}"));
                        return;
                    }
                };

                let cfg = SendConfig {
                    code,
                    streams,
                    deadline: std::time::Duration::from_secs(60),
                    device_name: device_name(),
                    interrupt_after_bytes: None,
                    corrupt_chunk_once: None,
                };
                let progress = Progress::new(total, count as u64);
                let result = rt.block_on(run_send(
                    addr,
                    files,
                    cfg,
                    transport,
                    Arc::clone(&progress),
                    cancel_rx,
                    Arc::clone(&inner),
                ));

                // Only the newest job owns the visible state: a cancel (or a
                // second Send) has already taken the slot and said its piece.
                let ours = {
                    let mut slot = job.lock().unwrap_or_else(|e| e.into_inner());
                    if slot.as_ref().map(|j| j.id) == Some(id) {
                        *slot = None;
                        true
                    } else {
                        false
                    }
                };
                if !ours {
                    return;
                }

                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                match result {
                    Ok(report) => {
                        let bytes = report.bytes_sent;
                        let n = report.files.len();
                        g.mode = Mode::Idle;
                        g.error = None;
                        g.rows = done_rows
                            .iter()
                            .map(|r| FileRow {
                                rel_path: r.rel_path.clone(),
                                size: r.size,
                                state: RowState::Done,
                            })
                            .collect();
                        g.progress = Some(ProgressSnapshot {
                            bytes_done: bytes,
                            bytes_total: bytes,
                            files_done: n as u64,
                            files_total: n as u64,
                        });
                        g.log(Level::Ok, format!("sent {n} file(s), {}", human(bytes)));
                    }
                    Err(Error::Cancelled) => {
                        // cancel_send already logged it and went idle.
                        g.mode = Mode::Idle;
                    }
                    Err(e) => {
                        g.mode = Mode::Idle;
                        g.error = Some(e.to_string());
                        g.log(Level::Error, format!("send failed: {e}"));
                    }
                }
            });

        if let Err(e) = spawned {
            let _ = self
                .send_job
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.mode = Mode::Idle;
            g.error = Some(format!("could not start the sender thread: {e}"));
            g.log(Level::Error, format!("sender thread: {e}"));
        }
    }

    pub fn cancel_send(&self) {
        let job = self
            .send_job
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take();
        let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let was_sending = g.mode == Mode::Sending;
        if let Some(job) = job {
            // Wakes the sender thread's select; a closed channel means the
            // transfer already finished, which needs no cancelling.
            let _ = job.cancel.send(true);
        }
        g.mode = Mode::Idle;
        g.error = None;
        if was_sending {
            g.log(Level::Warn, "send cancelled");
        }
    }

    // ------------------------------------------------------------- discovery

    /// Discovery blocks for a few seconds, so it runs on its own thread and the
    /// UI shows a spinner meanwhile.
    pub fn discover(&self) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if g.busy_discovering {
                return;
            }
            g.busy_discovering = true;
            g.log(Level::Info, "searching for receivers");
        }
        let inner = Arc::clone(&self.inner);
        let spawned = std::thread::Builder::new()
            .name("mwri-drop-discovery".into())
            .spawn(move || {
                let peers =
                    discovery::discover(std::time::Duration::from_secs(4)).unwrap_or_default();
                let list: Vec<String> = peers
                    .iter()
                    .map(|p| format!("{}|{}|{}", p.addr, p.name, p.platform))
                    .collect();
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                g.busy_discovering = false;
                if list.is_empty() {
                    g.log(Level::Warn, "no receiver found on this network");
                } else {
                    g.log(Level::Info, format!("found {} receiver(s)", list.len()));
                }
                g.devices = list;
            });
        if let Err(e) = spawned {
            // Without this the "Find receivers" button stays disabled with
            // "Searching..." forever: the flag was set before the spawn and
            // nothing else would ever clear it.
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            g.busy_discovering = false;
            g.log(Level::Error, format!("could not start discovery: {e}"));
        }
    }
}

// -------------------------------------------------------------------- helpers

/// Drive one send, publishing progress while it runs, and stop early when
/// `cancel` is signalled (or its sender half goes away, which means a newer
/// send replaced this one).
///
/// The progress pump lives in the same future rather than in its own task: an
/// aborted `tokio::spawn` leaves its children running forever, and a stray pump
/// would keep overwriting the progress readout of whatever the user does next.
async fn run_send(
    addr: SocketAddr,
    files: Vec<transfer::SourceFile>,
    cfg: SendConfig,
    transport: Transport,
    progress: Arc<Progress>,
    mut cancel: tokio::sync::watch::Receiver<bool>,
    inner: Arc<Mutex<Inner>>,
) -> std::result::Result<transfer::SendReport, Error> {
    let progress_in = Arc::clone(&progress);
    let send_fut = async move {
        if transport == Transport::Quic {
            mwri_drop_core::quic::send_to(addr, files, cfg, progress_in).await
        } else {
            transfer::send_to(addr, files, cfg, progress_in).await
        }
    };
    tokio::pin!(send_fut);

    // 300 ms is smooth enough to read and cheap enough to run next to four
    // data streams.
    let mut ticker = tokio::time::interval(std::time::Duration::from_millis(300));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    ticker.tick().await; // the first tick is immediate; the zeros are already shown

    loop {
        tokio::select! {
            result = &mut send_fut => return result,
            _ = ticker.tick() => {
                let snap = progress.snapshot();
                let mut g = inner.lock().unwrap_or_else(|e| e.into_inner());
                if g.mode == Mode::Sending {
                    g.progress = Some(snap);
                }
            }
            _ = cancel.changed() => return Err(Error::Cancelled),
        }
    }
}

pub fn parse_addr(s: &str) -> Result<SocketAddr, Error> {
    let s = s.trim();
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(a);
    }
    if !s.contains(':') {
        return Err(Error::Other(format!(
            "{s:?} has no port; write it as host:port, for example 192.168.1.42:47820"
        )));
    }
    use std::net::ToSocketAddrs;
    let mut it = s
        .to_socket_addrs()
        .map_err(|e| Error::Other(format!("cannot resolve the host in {s:?}: {e}")))?;
    it.next()
        .ok_or_else(|| Error::Other(format!("{s:?} resolved to no address")))
}

/// Render a QR code to RGBA at `scale` pixels per module, with a quiet zone.
///
/// Returned as pixels rather than a PNG so the UI can hand them straight to the
/// renderer without an image codec in the dependency tree.
pub fn qr_pixels(payload: &str, scale: u32) -> Option<Qr> {
    let code = qrcode::QrCode::new(payload.as_bytes()).ok()?;
    let modules = code.to_colors();
    let w = code.width() as u32;
    let border = 4u32;
    let side = (w + border * 2) * scale;
    let mut pixels = vec![0u8; (side * side * 4) as usize];

    for y in 0..side {
        for x in 0..side {
            let mx = (x / scale).wrapping_sub(border);
            let my = (y / scale).wrapping_sub(border);
            let dark = mx < w && my < w && modules[(my * w + mx) as usize] == qrcode::Color::Dark;
            let v: u8 = if dark { 11 } else { 255 };
            let i = ((y * side + x) * 4) as usize;
            pixels[i] = v;
            pixels[i + 1] = v;
            pixels[i + 2] = if dark { 32 } else { 255 };
            pixels[i + 3] = 255;
        }
    }
    Some(Qr {
        width: side,
        height: side,
        pixels,
    })
}

pub fn human(n: u64) -> String {
    const U: [&str; 6] = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", U[i])
    }
}

fn local_ip() -> Option<IpAddr> {
    local_ip_address::local_ip().ok()
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "mwri-drop".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_has_the_right_size_and_quiet_zone() {
        let qr = qr_pixels("mwridrop://192.168.1.5:47820?code=123456", 4).expect("qr");
        assert_eq!(qr.width, qr.height);
        assert_eq!(qr.pixels.len(), (qr.width * qr.height * 4) as usize);
        // The top-left corner is inside the quiet zone, so it must be light.
        assert_eq!(qr.pixels[0], 255, "quiet zone is not light");
        // And there must be dark pixels somewhere, or nothing was drawn.
        assert!(qr.pixels.chunks(4).any(|p| p[0] == 11));
    }

    #[test]
    fn address_without_a_port_says_so() {
        let e = parse_addr("192.168.1.5").unwrap_err().to_string();
        assert!(e.contains("port"), "{e}");
    }

    #[test]
    fn address_parses_when_complete() {
        let a = parse_addr("127.0.0.1:47820").unwrap();
        assert_eq!(a.port(), 47820);
    }

    #[test]
    fn human_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(512), "512 B");
        assert_eq!(human(1024), "1.0 KiB");
        assert_eq!(human(5 * 1024 * 1024), "5.0 MiB");
    }

    #[test]
    fn settings_are_clamped_into_range() {
        let s = Settings {
            port: 80,
            streams: 999,
            transport: "sctp".into(),
            lang: "klingon".into(),
            theme: "neon".into(),
            ..Settings::default()
        }
        .sanitised();
        assert_eq!(s.port, mwri_drop_core::DEFAULT_PORT);
        assert_eq!(s.streams, 16);
        assert_eq!(s.transport, "tcp");
        assert_eq!(s.lang, "fa");
        assert_eq!(s.theme, "dark");
    }

    #[test]
    fn engine_starts_idle() {
        let e = Engine::new();
        let s = e.snapshot();
        assert_eq!(s.mode, Mode::Idle);
        assert!(s.code.is_none());
        assert!(!s.log.is_empty(), "engine should log that it is ready");
    }
}
