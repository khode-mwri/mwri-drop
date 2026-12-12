//! Cross-process interop: two real `mwri-drop` processes, one receiver and one
//! sender, over real sockets.
//!
//! This is deliberately *not* the in-process loopback test. Two processes
//! exercise things a single process cannot: the CLI argument parsing, the
//! `--json` protocol used by tooling, process startup and teardown, and the
//! discovery/pairing handshake across a real boundary.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};

const BIN: &str = env!("CARGO_BIN_EXE_mwri-drop");

fn sha256_file(p: &Path) -> String {
    let bytes = std::fs::read(p).expect("read file for hashing");
    hex::encode(Sha256::digest(&bytes))
}

struct Receiver {
    child: std::process::Child,
    code: String,
    stdout: BufReader<std::process::ChildStdout>,
}

impl Receiver {
    /// Start `mwri-drop receive --json` and wait for its `ready` line.
    fn start(out_dir: &Path, port: u16) -> Self {
        let mut child = Command::new(BIN)
            .args([
                "receive",
                "--out",
                out_dir.to_str().unwrap(),
                "--yes",
                "--json",
                "--port",
                &port.to_string(),
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn receiver");

        let stdout = BufReader::new(child.stdout.take().expect("stdout"));

        // The README documents this JSON shape, so the test also pins the
        // machine-readable contract tools rely on.
        let mut reader = stdout;
        let mut line = String::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        let mut ready: Option<String> = None;
        while Instant::now() < deadline {
            line.clear();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                break;
            }
            if line.contains("\"event\":\"ready\"") {
                ready = Some(line.clone());
                break;
            }
        }
        let ready = ready.expect("receiver never printed its ready event");

        let code = extract(&ready, "code=", |s| s.chars().take(6).collect::<String>())
            .expect("pairing code in ready event");

        Self {
            child,
            code,
            stdout: reader,
        }
    }

    fn wait_ready_to_send(&mut self) {
        // Give the listener a moment to be accepting before the sender races it.
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// Pull a bare value out of the ready JSON line without a JSON dependency.
fn extract<F: Fn(&str) -> String>(line: &str, marker: &str, f: F) -> Option<String> {
    let idx = line.find(marker)?;
    let rest = &line[idx + marker.len()..];
    Some(f(rest))
}

#[test]
fn two_processes_transfer_a_file_byte_perfectly() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();

    let payload: Vec<u8> = (0..3 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
    let src_file = src_dir.path().join("cross-process.bin");
    std::fs::write(&src_file, &payload).unwrap();

    let port = 47951u16;
    let mut receiver = Receiver::start(dst_dir.path(), port);
    receiver.wait_ready_to_send();

    let sender = Command::new(BIN)
        .args([
            "send",
            src_file.to_str().unwrap(),
            "--to",
            &format!("127.0.0.1:{port}"),
            "--code",
            &receiver.code,
            "--json",
            "--streams",
            "2",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run sender");

    let stdout = String::from_utf8_lossy(&sender.stdout);
    let stderr = String::from_utf8_lossy(&sender.stderr);

    assert!(
        sender.status.success(),
        "sender failed\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("\"event\":\"complete\""),
        "sender did not emit a completion event: {stdout}"
    );

    // Drain the receiver's completion event.
    let mut done = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    while Instant::now() < deadline {
        done.clear();
        if receiver.stdout.read_line(&mut done).unwrap_or(0) == 0 {
            break;
        }
        if done.contains("\"event\":\"complete\"") {
            break;
        }
    }
    assert!(
        done.contains("\"event\":\"complete\""),
        "receiver did not report completion: {done}"
    );

    let received = dst_dir.path().join("cross-process.bin");
    assert!(
        received.exists(),
        "file did not arrive at {}",
        received.display()
    );
    assert_eq!(
        sha256_file(&src_file),
        sha256_file(&received),
        "cross-process transfer corrupted the file"
    );

    let _ = receiver.child.kill();
    let _ = receiver.child.wait();
}

#[test]
fn sender_with_wrong_code_fails_and_writes_nothing() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();
    let src_file = src_dir.path().join("secret.bin");
    std::fs::write(&src_file, b"do not leak me").unwrap();

    let port = 47952u16;
    let mut receiver = Receiver::start(dst_dir.path(), port);
    receiver.wait_ready_to_send();

    let sender = Command::new(BIN)
        .args([
            "send",
            src_file.to_str().unwrap(),
            "--to",
            &format!("127.0.0.1:{port}"),
            "--code",
            "000000",
            "--json",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run sender");

    assert!(
        !sender.status.success(),
        "a wrong pairing code must not exit successfully"
    );

    // Nothing may have been written.
    let entries: Vec<PathBuf> = std::fs::read_dir(dst_dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .collect();
    assert!(
        entries.is_empty(),
        "wrong code left files behind: {entries:?}"
    );

    let _ = receiver.child.kill();
    let _ = receiver.child.wait();
}
