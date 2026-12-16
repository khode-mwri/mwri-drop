//! End-to-end tests for the application's transfer engine.
//!
//! These are the tests that prove the app actually does its job: a real
//! listener, a real pairing handshake, real bytes on disk. Nothing here trusts
//! a status flag alone — a transfer only counts as working when the bytes in
//! the destination directory match the bytes that were sent.
//!
//! `engine.rs` is pulled in with `#[path]` because `mwri_drop_app` is a binary
//! crate with no library target, so an integration test cannot `use` it. The
//! module compiles unchanged; the crate-level `dead_code` allowance is only
//! there because a test harness does not call every engine entry point.
//!
//! The sender side is driven through `mwri_drop_core::transfer::send_to`, the
//! same API the CLI uses, so a bug that only lives in the app's engine shows up
//! here rather than being hidden by the app's own client code.
//!
//! Conventions:
//! - every test gets its own directory under `std::env::temp_dir()`, removed on
//!   the way out (including on panic, via `Drop`);
//! - every wait is a generous poll, never a fixed sleep hoping for the best;
//! - ports come from the OS and are retried, because the engine binds
//!   `0.0.0.0:<port>` while this test dials `127.0.0.1:<port>`.

#![allow(dead_code)] // engine.rs exposes more than a test harness exercises.

#[path = "../src/engine.rs"]
mod engine;

use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use engine::{Engine, FileRow, Mode, RowState, Settings};
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{
    self, Progress, ReceiveConfig, ReceiveReport, SendConfig, SendReport,
};

/// Every wait in this file uses this budget. A transfer that needs longer than
/// this on loopback is broken, not slow.
const WAIT: Duration = Duration::from_secs(15);

/// The sender side of a transfer, as an error string so a failure is readable.
type SendResult = Result<SendReport, String>;

// --------------------------------------------------------------------- helpers

