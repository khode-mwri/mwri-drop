//! Local GUI for mwri-drop.
//!
//! The interface is a single self-contained HTML page served by this process on
//! `127.0.0.1` and opened in the default browser. That choice is deliberate:
//! the project builds with the GNU toolchain on Windows and has no MSVC
//! linker, so a native toolkit (Tauri) cannot be produced here; and a web UI
//! gives full control over typography, layout and motion at no cost to the
//! three-desktop-platform promise, because every one of them already has a
//! browser.
//!
//! Nothing leaves the machine: the listener binds loopback only, there is no
//! external asset, no analytics, no CDN. The page is compiled into the binary
//! with `include_str!`.
//!
//! Protocol-wise the GUI is a thin driver over `mwri_drop_core`: the same
//! `send_to`, `receive_loop` and `collect_sources` the CLI uses. It cannot
//! diverge from the CLI's wire behaviour because it is the same code.

use std::collections::VecDeque;
use std::net::{IpAddr, SocketAddr, TcpListener as StdTcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;

use mwri_drop_core::discovery;
use mwri_drop_core::error::Error;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{
    self, Progress, ProgressSnapshot, ReceiveConfig, SendConfig, Transport,
};

const INDEX_HTML: &str = include_str!("gui/index.html");

/// How long a receiver waits for the user to accept an incoming transfer.
const CONFIRM_TIMEOUT_SECS: u64 = 300;

// ------------------------------------------------------------------ state

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Idle,
    Receiving,
    Sending,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub out_dir: String,
    pub streams: usize,
    pub transport: String,
    pub port: u16,
    pub theme: String,
    pub auto_accept: bool,
    pub follow_symlinks: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            out_dir: default_downloads_dir(),
            streams: 4,
            transport: "tcp".into(),
            port: mwri_drop_core::DEFAULT_PORT,
            theme: "dark".into(),
            auto_accept: false,
            follow_symlinks: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FileRow {
    pub rel_path: String,
    pub size: u64,
    /// `pending` | `active` | `done` | `failed`
    pub state: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LogLine {
    pub at_ms: u64,
    pub level: String,
    pub text: String,
}

/// An incoming transfer waiting for the user's decision.
struct Pending {
    files: Vec<FileRow>,
    total: u64,
    reply: std::sync::mpsc::Sender<bool>,
}

struct Inner {
    mode: Mode,
    /// Pairing code the receiver is currently offering.
    code: Option<String>,
    address: Option<String>,
    qr_svg: Option<String>,
    pending: Option<Pending>,
    progress: Option<ProgressSnapshot>,
    rows: Vec<FileRow>,
    log: VecDeque<LogLine>,
    settings: Settings,
    devices: Vec<String>,
    started_ms: u64,
    error: Option<String>,
}

impl Inner {
    fn new(settings: Settings) -> Self {
        Self {
            mode: Mode::Idle,
            code: None,
            address: None,
            qr_svg: None,
            pending: None,
            progress: None,
            rows: Vec::new(),
            log: VecDeque::new(),
            settings,
            devices: Vec::new(),
            started_ms: 0,
            error: None,
        }
    }

    fn log(&mut self, level: &str, text: impl Into<String>) {
        self.log.push_back(LogLine {
            at_ms: now_ms(),
            level: level.to_string(),
            text: text.into(),
        });
        while self.log.len() > 400 {
            self.log.pop_front();
        }
    }
}

/// Everything the browser sees, rebuilt on each change.
#[derive(Serialize)]
struct Snapshot<'a> {
    mode: Mode,
    code: Option<&'a str>,
    address: Option<&'a str>,
    qr_svg: Option<&'a str>,
    awaiting_confirm: bool,
    confirm_files: Vec<FileRow>,
    confirm_total: u64,
    progress: Option<ProgressSnapshot>,
    rows: &'a [FileRow],
    log: Vec<&'a LogLine>,
    settings: &'a Settings,
    devices: &'a [String],
    started_ms: u64,
    error: Option<&'a str>,
    version: &'static str,
    platform: &'static str,
}

pub struct Gui {
    inner: Arc<Mutex<Inner>>,
    tx: broadcast::Sender<String>,
    /// Set while a receiver is listening; cleared to stop it.
    receiving: Arc<AtomicBool>,
    /// Handle of the running send task, so Cancel can abort it.
    send_task: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>,
    receive_thread: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}

impl Gui {
    pub fn new() -> Self {
        let settings = load_settings();
        let (tx, _) = broadcast::channel(256);
        Self {
            inner: Arc::new(Mutex::new(Inner::new(settings))),
            tx,
            receiving: Arc::new(AtomicBool::new(false)),
            send_task: Arc::new(Mutex::new(None)),
            receive_thread: Arc::new(Mutex::new(None)),
        }
    }

    fn snapshot_json(&self) -> String {
        let g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        let pending_files = g
            .pending
            .as_ref()
            .map(|p| p.files.clone())
            .unwrap_or_default();
        let pending_total = g.pending.as_ref().map(|p| p.total).unwrap_or(0);
        let snap = Snapshot {
            mode: g.mode,
            code: g.code.as_deref(),
            address: g.address.as_deref(),
            qr_svg: g.qr_svg.as_deref(),
            awaiting_confirm: g.pending.is_some(),
            confirm_files: pending_files,
            confirm_total: pending_total,
            progress: g.progress,
            rows: &g.rows,
            log: g.log.iter().collect(),
            settings: &g.settings,
            devices: &g.devices,
            started_ms: g.started_ms,
            error: g.error.as_deref(),
            version: mwri_drop_core::VERSION,
            platform: mwri_drop_core::platform_tag(),
        };
        serde_json::to_string(&snap).unwrap_or_else(|_| "{}".into())
    }

    fn emit(&self) {
        let _ = self.tx.send(self.snapshot_json());
    }

    fn mutate(&self, f: impl FnOnce(&mut Inner)) {
        {
            let mut g = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut g);
        }
        self.emit();
    }
}

