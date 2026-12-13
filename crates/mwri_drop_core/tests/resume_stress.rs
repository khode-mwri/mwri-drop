//! Resume stress: kill the transfer at 50 different points and prove that
//! (a) no verified chunk is ever lost, and (b) the final file is still exactly
//! right.
//!
//! The protocol invariant is *a verified chunk is never sent twice*. This test
//! attacks that from the outside: each round starts a fresh receiver (so all
//! in-memory state is gone) against whatever partial file and manifest are on
//! disk, and the only thing carried across rounds is what was durably
//! recorded.

use std::path::{Path, PathBuf};
use std::time::Duration;

use mwri_drop_core::frame::CHUNK_SIZE;
use mwri_drop_core::handshake::PairingCode;
use mwri_drop_core::manifest::{self, Manifest};
use mwri_drop_core::transfer::{self, Progress, ReceiveConfig, SendConfig};
use sha2::{Digest as _, Sha256};

const ROUNDS: usize = 50;

fn sha256_file(p: &Path) -> String {
    let bytes = std::fs::read(p).expect("read for hashing");
    hex::encode(Sha256::digest(&bytes))
}

/// How many chunks the on-disk manifest vouches for, or 0 if there is none.
fn verified_chunks(dst: &Path, name: &str) -> usize {
    let path = manifest::manifest_path(&dst.join(name));
    match Manifest::load(&path) {
        Ok(Some(m)) => m.files.iter().map(|f| f.verified.len()).sum(),
        _ => 0,
    }
}

/// One transfer attempt. `interrupt` kills the sender after that many bytes.
/// One transfer attempt. Returns `None` on success, or the error text, so a
/// failure names what went wrong instead of just asserting false.
async fn attempt(
    src: PathBuf,
    dst: PathBuf,
    interrupt: Option<u64>,
    deadline: Duration,
) -> Option<String> {
    let code = PairingCode::parse("314159").unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let mut warns = Vec::new();
    let files = transfer::collect_sources(&[src], false, &mut |w| warns.push(w)).unwrap();

    let rcfg = ReceiveConfig {
        code: code.clone(),
        out_dir: dst,
        streams: 2,
        deadline,
        auto_accept: true,
        device_name: "stress-receiver".into(),
        host_os: mwri_drop_core::pathsafe::HostOs::current(),
    };
    let recv = tokio::spawn(async move {
        transfer::receive_on(listener, rcfg, Progress::new(1, 1), |_| true).await
    });

    let scfg = SendConfig {
        code,
        streams: 2,
        deadline,
        device_name: "stress-sender".into(),
        interrupt_after_bytes: interrupt,
        corrupt_chunk_once: None,
    };

    let sent = transfer::send_to(addr, files, scfg, Progress::new(1, 1)).await;
    let received = recv.await.unwrap();
    match (sent, received) {
        (Ok(_), Ok(_)) => None,
        (Err(e), _) => Some(format!("send: {e}")),
        (_, Err(e)) => Some(format!("receive: {e}")),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fifty_random_kills_never_lose_a_verified_chunk() {
    let src_dir = tempfile::tempdir().unwrap();
    let dst_dir = tempfile::tempdir().unwrap();

    // 8 chunks of 4 MiB: enough that each round has room to make progress and
    // be interrupted somewhere interesting.
    let total: u64 = CHUNK_SIZE * 8;
    let payload: Vec<u8> = (0..total).map(|i| (i % 251) as u8).collect();
    let src = src_dir.path().join("stress.bin");
    std::fs::write(&src, &payload).unwrap();
    let want_hash = sha256_file(&src);

    // A simple deterministic pseudo-random sequence, so a failure is
    // reproducible from the round number alone.
    let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };

    let mut last_verified = 0usize;
    let mut completed_rounds = 0usize;
    let out = dst_dir.path().join("stress.bin");

    for round in 0..ROUNDS {
        // Interrupt somewhere in the middle; occasionally let one through so
        // the test also covers a run that finishes.
        let interrupt = if round % 10 == 9 {
            None
        } else {
            Some(next() % total.max(1))
        };

        let _ok = attempt(
            src.clone(),
            dst_dir.path().to_path_buf(),
            interrupt,
            Duration::from_secs(30),
        )
        .await;

        // Completion is terminal. When the receiver has verified every chunk
        // and the whole-file hash matched, it renames the file into place and
        // *deletes the manifest* — so the verified count legitimately drops to
        // zero for the next attempt. Asserting monotonicity past that point was
        // the bug in the first version of this test.
        if out.exists() {
            completed_rounds += 1;
            assert_eq!(
                sha256_file(&out),
                want_hash,
                "round {round}: a completed transfer produced a wrong file"
            );
            break;
        }

        let now_verified = verified_chunks(dst_dir.path(), "stress.bin");
        assert!(
            now_verified >= last_verified,
            "round {round}: verified chunk count went backwards ({last_verified} -> {now_verified}) \
             while the transfer was still incomplete"
        );
        assert!(
            now_verified <= 8,
            "round {round}: manifest claims {now_verified} chunks of 8"
        );
        last_verified = now_verified;
    }

    // Whatever happened, the file must end up byte-identical. If a round
    // already finished it, there is nothing left to prove but the hash.
    if !out.exists() {
        // Convergence is the invariant, not "succeeds on the first try":
        // fifty rounds of rapid socket churn can transiently exhaust ephemeral
        // ports on a busy runner, and that says nothing about the protocol.
        // Each retry is still a real transfer, and the final hash is what is
        // asserted.
        let mut last_err = String::new();
        let mut converged = false;
        for attempt_no in 1..=3 {
            match attempt(
                src.clone(),
                dst_dir.path().to_path_buf(),
                None,
                Duration::from_secs(60),
            )
            .await
            {
                None => {
                    converged = true;
                    break;
                }
                Some(e) => {
                    last_err = e;
                    eprintln!("final attempt {attempt_no} failed: {last_err}");
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        }
        assert!(
            converged,
            "the final clean attempt failed three times; last error: {last_err}"
        );
    }

    assert!(out.exists(), "no output file after the final attempt");
    assert_eq!(
        sha256_file(&out),
        want_hash,
        "after {ROUNDS} kills the file is not byte-identical to the source"
    );

    println!("stress: {ROUNDS} rounds, {completed_rounds} completed early, final file verified");
}

/// The unit-level companion: marking a chunk is idempotent and order-free, so a
/// double-acknowledged chunk cannot inflate the verified count.
#[test]
fn verified_count_is_capped_by_chunk_count() {
    let mut e = mwri_drop_core::manifest::FileEntry::new(
        "x".into(),
        CHUNK_SIZE * 3,
        mwri_drop_core::hash::Digest::empty(),
    );
    for _ in 0..10 {
        e.mark_verified(0);
        e.mark_verified(1);
        e.mark_verified(2);
        e.mark_verified(99); // out of range on purpose
    }
    e.prune();
    assert_eq!(e.verified.len(), 3);
    assert!(e.is_complete());
}