/// A unique directory per test, removed when the test ends (even on panic).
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
            "mwri-drop-app-e2e-{}-{tag}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path)
            .unwrap_or_else(|e| panic!("cannot create test directory {}: {e}", path.display()));
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // A receiver thread may still be closing a handle for a moment after
        // the test stops it; retry briefly instead of leaving debris behind.
        for _ in 0..20 {
            match std::fs::remove_dir_all(&self.path) {
                Ok(()) => return,
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn write_file(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .unwrap_or_else(|e| panic!("cannot create {}: {e}", parent.display()));
    }
    let mut f = std::fs::File::create(path)
        .unwrap_or_else(|e| panic!("cannot create {}: {e}", path.display()));
    f.write_all(bytes)
        .unwrap_or_else(|e| panic!("cannot write {}: {e}", path.display()));
}

/// A small, compact rendering of the engine state for assertion messages.
/// (`Snapshot`'s own `Debug` would dump the entire QR bitmap.)
fn describe(s: &engine::Snapshot) -> String {
    let log: Vec<String> = s
        .log
        .iter()
        .map(|l| format!("[{:?}] {}", l.level, l.text))
        .collect();
    format!(
        "mode={:?} code={:?} address={:?} awaiting_confirm={} confirm={:?} total={} \
         progress={:?} rows={:?} error={:?} log={:?}",
        s.mode,
        s.code,
        s.address,
        s.awaiting_confirm,
        s.confirm_files,
        s.confirm_total,
        s.progress,
        s.rows,
        s.error,
        log
    )
}

/// Poll the engine until `cond` holds, or fail with the state that was seen.
fn wait_until(engine: &Engine, what: &str, mut cond: impl FnMut(&engine::Snapshot) -> bool) {
    let deadline = Instant::now() + WAIT;
    loop {
        let snap = engine.snapshot();
        if cond(&snap) {
            return;
        }
        if Instant::now() >= deadline {
            panic!(
                "timed out after {WAIT:?} waiting for {what}\nstate: {}",
                describe(&snap)
            );
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A port the engine can bind on `0.0.0.0`. There is an inherent race between
/// asking the OS and rebinding it, so `start_receiver` retries.
fn free_port() -> u16 {
    let l = TcpListener::bind(("0.0.0.0", 0)).expect("cannot reserve an ephemeral port");
    let port = l
        .local_addr()
        .expect("ephemeral listener has no address")
        .port();
    drop(l);
    port
}

struct Receiver {
    code: String,
    addr: SocketAddr,
    port: u16,
}

impl Receiver {
    /// What a sender actually dials in these tests: the engine reports its LAN
    /// address (or loopback when it cannot find one), but it always binds
    /// `0.0.0.0`, so loopback is guaranteed to reach the same listener.
    fn dial(&self) -> SocketAddr {
        SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), self.port)
    }
}

fn start_receiver(engine: &Engine, settings: &Settings) -> Receiver {
    for _ in 0..12 {
        let mut s = settings.clone();
        s.port = free_port();
        engine.clear_error();
        engine.start_receive(&s);
        let snap = engine.snapshot();
        if snap.mode == Mode::Receiving {
            let code = snap
                .code
                .clone()
                .expect("receiver started without a pairing code");
            let addr: SocketAddr = snap
                .address
                .clone()
                .expect("receiver started without an address")
                .parse()
                .expect("receiver reported an address that does not parse");
            assert_eq!(
                addr.port(),
                s.port,
                "engine reported port {} but was told to listen on {}",
                addr.port(),
                s.port
            );
            assert_eq!(code.len(), 6, "pairing code is not 6 digits: {code}");
            assert!(
                code.bytes().all(|b| b.is_ascii_digit()),
                "pairing code is not digits: {code}"
            );
            assert!(snap.qr.is_some(), "receiver did not produce a QR code");
            return Receiver {
                code,
                addr,
                port: s.port,
            };
        }
        assert!(
            snap.error.is_some(),
            "start_receive neither listened nor reported why\nstate: {}",
            describe(&snap)
        );
        engine.stop_receive();
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("could not start a receiver: every candidate port was refused");
}

fn stop_receiver(engine: &Engine) {
    engine.stop_receive();
    wait_until(engine, "the receiver to go idle", |s| s.mode == Mode::Idle);
}

/// Poll until a path exists, which is how this file detects that a receiver has
/// accepted a manifest (the receiver pre-creates the partial file).
fn wait_path(path: &Path, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if path.exists() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    path.exists()
}

/// Send `paths` the way the CLI does, on a thread of its own so the test can
/// keep polling the engine.
fn core_send(
    addr: SocketAddr,
    code: &str,
    paths: Vec<PathBuf>,
    streams: usize,
    deadline: Duration,
) -> std::thread::JoinHandle<SendResult> {
    let code = code.to_string();
    std::thread::Builder::new()
        .name("e2e-sender".into())
        .spawn(move || {
            let mut warnings = Vec::new();
            let files = transfer::collect_sources(&paths, false, &mut |w| warnings.push(w))
                .map_err(|e| e.to_string())?;
            assert!(!files.is_empty(), "nothing to send in {paths:?}");
            let total: u64 = files.iter().map(|f| f.size).sum();
            let progress = Progress::new(total, files.len() as u64);
            let mut cfg = SendConfig::new(PairingCode::parse(&code).expect("valid pairing code"));
            cfg.streams = streams;
            cfg.deadline = deadline;
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(transfer::send_to(addr, files, cfg, progress))
                .map_err(|e| e.to_string())
        })
        .expect("cannot spawn the sender thread")
}

/// The plain core receiver, used where the test is not exercising the engine's
/// own receive path (tests 6 and 8).
fn core_receiver(
    out_dir: PathBuf,
    code: &str,
    streams: usize,
    deadline: Duration,
) -> (u16, std::thread::JoinHandle<Result<ReceiveReport, String>>) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("cannot bind a receiver port");
    listener
        .set_nonblocking(true)
        .expect("cannot put the receiver listener in non-blocking mode");
    let port = listener
        .local_addr()
        .expect("listener has no address")
        .port();
    let code = PairingCode::parse(code).expect("valid pairing code");

    let handle = std::thread::Builder::new()
        .name("e2e-core-receiver".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            rt.block_on(async move {
                let listener =
                    tokio::net::TcpListener::from_std(listener).map_err(|e| e.to_string())?;
                let mut cfg = ReceiveConfig::new(code, out_dir);
                cfg.streams = streams;
                cfg.deadline = deadline;
                cfg.auto_accept = true;
                transfer::receive_on(listener, cfg, Progress::new(0, 0), |_| true)
                    .await
                    .map_err(|e| e.to_string())
            })
        })
        .expect("cannot spawn the core receiver thread");

    (port, handle)
}

fn join_send(handle: std::thread::JoinHandle<SendResult>) -> SendResult {
    handle.join().expect("the sender thread panicked")
}

fn join_receiver(
    handle: std::thread::JoinHandle<Result<ReceiveReport, String>>,
) -> Result<ReceiveReport, String> {
    handle.join().expect("the receiver thread panicked")
}

/// Assert two files exist and hold identical bytes.
fn assert_same_bytes(src: &Path, dst: &Path) {
    let want = std::fs::read(src).unwrap_or_else(|e| panic!("cannot read {}: {e}", src.display()));
    let got = std::fs::read(dst).unwrap_or_else(|e| panic!("cannot read {}: {e}", dst.display()));
    assert_eq!(
        got.len(),
        want.len(),
        "size mismatch for {}: {} bytes on disk, {} sent",
        dst.display(),
        got.len(),
        want.len()
    );
    assert!(want == got, "bytes differ for {}", dst.display());
}

fn entries(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot list {}: {e}", dir.display()))
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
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

// ---------------------------------------------------------------------- tests

/// The whole purpose of the application: a sender connects, the receiver asks
/// the human, the human accepts, and the file lands byte for byte.
#[test]
fn full_round_trip_with_confirmation() {
    let tmp = TempDir::new("roundtrip");
    let src = tmp.join("payload.txt");
    let out = tmp.join("out");
    let payload: Vec<u8> = b"the quick brown fox jumps over the lazy dog\n".repeat(64);
    write_file(&src, &payload);

    let settings = base_settings(&out);
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    let sender = core_send(
        receiver.dial(),
        &receiver.code,
        vec![src.clone()],
        2,
        Duration::from_secs(20),
    );

    wait_until(&engine, "the confirmation prompt", |s| s.awaiting_confirm);
    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Receiving,
        "receiver left its receiving mode"
    );
    assert_eq!(
        snap.confirm_files.len(),
        1,
        "wrong number of files in the prompt: {}",
        describe(&snap)
    );
    assert_eq!(
        snap.confirm_files[0],
        FileRow {
            rel_path: "payload.txt".into(),
            size: payload.len() as u64,
            state: RowState::Pending,
        },
        "the prompt does not describe the incoming file"
    );
    assert_eq!(
        snap.confirm_total,
        payload.len() as u64,
        "the prompt's total does not match the file size"
    );

    engine.confirm(true);

    let report = join_send(sender).expect("the sender failed");
    assert_eq!(
        report.bytes_sent,
        payload.len() as u64,
        "sender reported a different byte count than it sent"
    );
    assert_eq!(report.files.len(), 1);

    wait_until(&engine, "the completed transfer to be recorded", |s| {
        !s.rows.is_empty() && s.rows.iter().all(|r| r.state == RowState::Done)
    });

    let landed = out.join("payload.txt");
    assert!(
        landed.is_file(),
        "the file never landed at {}",
        landed.display()
    );
    assert_same_bytes(&src, &landed);

    let snap = engine.snapshot();
    assert_eq!(snap.rows.len(), 1);
    assert_eq!(snap.rows[0].rel_path, "payload.txt");
    assert_eq!(
        snap.rows[0].size,
        payload.len() as u64,
        "the finished row forgot the file's size (it read as 0 B)"
    );
    assert!(
        snap.error.is_none(),
        "a successful transfer left an error: {:?}",
        snap.error
    );
    assert!(
        snap.log.iter().any(|l| l.text.contains("received 1 file")),
        "the receiver never logged the completed transfer: {}",
        describe(&snap)
    );

    stop_receiver(&engine);
    assert_eq!(engine.snapshot().mode, Mode::Idle);
}

/// Declining must be a no-op on disk and a clean failure for the sender.
#[test]
fn declining_writes_nothing() {
    let tmp = TempDir::new("decline");
    let src = tmp.join("refused.bin");
    let out = tmp.join("out");
    write_file(&src, b"this transfer must never be written");

    let settings = base_settings(&out);
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    let sender = core_send(
        receiver.dial(),
        &receiver.code,
        vec![src.clone()],
        2,
        Duration::from_secs(20),
    );

    wait_until(&engine, "the confirmation prompt", |s| s.awaiting_confirm);
    engine.confirm(false);

    let result = join_send(sender);
    let err = result
        .as_ref()
        .err()
        .unwrap_or_else(|| panic!("the sender reported success after a refusal: {result:?}"));
    assert!(
        err.contains("declined") || err.contains("not accepted"),
        "the sender did not report the refusal, it reported: {err}"
    );

    // The prompt itself must be gone, and nothing may have been created.
    wait_until(&engine, "the refusal to be recorded", |s| {
        !s.awaiting_confirm
            && s.log
                .iter()
                .any(|l| l.text.contains("declined by the user"))
    });
    assert!(
        entries(&out).is_empty(),
        "a declined transfer left files behind: {:?}",
        entries(&out)
    );
    assert!(
        !out.join("refused.bin").exists(),
        "the declined file exists at {}",
        out.join("refused.bin").display()
    );

    // A receiver that gives up after a refusal is useless; it must still serve.
    assert_eq!(
        engine.snapshot().mode,
        Mode::Receiving,
        "the receiver stopped listening after a refusal"
    );
    stop_receiver(&engine);
}

/// A wrong pairing code must fail the transfer, not the receiver.
#[test]
fn wrong_pairing_code_does_not_kill_the_receiver() {
    let tmp = TempDir::new("wrongcode");
    let src = tmp.join("after-bad-code.txt");
    let out = tmp.join("out");
    let payload = b"the code is checked before any byte is written\n".repeat(16);
    write_file(&src, &payload);

    let settings = base_settings(&out);
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    let wrong = if receiver.code != "123456" {
        "123456"
    } else {
        "654321"
    };
    let bad = join_send(core_send(
        receiver.dial(),
        wrong,
        vec![src.clone()],
        2,
        Duration::from_secs(20),
    ));
    assert!(
        bad.is_err(),
        "a sender with the wrong pairing code was accepted: {bad:?}"
    );
    assert!(
        entries(&out).is_empty(),
        "a rejected sender still wrote to the destination: {:?}",
        entries(&out)
    );

    // The receiver must still be listening, with the same code and address.
    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Receiving,
        "the receiver died on a bad pairing: {}",
        describe(&snap)
    );
    assert_eq!(snap.code.as_deref(), Some(receiver.code.as_str()));
    assert_eq!(
        snap.address.as_deref(),
        Some(receiver.addr.to_string().as_str())
    );

    // And a correct sender must still get through, prompt and all.
    let good = core_send(
        receiver.dial(),
        &receiver.code,
        vec![src.clone()],
        2,
        Duration::from_secs(20),
    );
    wait_until(&engine, "the second confirmation prompt", |s| {
        s.awaiting_confirm
    });
    engine.confirm(true);
    join_send(good).expect("the correctly paired sender failed");
    wait_until(&engine, "the second transfer to finish", |s| {
        !s.rows.is_empty() && s.rows.iter().all(|r| r.state == RowState::Done)
    });
    assert_same_bytes(&src, &out.join("after-bad-code.txt"));

    stop_receiver(&engine);
}

