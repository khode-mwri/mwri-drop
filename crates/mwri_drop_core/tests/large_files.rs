//! Large-input tests: files over 4 GiB, and a directory of 10,000 small files.
//!
//! These are `#[ignore]`d because they are slow and write several gigabytes to
//! disk. Run them deliberately:
//!
//! ```text
//! cargo test -p mwri_drop_core --test large_files -- --ignored --nocapture
//! ```
//!
//! The 4 GiB boundary matters because every offset and size in the protocol is
//! `u64`, and every place someone writes `as u32` is a bug waiting to happen at
//! exactly this size. A test that never crosses 4 GiB cannot find those.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use mwri_drop_core::frame::CHUNK_SIZE;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::transfer::{self, Progress, ReceiveConfig, SendConfig};
use sha2::{Digest as _, Sha256};

/// 4 GiB + one chunk, so the last chunk is partial and the total is not a
/// power of two.
const HUGE_SIZE: u64 = 4 * 1024 * 1024 * 1024 + CHUNK_SIZE;

fn sha256_file(p: &Path) -> String {
    let mut f = std::fs::File::open(p).expect("open for hashing");
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 8 * 1024 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf).expect("hash read");
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    hex::encode(h.finalize())
}

/// Build a huge file that is cheap to create but cannot hide an offset bug.
///
/// Every 4 MiB chunk gets a unique 16-byte marker at its start; the rest is a
/// hole (reads back as zeros). If the sender ever sends chunk N's bytes to
/// offset M, the markers land in the wrong place and the hashes differ. A file
/// of pure zeros would transfer "successfully" while being completely
/// misplaced, which is exactly the bug we are hunting.
fn make_marked_sparse_file(path: &Path, size: u64) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.set_len(size)?;
    let chunks = size.div_ceil(CHUNK_SIZE);
    for i in 0..chunks {
        let mut marker = [0u8; 16];
        marker[0..8].copy_from_slice(&i.to_be_bytes());
        marker[8..16].copy_from_slice(&(!i).to_be_bytes());
        f.seek(SeekFrom::Start(i * CHUNK_SIZE))?;
        f.write_all(&marker)?;
    }
    f.sync_all()?;
    Ok(())
}

struct Fixture {
    src: tempfile::TempDir,
    dst: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            src: tempfile::tempdir().expect("src tempdir"),
            dst: tempfile::tempdir().expect("dst tempdir"),
        }
    }

    fn sources(&self) -> Vec<transfer::SourceFile> {
        let mut roots: Vec<PathBuf> = std::fs::read_dir(self.src.path())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        roots.sort();
        let mut warns = Vec::new();
        transfer::collect_sources(&roots, false, &mut |w| warns.push(w)).expect("collect")
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "writes >8 GiB to disk and takes minutes; run with --ignored"]
async fn file_over_four_gib_transfers_byte_for_byte() {
    let fx = Fixture::new();
    let src = fx.src.path().join("huge.bin");

    println!("creating {HUGE_SIZE} byte marked sparse file…");
    make_marked_sparse_file(&src, HUGE_SIZE).expect("create huge file");
    assert_eq!(std::fs::metadata(&src).unwrap().len(), HUGE_SIZE);

    let files = fx.sources();
    let total: u64 = files.iter().map(|f| f.size).sum();
    assert_eq!(total, HUGE_SIZE);

    let code = PairingCode::parse("424242").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: fx.dst.path().to_path_buf(),
        streams: 4,
        deadline: std::time::Duration::from_secs(300),
        auto_accept: true,
        device_name: "huge-receiver".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let scfg = SendConfig {
        code,
        streams: 4,
        deadline: std::time::Duration::from_secs(300),
        device_name: "huge-sender".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };

    let started = std::time::Instant::now();
    let report = transfer::send_to(addr, files, scfg, Progress::new(1, 1))
        .await
        .expect("transfer of a >4 GiB file must succeed");
    let rrep = recv.await.unwrap().expect("receiver must succeed");

    let elapsed = started.elapsed();
    println!(
        "sent {} bytes in {:.1}s ({:.0} MB/s)",
        report.bytes_sent,
        elapsed.as_secs_f64(),
        report.bytes_sent as f64 / 1_048_576.0 / elapsed.as_secs_f64().max(0.001)
    );

    assert_eq!(report.bytes_sent, HUGE_SIZE);
    assert_eq!(rrep.bytes_received, HUGE_SIZE);

    let out = fx.dst.path().join("huge.bin");
    assert_eq!(
        std::fs::metadata(&out).expect("output exists").len(),
        HUGE_SIZE
    );

    // The whole point: byte-for-byte, including every chunk marker at its
    // correct offset.
    assert_eq!(
        sha256_file(&src),
        sha256_file(&out),
        "a >4 GiB file did not survive the transfer intact"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "creates 10,000 files; run with --ignored"]
async fn ten_thousand_small_files_transfer() {
    let fx = Fixture::new();

    println!("creating 10,000 small files…");
    for i in 0..10_000 {
        let dir = fx.src.path().join(format!("d{:03}", i / 100));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("f{i:05}.txt")), format!("file {i}\n")).unwrap();
    }

    let files = fx.sources();
    assert_eq!(files.len(), 10_000);

    let code = PairingCode::parse("565656").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: fx.dst.path().to_path_buf(),
        streams: 4,
        deadline: std::time::Duration::from_secs(120),
        auto_accept: true,
        device_name: "tree-receiver".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let scfg = SendConfig {
        code,
        streams: 4,
        deadline: std::time::Duration::from_secs(120),
        device_name: "tree-sender".into(),
        interrupt_after_bytes: None,
        corrupt_chunk_once: None,
    };

    let started = std::time::Instant::now();
    let report = transfer::send_to(addr, files, scfg, Progress::new(1, 1))
        .await
        .expect("10,000-file transfer must succeed");
    let rrep = recv.await.unwrap().expect("receiver must succeed");
    println!(
        "transferred {} files in {:.1}s",
        report.files.len(),
        started.elapsed().as_secs_f64()
    );

    assert_eq!(report.files.len(), 10_000);
    assert_eq!(rrep.files.len(), 10_000);

    // Spot-check the deepest nesting and a sample of contents.
    for i in [0usize, 4999, 9999] {
        let rel = format!("d{:03}/f{i:05}.txt", i / 100);
        let dst = fx.dst.path().join(&rel);
        let got = std::fs::read_to_string(&dst).unwrap_or_else(|e| panic!("missing {rel}: {e}"));
        assert_eq!(got, format!("file {i}\n"), "content mismatch in {rel}");
    }

    let count = walk_count(fx.dst.path());
    assert_eq!(
        count, 10_000,
        "destination has {count} files, expected 10,000"
    );
}

fn walk_count(root: &Path) -> usize {
    let mut n = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.metadata().map(|m| m.is_dir()).unwrap_or(false) {
                stack.push(e.path());
            } else {
                n += 1;
            }
        }
    }
    n
}
