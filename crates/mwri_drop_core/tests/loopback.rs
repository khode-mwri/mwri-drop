//! End-to-end loopback tests: a real sender, a real receiver, real sockets,
//! and a SHA-256 manifest computed independently of the tool.
//!
//! Anything these tests assert is verified by automation; the things that
//! need two physical machines are in `docs/MANUAL_TEST.md` instead.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;

use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::hash::Digest;
use mwri_drop_core::transfer::{self, Progress, ReceiveConfig, SendConfig, Transport};

/// Compute `<relative path> -> sha256 hex` for every regular file under `root`.
///
/// Deliberately independent of the tool: plain std + sha2, no BLAKE3, no
/// manifest reading. If the tool corrupts a byte, this disagrees.
fn sha256_tree(root: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in rd.flatten() {
            let p = entry.path();
            let md = entry.metadata().expect("metadata");
            if md.is_dir() {
                stack.push(p);
            } else if md.is_file() {
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let mut f = std::fs::File::open(&p).expect("open");
                let mut h = Sha256::new();
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    let n = f.read(&mut buf).expect("read");
                    if n == 0 {
                        break;
                    }
                    h.update(&buf[..n]);
                }
                out.insert(rel, hex::encode(h.finalize()));
            }
        }
    }
    out
}

struct Harness {
    /// Directory holding the sender's sources.
    src: tempfile::TempDir,
    /// Directory the receiver writes into.
    dst: tempfile::TempDir,
}

impl Harness {
    fn new() -> Self {
        Self {
            src: tempfile::tempdir().unwrap(),
            dst: tempfile::tempdir().unwrap(),
        }
    }

    fn write(&self, rel: &str, contents: &[u8]) -> PathBuf {
        let p = self.src.path().join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, contents).unwrap();
        p
    }

    fn sources(&self, follow: bool) -> Vec<transfer::SourceFile> {
        // Send each top-level entry, exactly like `mwri-drop send *`. Passing
        // the temp directory itself would (correctly) nest everything under a
        // `.tmpXXXX` folder named after it.
        let mut roots: Vec<PathBuf> = std::fs::read_dir(self.src.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        roots.sort();

        let mut warns = Vec::new();
        transfer::collect_sources(&roots, follow, &mut |w| warns.push(w)).unwrap()
    }
}