// ------------------------------------------------------------------ http

/// Minimal HTTP/1.1 over loopback. A full server crate would be more code in
/// the dependency tree than this is here, and every route is a handful of
/// bytes of JSON.
struct Request {
    method: String,
    path: String,
    query: String,
    body: Vec<u8>,
}

impl Request {
    fn json<T: for<'de> Deserialize<'de>>(&self) -> Option<T> {
        serde_json::from_slice(&self.body).ok()
    }

    fn param(&self, key: &str) -> Option<String> {
        for pair in self.query.split('&') {
            let (k, v) = pair.split_once('=')?;
            if k == key {
                return Some(percent_decode(v));
            }
        }
        None
    }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                let hi = (b[i + 1] as char).to_digit(16);
                let lo = (b[i + 2] as char).to_digit(16);
                if let (Some(h), Some(l)) = (hi, lo) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                } else {
                    out.push(b[i]);
                    i += 1;
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).to_string()
}

async fn read_request(sock: &mut TcpStream) -> std::io::Result<Request> {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    // Header block, up to the blank line.
    let head_end = loop {
        if let Some(pos) = find_double_crlf(&buf) {
            break pos;
        }
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "client closed before headers",
            ));
        }
        buf.extend_from_slice(&chunk[..n]);
        if buf.len() > 64 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "header block too large",
            ));
        }
    };

    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("GET").to_string();
    let target = parts.next().unwrap_or("/").to_string();

    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target.clone(), String::new()),
    };

    let mut content_length = 0usize;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    // The GUI only posts small JSON bodies; refuse anything that is not.
    if content_length > 8 * 1024 * 1024 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "body too large",
        ));
    }

    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < content_length {
        let n = sock.read(&mut chunk).await?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    body.truncate(content_length);

    Ok(Request {
        method,
        path,
        query,
        body,
    })
}

fn find_double_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