/// The receiver is a service: a second transfer on the same receiver, same
/// code, must land too.
#[test]
fn two_transfers_in_a_row_on_one_receiver() {
    let tmp = TempDir::new("twice");
    let first = tmp.join("first.txt");
    let second = tmp.join("second.txt");
    let out = tmp.join("out");
    let first_bytes = b"first transfer\n".repeat(32);
    let second_bytes = b"second transfer, same receiver and code\n".repeat(32);
    write_file(&first, &first_bytes);
    write_file(&second, &second_bytes);

    let settings = base_settings(&out);
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    for (src, payload) in [(&first, &first_bytes), (&second, &second_bytes)] {
        let sender = core_send(
            receiver.dial(),
            &receiver.code,
            vec![src.clone()],
            2,
            Duration::from_secs(20),
        );
        wait_until(&engine, "the next confirmation prompt", |s| {
            s.awaiting_confirm
        });
        assert_eq!(engine.snapshot().confirm_total, payload.len() as u64);
        engine.confirm(true);
        join_send(sender).unwrap_or_else(|e| panic!("transfer of {} failed: {e}", src.display()));
        wait_until(&engine, "the transfer to finish", |s| {
            !s.rows.is_empty() && s.rows.iter().all(|r| r.state == RowState::Done)
        });
        assert_same_bytes(src, &out.join(src.file_name().unwrap()));
    }

    assert_eq!(
        entries(&out),
        vec!["first.txt".to_string(), "second.txt".to_string()],
        "the destination does not hold exactly the two transfers"
    );

    stop_receiver(&engine);
}

