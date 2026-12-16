//! `Engine::send` must not block its caller.
//!
//! The caller is the thread that draws the window. Resolving a receiver with
//! address discovery takes up to four seconds, and collecting a large directory
//! takes seconds too. Both used to be done before returning — so the "Send"
//! button, pressed with the address left blank because the UI literally says
//! "leave blank to find automatically", froze the whole application for four
//! seconds every single time.
//!
//! These tests assert the property directly: the call returns immediately, the
//! work happens in the background, and Cancel during that work is honoured.

#![allow(dead_code)]

#[path = "../src/engine.rs"]
mod engine;

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use engine::{Engine, Mode, Settings};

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
            "mwri-drop-app-send-{}-{tag}-{nanos}-{n}",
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

fn base_settings(out_dir: &Path) -> Settings {
    let port = {
        let l = TcpListener::bind(("0.0.0.0", 0)).expect("cannot reserve a port");
        l.local_addr().expect("no address").port()
    };
    Settings {
        out_dir: out_dir.to_string_lossy().to_string(),
        port,
        streams: 2,
        transport: "tcp".into(),
        auto_accept: false,
        follow_symlinks: false,
        lang: "en".into(),
        theme: "dark".into(),
    }
}

fn wait_until(engine: &Engine, what: &str, mut cond: impl FnMut(&engine::Snapshot) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let snap = engine.snapshot();
        if cond(&snap) {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out waiting for {what}: mode={:?} error={:?}",
                snap.mode, snap.error
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Sending with no address performs mDNS discovery. The call must return at
/// once and the caller must be free to keep drawing (and to cancel).
#[test]
fn send_returns_immediately_when_it_has_to_discover_the_receiver() {
    let tmp = TempDir::new("discover");
    let src = tmp.join("payload.txt");
    std::fs::write(&src, b"hello").expect("write");
    let settings = base_settings(&tmp.join("out"));
    let engine = Engine::new();

    let started = Instant::now();
    engine.send(
        vec![src.to_string_lossy().to_string()],
        None, // blank address: discovery, up to four seconds
        "123456".to_string(),
        &settings,
    );
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_millis(300),
        "Engine::send blocked its caller for {elapsed:?}; the window would freeze"
    );
    // It is now working in the background, and says so.
    assert_eq!(engine.snapshot().mode, Mode::Sending);

    // Do not leave the discovery thread running into the next test.
    engine.cancel_send();
}

/// Cancelling while the background work is still preparing must win: when the
/// preparation ends, the state it would have written must be discarded.
#[test]
fn cancelling_during_preparation_discards_the_result() {
    let tmp = TempDir::new("prepcancel");
    let src = tmp.join("payload.txt");
    std::fs::write(&src, b"hello").expect("write");
    let settings = base_settings(&tmp.join("out"));
    let engine = Engine::new();

    engine.send(
        vec![src.to_string_lossy().to_string()],
        None,
        "123456".to_string(),
        &settings,
    );
    engine.cancel_send();
    assert_eq!(engine.snapshot().mode, Mode::Idle);

    // Wait past the discovery window. A cancellation that was honoured leaves
    // no error and no "sending" line behind; a lost race would leave one.
    std::thread::sleep(Duration::from_secs(5));
    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Idle,
        "the cancelled send came back to life: mode={:?}",
        snap.mode
    );
    assert!(
        snap.error.is_none(),
        "the cancelled send reported an error: {:?}",
        snap.error
    );
    assert!(
        !snap.log.iter().any(|l| l.text.starts_with("sending ")),
        "the cancelled send started anyway: {:?}",
        snap.log.iter().map(|l| &l.text).collect::<Vec<_>>()
    );
}

/// A bad code is rejected before any background work is started, so the user
/// gets their answer immediately and nothing is left running.
#[test]
fn a_bad_code_is_rejected_without_starting_a_job() {
    let tmp = TempDir::new("badcode");
    let src = tmp.join("payload.txt");
    std::fs::write(&src, b"hello").expect("write");
    let settings = base_settings(&tmp.join("out"));
    let engine = Engine::new();

    engine.send(
        vec![src.to_string_lossy().to_string()],
        None,
        "12".to_string(),
        &settings,
    );
    let snap = engine.snapshot();
    assert_eq!(snap.mode, Mode::Idle);
    assert!(snap.error.is_some(), "a short code was accepted silently");
    assert!(
        snap.log
            .iter()
            .all(|l| !l.text.starts_with("sending ") && l.text != "preparing the transfer"),
        "a bad code started a preparation job"
    );
    wait_until(&engine, "nothing to happen", |s| s.mode == Mode::Idle);
}