async fn respond(
    sock: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Referrer-Policy: no-referrer\r\nConnection: close\r\n\r\n",
        body.len()
    );
    sock.write_all(head.as_bytes()).await?;
    sock.write_all(body).await?;
    sock.flush().await
}

async fn respond_json(sock: &mut TcpStream, value: serde_json::Value) -> std::io::Result<()> {
    respond(
        sock,
        "200 OK",
        "application/json",
        value.to_string().as_bytes(),
    )
    .await
}

// ------------------------------------------------------------------ serve

/// Run the GUI until the process is stopped. Never returns in normal use.
pub fn run(open_browser: bool) -> Result<(), Error> {
    let gui = Arc::new(Gui::new());

    // Bind first so the URL in the terminal is the real one.
    let std_listener = StdTcpListener::bind(SocketAddr::new(
        IpAddr::V4(std::net::Ipv4Addr::LOCALHOST),
        0,
    ))
    .map_err(|e| Error::Other(format!("cannot bind the GUI on loopback: {e}")))?;
    std_listener.set_nonblocking(true).map_err(Error::Io)?;
    let port = std_listener.local_addr().map_err(Error::Io)?.port();
    let url = format!("http://127.0.0.1:{port}/");

    {
        let mut g = gui.inner.lock().unwrap_or_else(|e| e.into_inner());
        g.log("info", format!("interface listening on {url}"));
    }

    println!("mwri-drop GUI");
    println!("  open: {url}");
    println!("  (loopback only; nothing leaves this machine)");
    println!("  close this window or press Ctrl-C to stop");
    println!();

    if open_browser {
        let _ = open_in_browser(&url);
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(6)
        .enable_all()
        .build()
        .map_err(|e| Error::Other(format!("runtime: {e}")))?;

    rt.block_on(async move {
        let listener = TcpListener::from_std(std_listener)
            .map_err(|e| Error::Other(format!("listener: {e}")))?;
        loop {
            let (sock, _peer) = match listener.accept().await {
                Ok(v) => v,
                Err(_) => continue,
            };
            let gui = Arc::clone(&gui);
            tokio::spawn(async move {
                let _ = handle_conn(gui, sock).await;
            });
        }
        #[allow(unreachable_code)]
        Ok::<(), Error>(())
    })
}

fn open_in_browser(url: &str) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/c", "start", "", url])
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(url).spawn()?;
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(url).spawn()?;
    }
    Ok(())
}

