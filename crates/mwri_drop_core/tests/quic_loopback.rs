//! QUIC end-to-end over loopback.
//!
//! The point of this test is that the QUIC path carries *exactly the same
//! frames* as the TCP path: the same handshake, the same manifest, the same
//! chunk framing and the same whole-file verification. Only the plumbing that
//! moves the bytes differs, so a failure here means the plumbing is wrong, not
//! the protocol.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::quic;
use mwri_drop_core::transfer::{self, Progress, ReceiveConfig, SendConfig};
use sha2::{Digest as _, Sha256};

fn sha256_file(p: &Path) -> String {
    hex::encode(Sha256::digest(std::fs::read(p).expect("read for hashing")))
}

struct Fixture {
    src: tempfile::TempDir,
    dst: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            src: tempfile::tempdir().unwrap(),
            dst: tempfile::tempdir().unwrap(),
        }
    }

    fn write(&self, rel: &str, data: &[u8]) -> PathBuf {
        let p = self.src.path().join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&p, data).unwrap();
        p
    }

    fn sources(&self) -> Vec<transfer::SourceFile> {
        let mut roots: Vec<PathBuf> = std::fs::read_dir(self.src.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        roots.sort();
        let mut warns = Vec::new();
        transfer::collect_sources(&roots, false, &mut |w| warns.push(w)).unwrap()
    }
}

fn receive_cfg(code: PairingCode, out: &Path, streams: usize) -> ReceiveConfig {
    ReceiveConfig {
        code,
        out_dir: out.to_path_buf(),
        streams,
        deadline: Duration::from_secs(30),
        auto_accept: true,
        device_name: "quic-receiver".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    }
}

fn send_cfg(code: PairingCode, streams: usize) -> SendConfig {
    SendConfig {
        code,
        streams,
        deadline: Duration::from_secs(30),
        device_name: "quic-sender".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_transfers_a_multi_chunk_tree_byte_perfectly() {
    let fx = Fixture::new();
    fx.write("empty.bin", b"");
    fx.write("unicode-سلام.txt", "محتوای فارسی\n".as_bytes());
    fx.write("with spaces & symbols!.dat", b"symbols");
    fx.write("nested/deep/leaf.bin", &vec![7u8; 5000]);
    // 9 MiB: three chunks, so the parallel-stream path is exercised.
    fx.write(
        "big.bin",
        &(0..9 * 1024 * 1024)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>(),
    );

    let files = fx.sources();
    let total: u64 = files.iter().map(|f| f.size).sum();

    let code = PairingCode::parse("424242").unwrap();
    let receiver = quic::bind("127.0.0.1:0".parse().unwrap()).expect("bind QUIC receiver");
    let addr = receiver.local_addr();

    let rcfg = receive_cfg(code.clone(), fx.dst.path(), 4);
    let recv = tokio::spawn(async move {
        quic::receive_on(receiver, rcfg, Progress::new(total, 5), |_| true).await
    });

    // Give the endpoint a moment to be accepting before the client connects.
    tokio::time::sleep(Duration::from_millis(200)).await;

    let report = quic::send_to(addr, files, send_cfg(code, 4), Progress::new(total, 5))
        .await
        .expect("QUIC send must succeed");
    let received = tokio::time::timeout(Duration::from_secs(60), recv)
        .await
        .expect("receiver hung")
        .expect("receiver panicked")
        .expect("QUIC receive must succeed");

    assert_eq!(report.bytes_sent, total);
    assert_eq!(received.bytes_received, total);
    assert_eq!(report.files.len(), 5);
    assert_eq!(received.files.len(), 5);

    // Byte-for-byte, including the empty file and the Persian filename.
    for rel in [
        "empty.bin",
        "unicode-سلام.txt",
        "with spaces & symbols!.dat",
        "nested/deep/leaf.bin",
        "big.bin",
    ] {
        let src = fx.src.path().join(rel);
        let dst = fx.dst.path().join(rel);
        assert!(dst.exists(), "missing {rel} after QUIC transfer");
        assert_eq!(
            sha256_file(&src),
            sha256_file(&dst),
            "{rel} differs after QUIC transfer"
        );
    }

    // No sidecars may survive a successful transfer.
    let leftovers: Vec<_> = walk(fx.dst.path())
        .into_iter()
        .filter(|p| {
            let s = p.to_string_lossy();
            s.ends_with(".mwridrop-partial") || s.ends_with(".mwridrop-manifest.json")
        })
        .collect();
    assert!(leftovers.is_empty(), "leftover sidecars: {leftovers:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_rejects_a_wrong_pairing_code() {
    let fx = Fixture::new();
    fx.write("secret.bin", b"do not leak");

    let receiver = quic::bind("127.0.0.1:0".parse().unwrap()).expect("bind");
    let addr = receiver.local_addr();
    let rcfg = receive_cfg(PairingCode::parse("111111").unwrap(), fx.dst.path(), 2);
    let recv = tokio::spawn(async move {
        quic::receive_on(receiver, rcfg, Progress::new(1, 1), |_| true).await
    });

    tokio::time::sleep(Duration::from_millis(200)).await;

    let err = quic::send_to(
        addr,
        fx.sources(),
        send_cfg(PairingCode::parse("222222").unwrap(), 2),
        Progress::new(1, 1),
    )
    .await
    .expect_err("a wrong code must not succeed over QUIC");

    let _ = recv.await;
    assert!(
        err.to_string().contains("pair") || matches!(err, mwri_drop_core::Error::PairingRejected),
        "unexpected error for a wrong code: {err}"
    );
    assert!(
        walk(fx.dst.path()).is_empty(),
        "a rejected QUIC transfer wrote files"
    );
}

/// The QUIC path must report a destination failure the same way the TCP path
/// does: with the receiver's reason, not with a bare stream reset.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn quic_unwritable_destination_reaches_the_sender_as_a_reason() {
    let fx = Fixture::new();
    fx.write("a.bin", b"payload");
    // A directory on the partial-file path: the receiver fails after the
    // manifest has been read and accepted.
    std::fs::create_dir(fx.dst.path().join("a.bin.mwridrop-partial")).unwrap();

    let code = PairingCode::parse("868686").unwrap();
    let receiver = quic::bind("127.0.0.1:0".parse().unwrap()).expect("bind");
    let addr = receiver.local_addr();
    let rcfg = receive_cfg(code.clone(), fx.dst.path(), 1);
    let recv = tokio::spawn(async move {
        quic::receive_on(receiver, rcfg, Progress::new(1, 1), |_| true).await
    });

    tokio::time::sleep(Duration::from_millis(200)).await;

    let err = quic::send_to(addr, fx.sources(), send_cfg(code, 1), Progress::new(1, 1))
        .await
        .expect_err("an unwritable destination must fail the transfer");
    let _ = recv.await;

    let text = err.to_string();
    assert!(
        text.contains("receiver error"),
        "the sender must surface the receiver's reason, got: {text}"
    );
    assert!(
        !text.to_lowercase().contains("eof"),
        "the sender is still reporting a bare EOF: {text}"
    );
}

fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            match e.metadata() {
                Ok(md) if md.is_dir() => stack.push(p),
                Ok(md) if md.is_file() => out.push(p),
                _ => {}
            }
        }
    }
    out
}
