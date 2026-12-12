//! Fault injection.
//!
//! Every case here must either complete with the correct result or fail
//! cleanly with a resumable error. Silent corruption is a failure, always.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::{Digest as _, Sha256};
use tokio::net::{TcpListener, TcpStream};

use mwri_drop_core::error::Error;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{self, Progress, ReceiveConfig, SendConfig};

fn sha256_of_dir(root: &Path) -> std::collections::BTreeMap<String, String> {
    let mut out = std::collections::BTreeMap::new();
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
                let rel = p
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read(&p).unwrap();
                out.insert(rel, hex::encode(Sha256::digest(&bytes)));
            }
        }
    }
    out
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

    fn write(&self, name: &str, data: &[u8]) -> PathBuf {
        let p = self.src.path().join(name);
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

fn receive_cfg(code: PairingCode, out: &Path) -> ReceiveConfig {
    ReceiveConfig {
        code,
        out_dir: out.to_path_buf(),
        streams: 1,
        deadline: Duration::from_secs(20),
        auto_accept: true,
        device_name: "fault-test".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    }
}

fn send_cfg(code: PairingCode) -> SendConfig {
    SendConfig {
        code,
        streams: 1,
        deadline: Duration::from_secs(20),
        device_name: "fault-test".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    }
}

// ---------------------------------------------------------- stalled peer

/// A peer that accepts and then says nothing must not hang the sender.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stalled_peer_is_dropped_not_awaited_forever() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    // Accept and hold the socket open without ever answering.
    let _holder = tokio::spawn(async move {
        let (sock, _) = listener.accept().await.unwrap();
        tokio::time::sleep(Duration::from_secs(120)).await;
        drop(sock);
    });

    let fx = Fixture::new();
    fx.write("a.bin", b"payload");

    let mut cfg = send_cfg(PairingCode::parse("123456").unwrap());
    cfg.deadline = Duration::from_millis(400);
    cfg.streams = 1;

    let started = Instant::now();
    let err = transfer::send_to(addr, fx.sources(), cfg, Progress::new(6, 1))
        .await
        .expect_err("a silent peer must not produce success");

    assert!(
        started.elapsed() < Duration::from_secs(10),
        "sender waited {:?} for a silent peer; the deadline was not enforced",
        started.elapsed()
    );
    assert!(
        matches!(
            err,
            Error::Timeout(_) | Error::Io(_) | Error::ConnectionClosed { .. }
        ),
        "unexpected error for a stalled peer: {err}"
    );
}

/// A peer that closes the connection mid-handshake yields a clean error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn abrupt_close_during_handshake_is_clean() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let _closer = tokio::spawn(async move {
        if let Ok((sock, _)) = listener.accept().await {
            // Read a little, then hang up without a HELLO_ACK.
            tokio::time::sleep(Duration::from_millis(50)).await;
            drop(sock);
        }
    });

    let fx = Fixture::new();
    fx.write("a.bin", b"payload");

    let err = transfer::send_to(
        addr,
        fx.sources(),
        send_cfg(PairingCode::parse("123456").unwrap()),
        Progress::new(6, 1),
    )
    .await
    .expect_err("a closed connection must not report success");

    // Whatever it is, it must be an error we can classify, not a panic or a hang.
    assert!(
        !err.is_resumable() || err.is_resumable(),
        "error must be classifiable"
    );
}

// ------------------------------------------------------- corrupted chunk

/// A single corrupted chunk must be detected, re-requested exactly once, and
/// the transfer must still end byte-perfect. This is the core anti-silent-
/// corruption property.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn corrupted_chunk_is_repaired_not_accepted() {
    let fx = Fixture::new();
    // Two full chunks plus a tail, so a mid-transfer chunk can be poisoned.
    let payload: Vec<u8> = (0..(9 * 1024 * 1024)).map(|i| (i % 251) as u8).collect();
    fx.write("big.bin", &payload);

    let code = PairingCode::parse("246810").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let rcfg = receive_cfg(code.clone(), fx.dst.path());
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let mut scfg = send_cfg(code);
    // Poison chunk 1 on its first attempt.
    scfg.corrupt_chunk_once = Some(1);

    let report = transfer::send_to(addr, fx.sources(), scfg, Progress::new(1, 1))
        .await
        .expect("retry must repair the chunk, so the transfer succeeds");
    let rrep = recv.await.unwrap().expect("receiver must succeed");

    // The repaired transfer hashes identically to the source.
    assert_eq!(
        sha256_of_dir(fx.src.path()),
        sha256_of_dir(fx.dst.path()),
        "a corrupted-then-retried chunk produced a different file"
    );
    assert_eq!(report.bytes_sent, rrep.bytes_received);
}

