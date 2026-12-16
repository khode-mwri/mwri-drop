//! What "Stop" means, and what it must not leave behind.
//!
//! The receiver's cancel signal is a Tokio `Notify`. A `Notify` stores a permit
//! when it is notified with nobody waiting, and the next `notified().await`
//! consumes that permit immediately. That is exactly the shape of a Stop
//! pressed between transfers: the receiver thread is in `accept`, not in the
//! transfer, so nothing consumes the permit, and the next session starts with
//! it still armed. The first transfer after a restart would be cancelled by a
//! Stop that the user pressed minutes ago.
//!
//! This file pins that behaviour with real transfers on a real socket.

#![allow(dead_code)]

#[path = "../src/engine.rs"]
mod engine;

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use engine::{Engine, Mode, Settings};
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{self, Progress, SendConfig, SendReport};

const WAIT: Duration = Duration::from_secs(15);

type SendResult = Result<SendReport, String>;

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "mwri-drop-app-restart-{}-{tag}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("cannot create the test directory");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.path).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("cannot create parent");
    }
    let mut f = std::fs::File::create(path).expect("cannot create file");
    f.write_all(bytes).expect("cannot write file");
}

fn wait_until(engine: &Engine, what: &str, mut cond: impl FnMut(&engine::Snapshot) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        let snap = engine.snapshot();
        if cond(&snap) {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out waiting for {what}\nmode={:?} error={:?}",
                snap.mode, snap.error
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn free_port() -> u16 {
    let l = TcpListener::bind(("0.0.0.0", 0)).expect("cannot reserve a port");
    let port = l.local_addr().expect("no address").port();
    drop(l);
    port
}

fn base_settings(out_dir: &Path) -> Settings {
    Settings {
        out_dir: out_dir.to_string_lossy().to_string(),
        port: free_port(),
        streams: 2,
        transport: "tcp".into(),
        auto_accept: false,
        follow_symlinks: false,
        lang: "en".into(),
        theme: "dark".into(),
    }
}

fn start_receiver(engine: &Engine, settings: &Settings) -> (String, SocketAddr, u16) {
    for _ in 0..12 {
        let mut s = settings.clone();
        s.port = free_port();
        engine.clear_error();
        engine.start_receive(&s);
        let snap = engine.snapshot();
        if snap.mode == Mode::Receiving {
            let code = snap.code.clone().expect("no pairing code");
            return (
                code,
                SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), s.port),
                s.port,
            );
        }
        engine.stop_receive();
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("could not start a receiver");
}

fn stop_receiver(engine: &Engine) {
    engine.stop_receive();
    wait_until(engine, "the receiver to go idle", |s| s.mode == Mode::Idle);
}

fn core_send(
    addr: SocketAddr,
    code: &str,
    paths: Vec<PathBuf>,
    streams: usize,
) -> std::thread::JoinHandle<SendResult> {
    let code = code.to_string();
    std::thread::spawn(move || {
        let mut warnings = Vec::new();
        let files = transfer::collect_sources(&paths, false, &mut |w| warnings.push(w))
            .map_err(|e| e.to_string())?;
        let total: u64 = files.iter().map(|f| f.size).sum();
        let progress = Progress::new(total, files.len() as u64);
        let mut cfg = SendConfig::new(PairingCode::parse(&code).expect("valid code"));
        cfg.streams = streams;
        cfg.deadline = Duration::from_secs(20);
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        rt.block_on(transfer::send_to(addr, files, cfg, progress))
            .map_err(|e| e.to_string())
    })
}

/// Stop then Start, then one transfer. The transfer must succeed: a Stop that
/// happened before the session started must not cancel it.
#[test]
fn a_fresh_session_after_stop_accepts_its_first_transfer() {
    let tmp = TempDir::new("fresh");
    let src = tmp.join("hello.txt");
    let out = tmp.join("out");
    let payload = b"the first transfer after a restart must not be cancelled\n".repeat(8);
    write_file(&src, &payload);

    let settings = base_settings(&out);
    let engine = Engine::new();

    // A receiver is started and stopped with nothing in flight: exactly what a
    // user does when they change their mind about listening.
    let _first = start_receiver(&engine, &settings);
    stop_receiver(&engine);

    // The next session is a clean Start.
    let (code, addr, _port) = start_receiver(&engine, &settings);
    let sender = core_send(addr, &code, vec![src.clone()], 2);

    // The prompt appears, which means the connection was accepted and the
    // handshake ran.
    wait_until(&engine, "the confirmation prompt", |s| s.awaiting_confirm);
    engine.confirm(true);

    let result = sender.join().expect("sender thread panicked");
    let snap = engine.snapshot();
    assert!(
        result.is_ok(),
        "the very first transfer of a fresh session failed: {:?}\nstate: mode={:?} error={:?}",
        result.err(),
        snap.mode,
        snap.error
    );

    let landed = out.join("hello.txt");
    assert!(
        landed.is_file(),
        "the file never landed at {}; receiver error: {:?}",
        landed.display(),
        snap.error
    );
    assert_eq!(std::fs::read(&landed).expect("read"), payload);

    stop_receiver(&engine);
}

/// The same thing without the prompt, so nothing else can be blamed: with
/// auto-accept on, the first transfer after a restart must complete.
#[test]
fn a_fresh_session_after_stop_with_auto_accept_completes() {
    let tmp = TempDir::new("auto");
    let src = tmp.join("auto.txt");
    let out = tmp.join("out");
    write_file(&src, b"auto-accepted bytes");

    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    let engine = Engine::new();

    let _first = start_receiver(&engine, &settings);
    stop_receiver(&engine);

    let (code, addr, _port) = start_receiver(&engine, &settings);
    let sender = core_send(addr, &code, vec![src.clone()], 2);
    let result = sender.join().expect("sender thread panicked");
    let snap = engine.snapshot();
    assert!(
        result.is_ok(),
        "a transfer on a fresh session after Stop failed: {:?}\nstate: mode={:?} error={:?}",
        result.err(),
        snap.mode,
        snap.error
    );
    assert!(
        out.join("auto.txt").is_file(),
        "the file never landed; receiver error: {:?}",
        snap.error
    );

    stop_receiver(&engine);
}

/// Three sessions in a row, each with a transfer: the cancel state must not
/// accumulate across restarts.
#[test]
fn repeated_stop_and_start_cycles_keep_working() {
    let tmp = TempDir::new("cycles");
    let out = tmp.join("out");
    let engine = Engine::new();
    let mut settings = base_settings(&out);
    settings.auto_accept = true;

    for i in 0..3u32 {
        let src = tmp.join(&format!("cycle-{i}.txt"));
        write_file(&src, format!("cycle {i} payload").as_bytes());

        let (code, addr, _port) = start_receiver(&engine, &settings);
        let sender = core_send(addr, &code, vec![src.clone()], 2);
        let result = sender.join().expect("sender thread panicked");
        let snap = engine.snapshot();
        assert!(
            result.is_ok(),
            "cycle {i} failed: {:?}\nstate: mode={:?} error={:?}",
            result.err(),
            snap.mode,
            snap.error
        );
        assert!(
            out.join(format!("cycle-{i}.txt")).is_file(),
            "cycle {i} never landed; error: {:?}",
            snap.error
        );

        stop_receiver(&engine);
    }
}

/// Stopping while the confirmation prompt is up is the user saying "no". It
/// must leave no error behind: the window should return to idle, ready.
#[test]
fn stopping_during_the_prompt_is_not_an_error() {
    let tmp = TempDir::new("stopconfirm");
    let src = tmp.join("offer.txt");
    let out = tmp.join("out");
    write_file(&src, b"this must not be written");
    let settings = base_settings(&out);
    let engine = Engine::new();
    let (code, addr, _port) = start_receiver(&engine, &settings);

    let sender = core_send(addr, &code, vec![src.clone()], 2);
    wait_until(&engine, "the confirmation prompt", |s| s.awaiting_confirm);
    engine.stop_receive();
    let snap = engine.snapshot();
    assert_eq!(snap.mode, Mode::Idle, "stop did not go idle");
    assert!(
        snap.error.is_none(),
        "pressing Stop during the prompt left an error shown to the user: {:?}",
        snap.error
    );
    assert!(
        !snap.awaiting_confirm,
        "the prompt was left open after Stop"
    );
    let _ = sender.join();
    assert!(
        !out.join("offer.txt").exists(),
        "the file landed after Stop during the prompt"
    );
}

/// Stopping mid-transfer is a user action, not a failure. It must not leave a
/// red error banner in the window.
#[test]
fn stopping_mid_transfer_is_not_an_error() {
    let tmp = TempDir::new("stopmine");
    let src = tmp.join("big.bin");
    let out = tmp.join("out");
    std::fs::create_dir_all(&out).expect("out dir");
    let size: u64 = 256 * 1024 * 1024;
    {
        let f = std::fs::File::create(&src).expect("big file");
        f.set_len(size).expect("size big file");
    }
    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    settings.streams = 2;
    let engine = Engine::new();
    let (code, addr, _port) = start_receiver(&engine, &settings);
    let sender = core_send(addr, &code, vec![src.clone()], 2);

    let deadline = Instant::now() + Duration::from_secs(90);
    let partial = out.join("big.bin.mwridrop-partial");
    while Instant::now() < deadline && !partial.exists() {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        partial.exists(),
        "the transfer never reached the data phase"
    );

    engine.stop_receive();
    let snap = engine.snapshot();
    assert_eq!(snap.mode, Mode::Idle, "stop did not go idle");
    assert!(
        snap.error.is_none(),
        "pressing Stop mid-transfer left an error in the window: {:?}",
        snap.error
    );
    let _ = sender.join();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        !out.join("big.bin").exists(),
        "the file completed after Stop"
    );
}