/// Names that break naive path handling: non-ASCII, spaces, symbols, an empty
/// file, and three levels of nesting.
#[test]
fn unicode_and_awkward_names_survive_byte_for_byte() {
    let tmp = TempDir::new("names");
    let src = tmp.join("src");
    let out = tmp.join("out");

    let unicode_name = "گزارش-نهایی.txt";
    let symbol_name = "with spaces & !@#.dat";
    let empty_name = "empty.bin";
    let deep_name = "nest/a/b/deep.txt";

    let unicode_bytes = "گزارش نهایی — پایان\n".repeat(12).into_bytes();
    let symbol_bytes: Vec<u8> = (0..=255u8).cycle().take(3000).collect();
    let deep_bytes = b"three levels down\n".repeat(7);

    write_file(&src.join(unicode_name), &unicode_bytes);
    write_file(&src.join(symbol_name), &symbol_bytes);
    write_file(&src.join(empty_name), b"");
    write_file(&src.join(deep_name), &deep_bytes);

    let settings = base_settings(&out);
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    let sender = core_send(
        receiver.dial(),
        &receiver.code,
        vec![src.clone()],
        2,
        Duration::from_secs(20),
    );

    wait_until(&engine, "the confirmation prompt", |s| s.awaiting_confirm);
    let snap = engine.snapshot();
    let mut expected: Vec<FileRow> = vec![
        FileRow {
            rel_path: format!("src/{unicode_name}"),
            size: unicode_bytes.len() as u64,
            state: RowState::Pending,
        },
        FileRow {
            rel_path: format!("src/{symbol_name}"),
            size: symbol_bytes.len() as u64,
            state: RowState::Pending,
        },
        FileRow {
            rel_path: format!("src/{empty_name}"),
            size: 0,
            state: RowState::Pending,
        },
        FileRow {
            rel_path: format!("src/{deep_name}"),
            size: deep_bytes.len() as u64,
            state: RowState::Pending,
        },
    ];
    // The sender publishes its manifest sorted by relative path; compare in
    // that order rather than in the order the files were written above.
    expected.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let mut got = snap.confirm_files.clone();
    got.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    assert_eq!(
        got,
        expected,
        "the prompt mangled the incoming paths\nstate: {}",
        describe(&snap)
    );
    assert_eq!(
        snap.confirm_total,
        (unicode_bytes.len() + symbol_bytes.len() + deep_bytes.len()) as u64,
        "the prompt's total is wrong"
    );

    engine.confirm(true);
    join_send(sender).expect("the sender failed");
    wait_until(&engine, "the transfer to finish", |s| {
        !s.rows.is_empty() && s.rows.iter().all(|r| r.state == RowState::Done)
    });

    assert_same_bytes(&src.join(unicode_name), &out.join("src").join(unicode_name));
    assert_same_bytes(&src.join(symbol_name), &out.join("src").join(symbol_name));
    assert_same_bytes(&src.join(empty_name), &out.join("src").join(empty_name));
    assert_same_bytes(&src.join(deep_name), &out.join("src").join(deep_name));
    assert_eq!(
        std::fs::metadata(out.join("src").join(empty_name))
            .unwrap()
            .len(),
        0,
        "the 0-byte file did not land as an empty file"
    );

    stop_receiver(&engine);
}