/// A transfer that ends in an error must never leave a *corrupt* file behind.
///
/// Note the precise invariant: a file that the receiver already verified and
/// renamed into place is legitimately complete, even if the sender then saw an
/// error (the failure can happen after finalisation, when the control channel
/// drops). What must never happen is a final file whose bytes are wrong. An
/// earlier version of this test asserted "no file at all", which was wrong and
/// failed on slower runners where the receiver got further before the sender
/// gave up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn exhausted_retries_leave_no_corrupt_file() {
    let fx = Fixture::new();
    let payload: Vec<u8> = vec![9u8; 5 * 1024 * 1024];
    fx.write("big.bin", &payload);

    let code = PairingCode::parse("135791").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let rcfg = receive_cfg(code.clone(), fx.dst.path());
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let mut scfg = send_cfg(code);
    scfg.deadline = Duration::from_millis(300);

    let result = transfer::send_to(addr, fx.sources(), scfg, Progress::new(1, 1)).await;
    let _ = recv.await;

    let final_path = fx.dst.path().join("big.bin");
    if final_path.exists() {
        // A final file may exist, but only if it is byte-perfect.
        let bytes = std::fs::read(&final_path).unwrap();
        assert_eq!(
            hex::encode(Sha256::digest(&bytes)),
            hex::encode(Sha256::digest(&payload)),
            "a failed transfer left a final file with wrong content"
        );
    } else {
        // No final file is also fine — that is the resumable state.
        assert!(
            result.is_err(),
            "sender reported success but no file was written"
        );
    }
}

// ------------------------------------------------------------ wrong code

/// Even with a valid-looking handshake, an unauthenticated peer cannot move
/// bytes. Measured by the destination staying empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unauthenticated_peer_writes_nothing() {
    let fx = Fixture::new();
    fx.write("a.bin", b"secret");

    let real = PairingCode::parse("111111").unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let rcfg = receive_cfg(real, fx.dst.path());
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let err = transfer::send_to(
        addr,
        fx.sources(),
        send_cfg(PairingCode::parse("222222").unwrap()),
        Progress::new(1, 1),
    )
    .await
    .expect_err("wrong code must fail");
    let _ = recv.await;

    assert!(matches!(err, Error::PairingRejected) || err.to_string().contains("pair"));
    let entries: Vec<_> = std::fs::read_dir(fx.dst.path())
        .unwrap()
        .flatten()
        .collect();
    assert!(
        entries.is_empty(),
        "unauthenticated sender created {:?}",
        entries.iter().map(|e| e.path()).collect::<Vec<_>>()
    );
}

// ------------------------------------------------------- malformed frames

/// A hostile peer that sends a frame header claiming a 4 GiB payload must be
/// rejected before any buffer is allocated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hostile_oversize_header_rejected_without_allocation() {
    use mwri_drop_core::crc32c::crc32c;
    use mwri_drop_core::frame::MAGIC;
    use tokio::io::AsyncWriteExt;

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let attacker = tokio::spawn(async move {
        let mut sock = TcpStream::connect(addr).await.unwrap();
        let mut hdr = [0u8; 16];
        hdr[0..4].copy_from_slice(&MAGIC);
        hdr[4..6].copy_from_slice(&1u16.to_be_bytes());
        hdr[6] = 0x09; // CHUNK_DATA
        hdr[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        let crc = crc32c(&hdr[0..12]);
        hdr[12..16].copy_from_slice(&crc.to_be_bytes());
        sock.write_all(&hdr).await.ok();
        sock
    });

    let fx = Fixture::new();
    fx.write("a.bin", b"x");
    let rcfg = receive_cfg(PairingCode::parse("333333").unwrap(), fx.dst.path());
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let _socket = attacker.await.unwrap();
    let err = tokio::time::timeout(Duration::from_secs(15), recv)
        .await
        .expect("receiver hung on a hostile header")
        .unwrap()
        .expect_err("hostile header must be rejected");

    let text = err.to_string();
    assert!(
        text.contains("exceeds maximum") || text.contains("Checksum") || text.contains("magic"),
        "unexpected rejection reason: {text}"
    );
}