async fn handle_conn(gui: Arc<Gui>, mut sock: TcpStream) -> std::io::Result<()> {
    let req = match read_request(&mut sock).await {
        Ok(r) => r,
        Err(_) => return Ok(()),
    };

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") => {
            respond(
                &mut sock,
                "200 OK",
                "text/html; charset=utf-8",
                INDEX_HTML.as_bytes(),
            )
            .await
        }
        ("GET", "/api/state") => {
            let v: serde_json::Value =
                serde_json::from_str(&gui.snapshot_json()).unwrap_or_default();
            respond_json(&mut sock, v).await
        }
        ("GET", "/api/events") => serve_events(gui, sock).await,
        ("GET", "/api/fs") => {
            let path = req.param("path").unwrap_or_else(default_browse_root);
            respond_json(&mut sock, list_dir(&path)).await
        }
        ("POST", "/api/settings") => {
            if let Some(next) = req.json::<Settings>() {
                let next = Settings {
                    port: next.port.clamp(1024, 65535),
                    streams: next.streams.clamp(1, 16),
                    ..next
                };
                save_settings(&next);
                gui.mutate(|g| {
                    g.settings = next;
                    g.log("info", "settings saved");
                });
            }
            respond_json(&mut sock, serde_json::json!({"ok": true})).await
        }
        ("POST", "/api/discover") => {
            let peers = tokio::task::spawn_blocking(|| {
                discovery::discover(std::time::Duration::from_secs(4))
            })
            .await
            .unwrap_or_else(|_| Ok(Vec::new()))
            .unwrap_or_default();
            let list: Vec<String> = peers
                .iter()
                .map(|p| format!("{}|{}|{}", p.addr, p.name, p.platform))
                .collect();
            gui.mutate(|g| {
                g.devices = list.clone();
                if list.is_empty() {
                    g.log("warn", "no receiver found on this network");
                } else {
                    g.log("info", format!("found {} receiver(s)", list.len()));
                }
            });
            respond_json(&mut sock, serde_json::json!({"devices": list})).await
        }
        ("POST", "/api/receive/start") => {
            let out_dir = req
                .json::<serde_json::Value>()
                .and_then(|v| {
                    v.get("out_dir")
                        .and_then(|s| s.as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| gui.inner.lock().unwrap().settings.out_dir.clone());
            start_receiver(Arc::clone(&gui), out_dir, &mut sock).await
        }
        ("POST", "/api/receive/stop") => {
            stop_receiver(&gui);
            respond_json(&mut sock, serde_json::json!({"ok": true})).await
        }
        ("POST", "/api/confirm") => {
            let accept = req
                .json::<serde_json::Value>()
                .and_then(|v| v.get("accept").and_then(|b| b.as_bool()))
                .unwrap_or(false);
            let tx = gui
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .pending
                .as_ref()
                .map(|p| p.reply.clone());
            if let Some(tx) = tx {
                let _ = tx.send(accept);
                gui.mutate(|g| {
                    g.log(
                        "info",
                        if accept {
                            "transfer accepted"
                        } else {
                            "transfer declined"
                        },
                    );
                });
            }
            respond_json(&mut sock, serde_json::json!({"ok": true})).await
        }
        ("POST", "/api/send") => send_start(Arc::clone(&gui), &req, &mut sock).await,
        ("POST", "/api/send/cancel") => {
            let handle = gui
                .send_task
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(h) = handle {
                h.abort();
            }
            gui.mutate(|g| {
                g.mode = Mode::Idle;
                g.error = None;
                g.log("warn", "send cancelled");
            });
            respond_json(&mut sock, serde_json::json!({"ok": true})).await
        }
        _ => respond(&mut sock, "404 Not Found", "text/plain", b"not found").await,
    }
}

async fn serve_events(gui: Arc<Gui>, mut sock: TcpStream) -> std::io::Result<()> {
    let mut rx = gui.tx.subscribe();
    let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                Cache-Control: no-store\r\nConnection: keep-alive\r\n\r\n";
    sock.write_all(head.as_bytes()).await?;

    // Send the current state immediately so the page paints without waiting
    // for the first change.
    let initial = format!("data: {}\n\n", gui.snapshot_json());
    sock.write_all(initial.as_bytes()).await?;
    sock.flush().await?;

    loop {
        match rx.recv().await {
            Ok(msg) => {
                if sock
                    .write_all(format!("data: {msg}\n\n").as_bytes())
                    .await
                    .is_err()
                {
                    return Ok(());
                }
                if sock.flush().await.is_err() {
                    return Ok(());
                }
            }
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => return Ok(()),
        }
    }
}

// -------------------------------------------------------------- receives