/// The sending half of the engine, against a plain core receiver.
#[test]
fn engine_send_reaches_a_core_receiver() {
    let tmp = TempDir::new("send");
    let src = tmp.join("outgoing.bin");
    let out = tmp.join("out");
    let payload: Vec<u8> = (0..=255u8).cycle().take(96 * 1024 + 17).collect();
    write_file(&src, &payload);
    std::fs::create_dir_all(&out).unwrap();

    let code = "314159";
    let (port, receiver) = core_receiver(out.clone(), code, 2, Duration::from_secs(30));

    let mut settings = base_settings(&out);
    settings.auto_accept = true;

    let engine = Engine::new();
    engine.send(
        vec![src.to_string_lossy().to_string()],
        Some(format!("127.0.0.1:{port}")),
        code.to_string(),
        &settings,
    );

    wait_until(&engine, "the send to complete", |s| {
        !s.rows.is_empty()
            && s.rows.iter().all(|r| r.state == RowState::Done)
            && s.mode == Mode::Idle
    });

    let snap = engine.snapshot();
    assert!(
        snap.error.is_none(),
        "the send reported an error: {:?}",
        snap.error
    );
    assert_eq!(
        snap.rows[0].size,
        payload.len() as u64,
        "the finished row forgot the file's size (it read as 0 B)"
    );
    let progress = snap.progress.expect("no progress was ever published");
    assert_eq!(progress.bytes_total, payload.len() as u64);
    assert_eq!(progress.bytes_done, payload.len() as u64);
    assert_eq!(progress.files_done, 1);
    assert_eq!(progress.files_total, 1);
    assert!(
        snap.log.iter().any(|l| l.text.contains("sent 1 file")),
        "the engine never logged the completed send: {}",
        describe(&snap)
    );

    let report = join_receiver(receiver).expect("the core receiver failed");
    assert_eq!(report.bytes_received, payload.len() as u64);
    assert_eq!(report.files.len(), 1);
    assert_same_bytes(&src, &out.join("outgoing.bin"));
}