/// Run one complete transfer in-process. `interrupt` is the fault-injection
/// hook: `Some(n)` kills the sender after n acknowledged bytes.
async fn run_transfer(
    h: &Harness,
    streams: usize,
    interrupt: Option<u64>,
    auto_accept: bool,
    expect_fail: bool,
) -> (
    Option<transfer::SendReport>,
    Option<transfer::ReceiveReport>,
) {
    let code = PairingCode::parse("123456").unwrap();

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let files = h.sources(false);
    let total: u64 = files.iter().map(|f| f.size).sum();

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: h.dst.path().to_path_buf(),
        streams,
        deadline: Duration::from_secs(30),
        auto_accept,
        device_name: "receiver-test".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let rprogress = Progress::new(total, files.len() as u64);
    let recv =
        tokio::spawn(
            async move { transfer::receive_on(listener, rcfg, rprogress, |_m| true).await },
        );

    let scfg = SendConfig {
        code,
        streams,
        deadline: Duration::from_secs(30),
        device_name: "sender-test".into(),
        interrupt_after_bytes: interrupt,
        corrupt_chunk_once: None,
    };
    let sprogress = Progress::new(total, files.len() as u64);
    let send_res = transfer::send_to(addr, files, scfg, sprogress).await;

    let recv_res = tokio::time::timeout(Duration::from_secs(60), recv)
        .await
        .expect("receiver hung")
        .expect("receiver panicked");

    if expect_fail {
        (send_res.ok(), recv_res.ok())
    } else {
        // Surface the actual error text rather than an opaque unwrap panic.
        let s = send_res.unwrap_or_else(|e| panic!("send failed: {e}"));
        let r = recv_res.unwrap_or_else(|e| panic!("receive failed: {e}"));
        (Some(s), Some(r))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn roundtrip_file_suite() {
    let h = Harness::new();

    // The suite the spec calls out: empty, unicode, spaces and symbols,
    // a deep tree, and a multi-chunk file.
    h.write("empty.bin", b"");
    h.write("سلام-فایل-تست.txt", "محتوای فارسی\n".as_bytes());
    h.write("with spaces & symbols !@#.dat", b"symbols");
    h.write("nested/a/b/c/deep.bin", &vec![0xABu8; 5000]);
    h.write(
        "multi-chunk.bin",
        &(0..9 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );
    for i in 0..25 {
        h.write(
            &format!("many/small-{i:02}.txt"),
            format!("file {i}").as_bytes(),
        );
    }

    let (send, recv) = run_transfer(&h, 4, None, true, false).await;
    let send = send.expect("send report");
    let recv = recv.expect("receive report");

    assert_eq!(send.files.len(), recv.files.len());
    assert!(recv.bytes_received > 9 * 1024 * 1024);

    // The core assertion: the receiver's tree hashes identically to the
    // sender's tree, computed with SHA-256 and no knowledge of the protocol.
    let src = sha256_tree(h.src.path());
    let dst = sha256_tree(h.dst.path());
    assert_eq!(
        src, dst,
        "received tree does not match source tree byte for byte"
    );

    // No partial files or sidecars may survive a successful transfer.
    let leftovers: Vec<_> = walk_files(h.dst.path())
        .into_iter()
        .filter(|p| {
            let s = p.to_string_lossy();
            s.ends_with(".mwridrop-partial") || s.ends_with(".mwridrop-manifest.json")
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover sidecars: {leftovers:?}");
}

fn walk_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            let Ok(md) = e.metadata() else { continue };
            if md.is_dir() {
                stack.push(p);
            } else if md.is_file() {
                out.push(p);
            }
        }
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn single_stream_transfer_works() {
    let h = Harness::new();
    h.write("a.bin", &vec![1u8; 1024 * 1024]);
    h.write("b.bin", &[2u8; 100]);

    let (send, _recv) = run_transfer(&h, 1, None, true, false).await;
    assert!(send.is_some());
    assert_eq!(sha256_tree(h.src.path()), sha256_tree(h.dst.path()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn eight_streams_work() {
    let h = Harness::new();
    h.write(
        "big.bin",
        &(0..12 * 1024 * 1024)
            .map(|i| (i % 97) as u8)
            .collect::<Vec<_>>(),
    );

    let (send, _) = run_transfer(&h, 8, None, true, false).await;
    assert!(send.is_some());
    assert_eq!(sha256_tree(h.src.path()), sha256_tree(h.dst.path()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_pairing_code_is_rejected_and_nothing_is_written() {
    let h = Harness::new();
    h.write("secret.bin", b"data");

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let files = h.sources(false);

    let rcfg = ReceiveConfig {
        code: PairingCode::parse("111111").unwrap(),
        out_dir: h.dst.path().to_path_buf(),
        streams: 2,
        deadline: Duration::from_secs(10),
        auto_accept: true,
        device_name: "r".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let progress = Progress::new(1, 1);
    let recv =
        tokio::spawn(async move { transfer::receive_on(listener, rcfg, progress, |_| true).await });

    let scfg = SendConfig {
        code: PairingCode::parse("222222").unwrap(),
        streams: 2,
        deadline: Duration::from_secs(10),
        device_name: "s".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };
    let send = transfer::send_to(addr, files, scfg, Progress::new(1, 1)).await;

    assert!(send.is_err(), "sender must fail with a wrong code");
    let _ = recv.await;
    assert!(
        walk_files(h.dst.path()).is_empty(),
        "nothing may be written when pairing fails"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declined_transfer_writes_nothing() {
    let h = Harness::new();
    h.write("a.bin", b"payload");

    let code = PairingCode::parse("654321").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let files = h.sources(false);

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: h.dst.path().to_path_buf(),
        streams: 2,
        deadline: Duration::from_secs(10),
        auto_accept: false,
        device_name: "r".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_m| false).await
    });

    let scfg = SendConfig {
        code,
        streams: 2,
        deadline: Duration::from_secs(10),
        device_name: "s".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };
    let send = transfer::send_to(addr, files, scfg, Progress::new(1, 1)).await;

    assert!(send.is_err(), "declined transfer must not report success");
    let _ = recv.await;
    assert!(walk_files(h.dst.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_after_interruption_sends_only_missing_chunks() {
    let h = Harness::new();
    // 16 MiB = four 4 MiB chunks, so an interruption at ~5 MiB leaves work.
    let payload: Vec<u8> = (0..16 * 1024 * 1024).map(|i| (i % 253) as u8).collect();
    h.write("big.bin", &payload);

    let total = payload.len() as u64;

    // First attempt: killed after 5 MiB acknowledged.
    let (send1, _recv1) = run_transfer(&h, 1, Some(5 * 1024 * 1024), true, true).await;
    assert!(send1.is_none(), "first attempt must not report success");

    // Some chunks must have landed, and a manifest must exist.
    let partials = walk_files(h.dst.path());
    assert!(
        partials
            .iter()
            .any(|p| p.to_string_lossy().ends_with(".mwridrop-partial")),
        "expected a .mwridrop-partial after interruption, got {partials:?}"
    );
    assert!(
        partials
            .iter()
            .any(|p| p.to_string_lossy().ends_with(".mwridrop-manifest.json")),
        "expected a resumable manifest after interruption"
    );

    // Second attempt: no interruption. Must complete, and must not resend
    // the chunks the manifest already vouches for.
    let (send2, recv2) = run_transfer(&h, 1, None, true, false).await;
    let send2 = send2.expect("resume must succeed");
    let recv2 = recv2.expect("receiver must succeed");

    assert_eq!(
        sha256_tree(h.src.path()),
        sha256_tree(h.dst.path()),
        "resumed transfer produced a different tree"
    );
    assert!(
        send2.bytes_sent < total,
        "resume should have skipped verified chunks: sent {} of {}",
        send2.bytes_sent,
        total
    );
    // Sender and receiver must agree exactly on how much moved in this run.
    assert_eq!(
        send2.bytes_sent, recv2.bytes_received,
        "sender and receiver disagree on bytes moved during the resumed run"
    );
    // At least one 4 MiB chunk must have been skipped, because the first
    // attempt interrupted only after ~5 MiB had been acknowledged.
    assert!(
        send2.bytes_sent <= total - 4 * 1024 * 1024,
        "resume did not skip a chunk: sent {} of {}",
        send2.bytes_sent,
        total
    );
}

/// A receiver that cannot write its destination must *say so* on the control
/// channel.
///
/// It used to just drop the connection, so the sender reported
/// `i/o error: early eof` — blaming the network for a destination problem on
/// the other machine. The reason is the receiver's; only it knows it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unwritable_destination_reaches_the_sender_as_a_reason() {
    let h = Harness::new();
    h.write("a.bin", b"payload");

    // A *directory* occupying the partial-file path makes the receiver fail
    // with a real OS error after the manifest was read and accepted, which is
    // exactly the case that used to end in a bare EOF.
    std::fs::create_dir(h.dst.path().join("a.bin.mwridrop-partial")).unwrap();

    let code = PairingCode::parse("918273").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let files = h.sources(false);

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: h.dst.path().to_path_buf(),
        streams: 2,
        deadline: Duration::from_secs(10),
        auto_accept: true,
        device_name: "r".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let scfg = SendConfig {
        code,
        streams: 2,
        deadline: Duration::from_secs(10),
        device_name: "s".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };
    let err = transfer::send_to(addr, files, scfg, Progress::new(1, 1))
        .await
        .expect_err("an unwritable destination must fail the transfer");
    let _ = recv.await;

    let text = err.to_string();
    assert!(
        text.contains("receiver error"),
        "the sender must surface the receiver's reason, got: {text}"
    );
    assert!(
        text.contains("mwridrop-partial"),
        "the reason must name what failed, got: {text}"
    );
    assert!(
        !text.to_lowercase().contains("eof"),
        "the sender is still reporting a bare EOF: {text}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn existing_file_is_not_overwritten() {
    let h = Harness::new();
    h.write("collide.bin", b"new contents");

    // Pre-existing file with the same name in the destination.
    std::fs::write(h.dst.path().join("collide.bin"), b"ORIGINAL - must survive").unwrap();

    let (_send, _recv) = run_transfer(&h, 2, None, true, false).await;

    let original = std::fs::read(h.dst.path().join("collide.bin")).unwrap();
    assert_eq!(original, b"ORIGINAL - must survive");

    let renamed = h.dst.path().join("collide (1).bin");
    assert!(
        renamed.exists(),
        "expected collide (1).bin to hold the new file"
    );
    assert_eq!(std::fs::read(&renamed).unwrap(), b"new contents");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn empty_file_alone_transfers() {
    let h = Harness::new();
    h.write("nothing.bin", b"");

    let (_send, recv) = run_transfer(&h, 1, None, true, false).await;
    let recv = recv.expect("receive report");
    assert_eq!(recv.files.len(), 1);
    let p = h.dst.path().join("nothing.bin");
    assert!(p.exists());
    assert_eq!(std::fs::metadata(&p).unwrap().len(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transport_parsing() {
    assert_eq!("tcp".parse::<Transport>().unwrap(), Transport::Tcp);
    assert_eq!("QUIC".parse::<Transport>().unwrap(), Transport::Quic);
    assert!("sctp".parse::<Transport>().is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn digest_of_empty_matches_protocol_constant() {
    // The empty-file digest is part of the wire contract.
    assert_eq!(
        Digest::empty().to_hex(),
        "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"
    );
}