async fn start_receiver(
    gui: Arc<Gui>,
    out_dir: String,
    sock: &mut TcpStream,
) -> std::io::Result<()> {
    if gui.receiving.load(Ordering::SeqCst) {
        return respond_json(
            sock,
            serde_json::json!({"ok": false, "error": "already receiving"}),
        )
        .await;
    }

    let out_path = PathBuf::from(&out_dir);
    if let Err(e) = std::fs::create_dir_all(&out_path) {
        let msg = format!("cannot create {}: {e}", out_path.display());
        gui.mutate(|g| {
            g.error = Some(msg.clone());
            g.log("error", msg);
        });
        return respond_json(
            sock,
            serde_json::json!({"ok": false, "error": e.to_string()}),
        )
        .await;
    }

    let settings = gui.inner.lock().unwrap().settings.clone();
    let code = PairingCode::generate();
    let code_str = code.as_str().to_string();

    let listener = match TcpListener::bind(SocketAddr::new(
        IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
        settings.port,
    ))
    .await
    {
        Ok(l) => l,
        Err(e) => {
            let msg = format!("cannot listen on port {}: {e}", settings.port);
            gui.mutate(|g| {
                g.error = Some(msg.clone());
                g.log("error", msg);
            });
            return respond_json(
                sock,
                serde_json::json!({"ok": false, "error": e.to_string()}),
            )
            .await;
        }
    };
    let bound = listener
        .local_addr()
        .map(|a| a.port())
        .unwrap_or(settings.port);

    let ip = local_ip().unwrap_or(IpAddr::from([127, 0, 0, 1]));
    let addr = SocketAddr::new(ip, bound);
    let payload = discovery::qr_payload(addr, code.as_str());
    let qr = qr_svg(&payload);

    gui.receiving.store(true, Ordering::SeqCst);
    gui.mutate(|g| {
        g.mode = Mode::Receiving;
        g.code = Some(code_str.clone());
        g.address = Some(addr.to_string());
        g.qr_svg = qr;
        g.error = None;
        g.progress = None;
        g.rows.clear();
        g.started_ms = now_ms();
        g.log("info", format!("receiving on {}", addr));
    });

    // A dedicated thread per receiver: the core asks the user for confirmation
    // through a blocking callback, and blocking a GUI worker for the 300 s a
    // person might reasonably take would starve everything else.
    let cfg = ReceiveConfig {
        code,
        out_dir: out_path.clone(),
        streams: settings.streams,
        deadline: std::time::Duration::from_secs(120),
        auto_accept: settings.auto_accept,
        device_name: device_name(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };

    let gui_bg = Arc::clone(&gui);
    let progress = Progress::new(0, 0);
    let progress_bg = Arc::clone(&progress);

    // The receiver runs on its own OS thread with its own runtime. The core
    // asks a human to confirm a transfer through a blocking callback, and
    // blocking a worker of the UI's runtime froze the whole window: the
    // heartbeat stopped, every request timed out, and the page could not even
    // paint the prompt asking whether to accept. Separate runtime, separate
    // threads, no shared starvation.
    let running = Arc::clone(&gui.receiving);
    let stop = Arc::clone(&gui.receiving);

    let thread = std::thread::Builder::new()
        .name("mwri-drop-receiver".into())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => {
                    gui_bg.mutate(|g| {
                        g.error = Some(e.to_string());
                        g.log("error", format!("receiver runtime: {e}"));
                    });
                    return;
                }
            };

            let gui_in = Arc::clone(&gui_bg);
            rt.block_on(async move {
                let _advertiser = discovery::advertise(bound, &device_name()).ok();

                loop {
                    if !stop.load(Ordering::SeqCst) {
                        break;
                    }
                    // A short accept window is what makes Stop work: a bare
                    // accept() would keep the port bound until the process ends.
                    let accepted = tokio::time::timeout(
                        std::time::Duration::from_millis(400),
                        listener.accept(),
                    )
                    .await;
                    let (control, peer) = match accepted {
                        Ok(Ok(v)) => v,
                        Ok(Err(_)) => continue,
                        Err(_) => continue,
                    };

                    let confirm = {
                        let gui = Arc::clone(&gui_in);
                        move |manifest: &transfer::ManifestMsg| -> bool {
                            let files: Vec<FileRow> = manifest
                                .files
                                .iter()
                                .map(|f| FileRow {
                                    rel_path: f.rel_path.clone(),
                                    size: f.size,
                                    state: "pending".into(),
                                })
                                .collect();
                            let total: u64 = manifest.files.iter().map(|f| f.size).sum();
                            let (tx, rx) = std::sync::mpsc::channel::<bool>();
                            gui.mutate(|g| {
                                g.pending = Some(Pending {
                                    files: files.clone(),
                                    total,
                                    reply: tx,
                                });
                                g.rows = files;
                                g.progress = None;
                                g.log(
                                    "info",
                                    format!(
                                        "incoming: {} file(s), {}",
                                        manifest.files.len(),
                                        human(total)
                                    ),
                                );
                            });
                            let decision = rx
                                .recv_timeout(std::time::Duration::from_secs(CONFIRM_TIMEOUT_SECS))
                                .unwrap_or(false);
                            gui.mutate(|g| {
                                g.pending = None;
                                if decision {
                                    g.started_ms = now_ms();
                                }
                            });
                            decision
                        }
                    };

                    match transfer::receive_control(
                        control,
                        peer,
                        &cfg,
                        Arc::clone(&progress_bg),
                        &confirm,
                    )
                    .await
                    {
                        Ok(report) => {
                            let bytes = report.bytes_received;
                            let count = report.files.len();
                            gui_in.mutate(|g| {
                                g.rows = report
                                    .files
                                    .iter()
                                    .map(|f| FileRow {
                                        rel_path: f.rel_path.clone(),
                                        size: 0,
                                        state: "done".into(),
                                    })
                                    .collect();
                                g.progress = Some(ProgressSnapshot {
                                    bytes_done: bytes,
                                    bytes_total: bytes,
                                    files_done: count as u64,
                                    files_total: count as u64,
                                });
                                g.log("ok", format!("received {count} file(s), {}", human(bytes)));
                            });
                        }
                        Err(e) => {
                            gui_in.mutate(|g| {
                                g.error = Some(e.to_string());
                                g.log("error", format!("transfer failed: {e}"));
                            });
                        }
                    }
                }
            });

            running.store(false, Ordering::SeqCst);
            gui_bg.mutate(|g| {
                if g.mode == Mode::Receiving {
                    g.mode = Mode::Idle;
                    g.code = None;
                    g.address = None;
                    g.qr_svg = None;
                    g.progress = None;
                    g.pending = None;
                }
            });
        });

    match thread {
        Ok(h) => {
            *gui.receive_thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(h);
        }
        Err(e) => {
            gui.receiving.store(false, Ordering::SeqCst);
            let msg = format!("could not start the receiver thread: {e}");
            gui.mutate(|g| {
                g.mode = Mode::Idle;
                g.error = Some(msg.clone());
                g.log("error", msg);
            });
            return respond_json(
                sock,
                serde_json::json!({"ok": false, "error": "thread spawn failed"}),
            )
            .await;
        }
    }

    respond_json(
        sock,
        serde_json::json!({"ok": true, "address": addr.to_string(), "code": code_str}),
    )
    .await
}