/// A port that is already taken must be reported, and must not be reported as
/// "listening".
#[test]
fn port_already_in_use_is_reported_not_claimed() {
    let tmp = TempDir::new("portbusy");
    let out = tmp.join("out");

    // Hold the wildcard address the engine itself would bind.
    let holder = TcpListener::bind(("0.0.0.0", 0)).expect("cannot hold a port");
    let port = holder.local_addr().unwrap().port();

    let mut settings = base_settings(&out);
    settings.port = port;

    let engine = Engine::new();
    engine.start_receive(&settings);

    let snap = engine.snapshot();
    assert_ne!(
        snap.mode,
        Mode::Receiving,
        "the engine claims to be listening on a port it does not own\nstate: {}",
        describe(&snap)
    );
    assert!(
        snap.code.is_none(),
        "a failed start still handed out a pairing code"
    );
    assert!(
        snap.address.is_none(),
        "a failed start still advertised an address"
    );
    assert!(snap.qr.is_none(), "a failed start still produced a QR code");
    let err = snap
        .error
        .clone()
        .unwrap_or_else(|| panic!("a port clash produced no error\nstate: {}", describe(&snap)));
    assert!(
        err.contains(&port.to_string()),
        "the error does not name the busy port {port}: {err}"
    );

    // It must not have left a half-bound socket behind: with the port released,
    // the very same settings must now start a working receiver.
    drop(holder);
    engine.clear_error();
    engine.start_receive(&settings);
    wait_until(
        &engine,
        "the receiver to start once the port is free",
        |s| s.mode == Mode::Receiving && s.code.is_some(),
    );
    stop_receiver(&engine);
}

/// Cancelling a send must abort it and leave no complete file behind.
#[test]
fn cancelling_a_send_returns_to_idle_and_leaves_no_complete_file() {
    let tmp = TempDir::new("cancel");
    let src = tmp.join("big.bin");
    let out = tmp.join("out");
    std::fs::create_dir_all(&out).unwrap();

    // A sparse 256 MiB file: the bytes are zeros, so this costs no disk space to
    // create, and no time to write.
    let size: u64 = 256 * 1024 * 1024;
    {
        let f = std::fs::File::create(&src).expect("cannot create the large test file");
        f.set_len(size).expect("cannot size the large test file");
    }

    let code = "271828";
    let (port, receiver) = core_receiver(out.clone(), code, 2, Duration::from_secs(30));

    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    settings.streams = 2;

    let engine = Engine::new();
    engine.send(
        vec![src.to_string_lossy().to_string()],
        Some(format!("127.0.0.1:{port}")),
        code.to_string(),
        &settings,
    );

    let started = Instant::now();
    // Wait for the receiver to pre-create the partial file: that is the moment
    // the data phase has begun, and it does not depend on how fast the machine
    // is or how often the engine publishes progress. Waiting for a *partial*
    // progress sample made this test flaky: on a fast run the whole transfer
    // finished before the first 300 ms publication, so there was nothing left
    // to cancel.
    let partial = out.join("big.bin.mwridrop-partial");
    let observe_deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if partial.exists() {
            break;
        }
        let snap = engine.snapshot();
        if snap.mode == Mode::Idle
            && !snap.rows.is_empty()
            && snap.rows.iter().all(|r| r.state == RowState::Done)
        {
            panic!(
                "the send completed before the data phase was observable, so there \
                 was nothing left to cancel\nstate: {}",
                describe(&snap)
            );
        }
        if Instant::now() >= observe_deadline {
            panic!(
                "timed out after 30s waiting for the data phase\nstate: {}",
                describe(&snap)
            );
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    engine.cancel_send();
    assert_eq!(
        engine.snapshot().mode,
        Mode::Idle,
        "cancel_send did not return to idle"
    );

    wait_until(&engine, "the cancellation to settle", |s| {
        s.mode == Mode::Idle
    });
    // Let the core receiver notice the dropped data connections and stop
    // writing before the destination is inspected.
    let allow = Instant::now() + Duration::from_secs(10);
    while Instant::now() < allow && !receiver.is_finished() {
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = receiver.join();

    // The sender really did reach the receiver's data phase: the destination
    // holds the in-progress file the receiver pre-allocates for a transfer in
    // flight. (A transfer that never started would leave nothing at all.)
    assert!(
        out.join("big.bin.mwridrop-partial").exists(),
        "the cancelled transfer never touched the destination, so this test cannot prove \
         anything about the destination: {:?}",
        entries(&out)
    );
    let landed = out.join("big.bin");
    assert!(
        !landed.exists(),
        "a cancelled transfer still produced a complete file at {} ({:?} after {:?})",
        landed.display(),
        std::fs::metadata(&landed).map(|m| m.len()),
        started.elapsed()
    );
    let snap = engine.snapshot();
    assert!(
        snap.error.is_none(),
        "cancelling reported an error: {:?}",
        snap.error
    );
    assert_eq!(snap.mode, Mode::Idle);
}

/// `stop_receive()` during an *active* transfer must stop it. The engine races
/// the transfer against a stop signal and drops the future, which closes the
/// control connection. Whatever the core's writer task does afterwards cannot
/// complete a *verified* transfer: the sender is already gone and the staging
/// file never gets its final name.
#[test]
fn stop_receive_mid_transfer_stops_the_writes() {
    let tmp = TempDir::new("stopmid");
    let src = tmp.join("big.bin");
    let out = tmp.join("out");
    std::fs::create_dir_all(&out).expect("cannot create the destination");
    // 256 MiB is far more than can land while the stop is being acted on.
    let size: u64 = 256 * 1024 * 1024;
    {
        let f = std::fs::File::create(&src).expect("cannot create the large test file");
        f.set_len(size).expect("cannot size the large test file");
    }

    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    settings.streams = 2;
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);

    let sender = core_send(
        receiver.dial(),
        &receiver.code,
        vec![src.clone()],
        2,
        Duration::from_secs(120),
    );

    // The receiver pre-creates the partial file as soon as it accepts the
    // manifest, so this is the moment the data phase begins. Hashing 256 MiB
    // before the sender can even open the connection takes a while on this
    // disk, hence the generous budget.
    assert!(
        wait_path(
            &out.join("big.bin.mwridrop-partial"),
            Duration::from_secs(90)
        ),
        "the transfer never reached the data phase: {:?}",
        entries(&out)
    );

    engine.stop_receive();
    assert_eq!(engine.snapshot().mode, Mode::Idle);

    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline && !out.join("big.bin").exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = sender.join();

    assert!(
        !out.join("big.bin").exists(),
        "a transfer kept running after stop_receive() and delivered a complete file"
    );
}

/// A receiver that keeps the port for a moment after "Stop" makes the app's own
/// Stop-then-Start flow fail with "port already in use" while the UI sits on a
/// perfectly good port. Stop must mean the port is free.
#[test]
fn stop_then_start_on_the_same_port_works() {
    let tmp = TempDir::new("restart");
    let out = tmp.join("out");
    let settings = base_settings(&out);
    let engine = Engine::new();

    let first = start_receiver(&engine, &settings);
    let port = first.port;

    engine.stop_receive();
    assert_eq!(
        engine.snapshot().mode,
        Mode::Idle,
        "stop_receive did not go idle"
    );

    let mut again = settings.clone();
    again.port = port;
    engine.start_receive(&again);

    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Receiving,
        "start_receive right after stop_receive failed on the same port\nstate: {}",
        describe(&snap)
    );
    assert!(snap.code.is_some());
    stop_receiver(&engine);
}

/// Settings that survive a trip through the settings file are clamped to what
/// the engine can actually honour.
#[test]
fn settings_round_trip_and_clamping() {
    let tmp = TempDir::new("settings");

    // The settings file lives under the platform's config root. Point every
    // root at this test's own directory so the user's real configuration is
    // never touched, and then ask the engine where it actually put the file
    // rather than assuming Windows. Only this test reads or writes that path,
    // so the swap cannot race with the others.
    let previous_local = std::env::var_os("LOCALAPPDATA");
    let previous_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let previous_home = std::env::var_os("HOME");
    std::env::set_var("LOCALAPPDATA", tmp.path());
    std::env::set_var("XDG_CONFIG_HOME", tmp.path());
    std::env::set_var("HOME", tmp.path());

    let extreme = Settings {
        out_dir: "   ".into(),
        port: 80,
        streams: 999,
        transport: "sctp".into(),
        auto_accept: true,
        follow_symlinks: true,
        lang: "klingon".into(),
        theme: "neon".into(),
    };
    engine::save_settings(&extreme);

    let path = engine::settings_path();
    assert!(
        path.starts_with(tmp.path()),
        "the settings path escaped the test directory: {}",
        path.display()
    );
    assert!(
        path.is_file(),
        "save_settings did not write {}",
        path.display()
    );
    let raw = std::fs::read_to_string(&path).expect("cannot read the settings file");
    assert!(
        raw.contains("999") && raw.contains("sctp") && raw.contains("neon"),
        "the settings file did not keep the values it was given: {raw}"
    );
    assert!(
        !path.with_extension("json.tmp").exists(),
        "the temporary settings file was left behind"
    );

    let loaded = engine::load_settings();
    assert_eq!(
        loaded.port,
        mwri_drop_core::DEFAULT_PORT,
        "an out-of-range port was not clamped"
    );
    assert_eq!(
        loaded.streams, 16,
        "streams were not clamped to the maximum"
    );
    assert_eq!(
        loaded.transport, "tcp",
        "an unknown transport was not clamped"
    );
    assert_eq!(loaded.lang, "fa", "an unknown language was not clamped");
    assert_eq!(loaded.theme, "dark", "an unknown theme was not clamped");
    assert!(
        !loaded.out_dir.trim().is_empty(),
        "an empty out_dir was not replaced"
    );
    assert!(
        loaded.out_dir.ends_with("Downloads"),
        "an empty out_dir did not fall back to Downloads: {loaded:?}"
    );
    // Values that are valid must come back exactly as they went in.
    assert!(loaded.auto_accept, "auto_accept was lost in the round trip");
    assert!(
        loaded.follow_symlinks,
        "follow_symlinks was lost in the round trip"
    );

    // And a missing file (first run) must not be an error.
    std::fs::remove_file(&path).expect("cannot remove the settings file");
    let fresh = engine::load_settings();
    assert_eq!(fresh.port, mwri_drop_core::DEFAULT_PORT);
    assert_eq!(fresh.streams, 4);
    assert_eq!(fresh.transport, "tcp");

    for (key, previous) in [
        ("LOCALAPPDATA", previous_local),
        ("XDG_CONFIG_HOME", previous_xdg),
        ("HOME", previous_home),
    ] {
        match previous {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
}

/// Starting a send while the receiver is listening would overwrite the mode
/// the whole window is driven by: the receive screen would go back to its idle
/// card and hide the code and the Stop button of a receiver that is still
/// listening. The engine refuses instead of corrupting its own state.
#[test]
fn sending_while_receiving_is_refused_and_the_receiver_survives() {
    let tmp = TempDir::new("mutexsend");
    let src = tmp.join("payload.txt");
    let out = tmp.join("out");
    write_file(&src, b"must not be sent");
    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    let engine = Engine::new();
    let receiver = start_receiver(&engine, &settings);
    let code_before = receiver.code.clone();
    let addr_before = engine.snapshot().address.clone();

    engine.send(
        vec![src.to_string_lossy().to_string()],
        Some("127.0.0.1:9".into()),
        "123456".into(),
        &settings,
    );

    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Receiving,
        "a refused send changed the mode\nstate: {}",
        describe(&snap)
    );
    let err = snap.error.clone().unwrap_or_default();
    assert!(
        err.contains("receiver"),
        "the refusal does not say why: {err:?}"
    );
    assert_eq!(
        snap.code.as_deref(),
        Some(code_before.as_str()),
        "the receiver lost its pairing code"
    );
    assert_eq!(snap.address, addr_before, "the receiver lost its address");
    assert!(
        snap.log
            .iter()
            .any(|l| l.text.contains("cannot send while receiving")),
        "the refusal was not logged"
    );

    stop_receiver(&engine);
}

/// The mirror: starting a receiver while a send is in flight.
#[test]
fn receiving_while_sending_is_refused() {
    let tmp = TempDir::new("mutexrecv");
    let out = tmp.join("out");
    std::fs::create_dir_all(&out).expect("out");
    let src = tmp.join("big.bin");
    {
        let f = std::fs::File::create(&src).expect("big file");
        f.set_len(64 * 1024 * 1024).expect("size big file");
    }
    let code = "271828";
    let (port, receiver) = core_receiver(out.clone(), code, 2, Duration::from_secs(30));
    let mut settings = base_settings(&out);
    settings.auto_accept = true;
    let engine = Engine::new();
    engine.send(
        vec![src.to_string_lossy().to_string()],
        Some(format!("127.0.0.1:{port}")),
        code.to_string(),
        &settings,
    );
    let snap = engine.snapshot();
    assert_eq!(
        snap.mode,
        Mode::Sending,
        "send did not start: {:?}",
        snap.error
    );

    let mut recv_settings = settings.clone();
    recv_settings.port = free_port();
    engine.start_receive(&recv_settings);

    let snap = engine.snapshot();
    assert!(
        snap.code.is_none(),
        "a receiver started during a send and handed out a pairing code"
    );
    assert!(
        snap.address.is_none(),
        "a receiver started during a send and advertised an address"
    );
    let err = snap.error.clone().unwrap_or_default();
    assert!(
        err.contains("send is in progress"),
        "the refusal does not say why: {err:?}"
    );

    // Let the send complete rather than cancelling it: the core receiver has
    // no way to be stopped from outside, so if the send never connects it would
    // wait for a connection forever and the join below would hang. Completing
    // also proves the refused receive did not disturb the transfer.
    wait_until(&engine, "the send to finish", |s| {
        s.mode == Mode::Idle
            && !s.rows.is_empty()
            && s.rows.iter().all(|r| r.state == RowState::Done)
    });
    assert_eq!(
        engine.snapshot().error,
        None,
        "the send was disturbed by the refused receive"
    );
    let report = join_receiver(receiver).expect("the core receiver failed");
    assert_eq!(report.bytes_received, 64 * 1024 * 1024);
}