fn stop_receiver(gui: &Gui) {
    gui.receiving.store(false, Ordering::SeqCst);
    // The thread stops itself: `receiving` is false and its accept loop has a
    // 400 ms window, so it notices within one tick.
    let _ = gui
        .receive_thread
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take();
    gui.mutate(|g| {
        g.mode = Mode::Idle;
        g.code = None;
        g.address = None;
        g.qr_svg = None;
        g.progress = None;
        g.pending = None;
        g.log("warn", "receiver stopped");
    });
}

// ------------------------------------------------------------------ sends

#[derive(Deserialize)]
struct SendRequest {
    paths: Vec<String>,
    #[serde(default)]
    to: Option<String>,
    code: String,
    #[serde(default)]
    streams: Option<usize>,
    #[serde(default)]
    transport: Option<String>,
}

async fn send_start(gui: Arc<Gui>, req: &Request, sock: &mut TcpStream) -> std::io::Result<()> {
    let Some(body) = req.json::<SendRequest>() else {
        return respond_json(
            sock,
            serde_json::json!({"ok": false, "error": "bad request"}),
        )
        .await;
    };

    if body.paths.is_empty() {
        return respond_json(
            sock,
            serde_json::json!({"ok": false, "error": "choose at least one file or folder"}),
        )
        .await;
    }

    let code = match PairingCode::parse(&body.code) {
        Ok(c) => c,
        Err(e) => {
            let msg = e.to_string();
            gui.mutate(|g| g.log("error", msg.clone()));
            return respond_json(sock, serde_json::json!({"ok": false, "error": msg})).await;
        }
    };

    let addr = match body.to.as_deref() {
        Some(s) if !s.trim().is_empty() => match parse_addr(s) {
            Ok(a) => a,
            Err(e) => {
                let msg = e.to_string();
                gui.mutate(|g| g.log("error", msg.clone()));
                return respond_json(sock, serde_json::json!({"ok": false, "error": msg})).await;
            }
        },
        _ => {
            let peers = tokio::task::spawn_blocking(|| {
                discovery::discover(std::time::Duration::from_secs(4))
            })
            .await
            .unwrap_or_else(|_| Ok(Vec::new()))
            .unwrap_or_default();
            match peers.first() {
                Some(p) => p.addr,
                None => {
                    return respond_json(
                        sock,
                        serde_json::json!({"ok": false, "error": "no receiver found; enter an address"}),
                    )
                    .await
                }
            }
        }
    };

    let settings = gui.inner.lock().unwrap().settings.clone();
    let follow = settings.follow_symlinks;
    let paths: Vec<PathBuf> = body.paths.iter().map(PathBuf::from).collect();

    let mut warns = Vec::new();
    let files = match transfer::collect_sources(&paths, follow, &mut |w| warns.push(w)) {
        Ok(f) => f,
        Err(e) => {
            let msg = e.to_string();
            gui.mutate(|g| g.log("error", msg.clone()));
            return respond_json(sock, serde_json::json!({"ok": false, "error": msg})).await;
        }
    };
    if files.is_empty() {
        return respond_json(
            sock,
            serde_json::json!({"ok": false, "error": "nothing to send in the chosen paths"}),
        )
        .await;
    }

    let total: u64 = files.iter().map(|f| f.size).sum();
    let rows: Vec<FileRow> = files
        .iter()
        .map(|f| FileRow {
            rel_path: f.rel_path.clone(),
            size: f.size,
            state: "pending".into(),
        })
        .collect();
    let count = files.len();
    let transport = match body.transport.as_deref().unwrap_or(&settings.transport) {
        "quic" => Transport::Quic,
        _ => Transport::Tcp,
    };
    let streams = body.streams.unwrap_or(settings.streams).clamp(1, 16);

    gui.mutate(|g| {
        g.mode = Mode::Sending;
        g.error = None;
        g.rows = rows.clone();
        g.progress = Some(ProgressSnapshot {
            bytes_done: 0,
            bytes_total: total,
            files_done: 0,
            files_total: count as u64,
        });
        g.started_ms = now_ms();
        for w in &warns {
            g.log("warn", w.clone());
        }
        g.log(
            "info",
            format!("sending {} file(s), {} to {}", count, human(total), addr),
        );
    });

    let progress = Progress::new(total, count as u64);
    let gui_bg = Arc::clone(&gui);
    let progress_bg = Arc::clone(&progress);

    let handle = tokio::spawn(async move {
        let pump = {
            let gui = Arc::clone(&gui_bg);
            let progress = Arc::clone(&progress_bg);
            tokio::spawn(async move {
                loop {
                    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                    let snap = progress.snapshot();
                    gui.mutate(|g| g.progress = Some(snap));
                }
            })
        };

        let cfg = SendConfig {
            code,
            streams,
            deadline: std::time::Duration::from_secs(60),
            device_name: device_name(),
            interrupt_after_bytes: None,
            corrupt_chunk_once: None,
        };

        let result = if transport == Transport::Quic {
            mwri_drop_core::quic::send_to(addr, files, cfg, Arc::clone(&progress_bg)).await
        } else {
            transfer::send_to(addr, files, cfg, Arc::clone(&progress_bg)).await
        };

        pump.abort();

        match result {
            Ok(report) => {
                let bytes = report.bytes_sent;
                gui_bg.mutate(|g| {
                    g.mode = Mode::Idle;
                    g.rows = report
                        .files
                        .iter()
                        .map(|f| FileRow {
                            rel_path: f.rel_path.clone(),
                            size: 0,
                            state: "done".into(),
                        })
                        .collect();
                    g.progress = Some(ProgressSnapshot {
                        bytes_done: bytes,
                        bytes_total: bytes,
                        files_done: report.files.len() as u64,
                        files_total: report.files.len() as u64,
                    });
                    g.log(
                        "ok",
                        format!("sent {} file(s), {}", report.files.len(), human(bytes)),
                    );
                });
            }
            Err(e) => {
                let msg = e.to_string();
                gui_bg.mutate(|g| {
                    g.mode = Mode::Idle;
                    g.error = Some(msg.clone());
                    g.log("error", format!("send failed: {msg}"));
                });
            }
        }
    });

    *gui.send_task.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);

    respond_json(
        sock,
        serde_json::json!({"ok": true, "files": count, "bytes": total}),
    )
    .await
}

fn parse_addr(s: &str) -> Result<SocketAddr, Error> {
    let s = s.trim();
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Ok(a);
    }
    let with_port = s.rsplit_once(':').is_some();
    if !with_port {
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

// ------------------------------------------------------------ filesystem

fn default_browse_root() -> String {
    if cfg!(windows) {
        std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into())
    } else {
        std::env::var("HOME").unwrap_or_else(|_| "/".into())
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

fn list_dir(path: &str) -> serde_json::Value {
    let dir = PathBuf::from(path);
    let mut entries = Vec::new();

    if let Ok(rd) = std::fs::read_dir(&dir) {
        for entry in rd.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let md = entry.metadata();
            let is_dir = md.as_ref().map(|m| m.is_dir()).unwrap_or(false);
            let size = md.as_ref().map(|m| m.len()).unwrap_or(0);
            entries.push(serde_json::json!({
                "name": name,
                "path": entry.path().to_string_lossy(),
                "dir": is_dir,
                "size": size,
            }));
        }
    }
    // Directories first, then case-insensitive by name.
    entries.sort_by(|a, b| {
        let ad = a["dir"].as_bool().unwrap_or(false);
        let bd = b["dir"].as_bool().unwrap_or(false);
        bd.cmp(&ad).then_with(|| {
            let an = a["name"].as_str().unwrap_or("").to_lowercase();
            let bn = b["name"].as_str().unwrap_or("").to_lowercase();
            an.cmp(&bn)
        })
    });

    // Roots the picker can jump to.
    let mut roots = Vec::new();
    if cfg!(windows) {
        for letter in b"CDEFGH" {
            let p = format!("{}:\\", *letter as char);
            if Path::new(&p).exists() {
                roots.push(serde_json::json!({"name": p.clone(), "path": p}));
            }
        }
    } else {
        for p in ["/", "/home", "/mnt", "/media"] {
            if Path::new(p).exists() {
                roots.push(serde_json::json!({"name": p, "path": p}));
            }
        }
    }

    serde_json::json!({
        "path": dir.to_string_lossy(),
        "parent": dir.parent().map(|p| p.to_string_lossy().to_string()),
        "entries": entries,
        "roots": roots,
    })
}

// -------------------------------------------------------------- helpers

fn qr_svg(payload: &str) -> Option<String> {
    let code = qrcode::QrCode::new(payload.as_bytes()).ok()?;
    let svg = code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .dark_color(qrcode::render::svg::Color("#0b1020"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build();
    Some(svg)
}

fn local_ip() -> Option<IpAddr> {
    local_ip_address::local_ip().ok()
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "mwri-drop".into())
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn human(n: u64) -> String {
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

fn settings_path() -> PathBuf {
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
        .join("gui-settings.json")
}

fn load_settings() -> Settings {
    let p = settings_path();
    match std::fs::read_to_string(&p) {
        Ok(s) => serde_json::from_str(&s).unwrap_or_default(),
        Err(_) => Settings::default(),
    }
}

fn save_settings(s: &Settings) {
    let p = settings_path();
    if let Some(parent) = p.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(s) {
        let _ = std::fs::write(p, json);
    }
}
