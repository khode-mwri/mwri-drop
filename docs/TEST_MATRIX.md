# Test matrix

What is verified, where, and by what. A cell may only say **pass** when someone
actually observed it. Everything else says exactly what is missing.

Last updated: 2026-12-12.

## Legend

| Mark | Meaning |
| --- | --- |
| **pass (local)** | Ran on this machine and passed |
| **configured** | Workflow/job exists, has not been observed green yet |
| **manual** | Needs physical hardware; steps in [`MANUAL_TEST.md`](MANUAL_TEST.md) |
| **not implemented** | Feature absent; see [`BUGS.md`](BUGS.md) / known limitations |
| **n/a** | Not applicable |

## Continuous integration — observed results

**Last run that actually executed: `f26c7e4e`.** 22 jobs green, 0 failed,
3 cancelled because a newer push superseded them. That is the run that proved
the Android app compiles, tests and lints.

**The three runs after it never started** (`e79995e3`, `db0e4eb7`, `b7e8cfe8`,
`fb3ce138`). Each sat in the queue for 20–30 minutes without a runner picking it
up, and was then cancelled by the concurrency group the moment the next commit
arrived:

| Run | created | cancelled | reason |
| --- | --- | --- | --- |
| `e79995e3` | 00:09 | 00:51 | superseded by `db0e4eb7` |
| `db0e4eb7` | 00:51 | 01:12 | superseded by `b7e8cfe8` |
| `b7e8cfe8` | 01:12 | 01:43 | superseded by `fb3ce138` |
| `fb3ce138` | 01:43 | — | still queued |

Two causes, both fixable:

1. **The workflow was too heavy to be picked up promptly.** Four fuzz targets at
   ten minutes each, plus a 20 GiB soak, plus Miri and two sanitizer runs — the
   run took longer to queue than to become obsolete.
2. **`cancel-in-progress: true` did its job.** Every push killed the previous
   verification, which is correct for pull requests and useless for a project
   committed to a single branch at speed.

**Fixed by splitting the workflow** (BUG-012): `ci.yml` keeps the fast gate —
rustfmt, clippy ×3, test ×5, static musl, Android, `cargo audit`, `cargo deny`,
fault injection — and `nightly.yml` takes the expensive checks (fuzz ×4,
sanitizers, Miri, the distro matrix, the soak). Nightly does **not** cancel in
progress.

This was the same failure mode as BUG-009, one level up: a gate that appears to
run and verifies nothing. It is recorded as a bug rather than as a config
tweak, because "CI is green" is only meaningful if CI actually executed.

Checks done for the un-run commits instead of trusting the queue:

* every changed file on the remote was compared byte-for-byte with the local
  copy by git blob SHA — all identical;
* both workflow files parsed as YAML, with their jobs and triggers intact;
* locally, on the same commit: `cargo test --workspace` (119 passed),
  `cargo clippy --all-targets -- -D warnings` (clean), `cargo fmt --check`
  (clean), `cargo check --locked` (clean), a release build, and real TCP and
  QUIC transfers between two processes, both byte-identical.

## Earlier CI run (`21bdf2c` → `f26c7e4e`)

| Job | Result | Note |
| --- | --- | --- |
| rustfmt | **pass** | |
| clippy (ubuntu) | **pass** | `-D warnings` |
| clippy (macos) | **pass** | |
| clippy (windows) | **pass** | |
| test (ubuntu-latest) | **pass** | |
| test (windows-latest) | **pass** | |
| test (macos-latest, Apple Silicon) | **pass** | |
| test (ubuntu-24.04-arm) | **pass** | after BUG-005's fix |
| fault injection (netem) | **pass** | |
| static musl (x86_64 + aarch64) | **pass** | runs in `alpine` |
| linux distro matrix: ubuntu 22.04 / 24.04 / fedora | **pass** | all three |
| fuzz (4 targets, 10 min each) | **pass** | found BUG-008 |
| miri | **pass** | after the isolation flag |
| address / thread sanitizers | **pass** | after adding `rust-src` |
| cargo audit | **pass** | after the permission + ignore fix |
| cargo deny | **pass** | after the wildcard fix |
| android build + lint | **pass** | after BUG-009, BUG-011 |
| macOS Intel (`macos-13`) | cancelled | superseded by a newer push |

Every fixed row has the reason recorded in [`BUGS.md`](BUGS.md). The fixes are
pushed; a confirming run is pending.

## Core test suites

| Suite | Tests | Status | Where |
| --- | ---: | --- | --- |
| Unit tests (`src/**`, all modules) | 77 | **pass (local + CI)** | `cargo test -p mwri_drop_core --lib` |
| Protocol test vectors | 2 | **pass (local + CI)** | `cargo test --test vectors` |
| Loopback integration (end-to-end over sockets) | 10 | **pass (local + CI)** | `cargo test --test loopback` |
| Property tests (proptest) | 11 | **pass (local + CI)** | `cargo test --test properties` |
| Fault injection | 6 | **pass (local + CI)** | `cargo test --test fault_injection` |
| Resume stress (50 random kills) | 2 | **pass (local)** | `cargo test --test resume_stress` |
| Cross-process interop (two CLI processes) | 2 | **pass (local + CI)** | `cargo test -p mwri_drop_cli --test cross_process` |
| CLI unit tests | 3 | **pass (local + CI)** | `cargo test -p mwri_drop_cli` |
| FFI unit tests | 4 | **pass (local + CI)** | `cargo test -p mwri_drop_ffi` |
| Large inputs (>4 GiB, 10k files) | 2 | **pass (local, `--ignored`)** | `cargo test --release --test large_files -- --ignored` |
| **Total observed green** | **117** | | plus 2 ignored large-input tests, run separately |

Environment used for "pass (local)": Windows 11 (10.0.26300) x64, Rust 1.100.1,
`x86_64-pc-windows-gnu` toolchain with MinGW-w64 binutils.

## Static checks

| Check | Status | Notes |
| --- | --- | --- |
| `cargo clippy --all-targets -- -D warnings` | **pass (local)** | zero warnings |
| `cargo fmt --all --check` | **pass (local)** | formatted |
| `cargo audit` / `cargo deny` | **configured** | `deny.toml` written; first CI run pending |
| `cargo miri test` | **configured** | CI job defined |
| AddressSanitizer / ThreadSanitizer | **configured** | CI jobs defined |
| Android lint | **configured** | CI job defined |
| Gradle dependency verification | **configured** | CI job defined |

## Platform build + test

| Platform | Build | Tests | Status |
| --- | --- | --- | --- |
| Windows 11 x64 | **pass (local)** | **pass (local)** | release binary built, real transfer verified |
| Windows 10 22H2 x64 | **configured** | **configured** | `windows-latest` CI |
| Windows arm64 | **configured** | **configured** | cross-build in CI; not run locally |
| macOS 13+ (Intel) | **configured** | **configured** | `macos-13` CI |
| macOS latest (Apple Silicon) | **configured** | **configured** | `macos-latest` CI |
| macOS universal binary | **configured** | **n/a** | `lipo` step in release workflow |
| Linux x86_64 (Ubuntu, Fedora) | **configured** | **configured** | distro matrix in CI |
| Linux aarch64 | **configured** | **configured** | `ubuntu-24.04-arm` + musl cross-build |
| Static musl binary | **configured** | **configured** | runs in `alpine` in CI |
| Android arm64-v8a | **configured** | **configured** | APK built in CI; never run on a device here |

## End-to-end file suite

Transferred over real loopback sockets, then compared against an independent
SHA-256 manifest computed with `sha2` — not with this tool's own hasher.

| Case | Status | Covered by |
| --- | --- | --- |
| Empty (0-byte) file | **pass (local)** | `empty_file_alone_transfers`, `roundtrip_file_suite` |
| Unicode names (Persian) | **pass (local)** | `roundtrip_file_suite`, manual CLI run |
| Spaces and symbols in names | **pass (local)** | `roundtrip_file_suite` |
| Deep directory tree | **pass (local)** | `roundtrip_file_suite` (`nested/a/b/c/`) |
| Multi-chunk file (>4 MiB) | **pass (local)** | `roundtrip_file_suite` (9 MiB), `eight_streams_work` (12 MiB) |
| **File over 4 GiB** | **pass (local)** | `file_over_four_gib_transfers_byte_for_byte`: 4 299 161 600 bytes in 14.7 s (279 MB/s), SHA-256 identical. Uses a marked sparse file so a misplaced chunk shows up |
| **10,000 small files** | **pass (local)** | `ten_thousand_small_files_transfer`: 10 000 files in 105.7 s, all contents verified. This test found BUG-010 |
| 1 / 4 / 8 parallel streams | **pass (local)** | `single_stream_transfer_works`, `roundtrip_file_suite`, `eight_streams_work` |

## Integrity and resume

| Case | Status | Covered by |
| --- | --- | --- |
| Chunk hash mismatch triggers single-chunk retry | **pass (local)** | `corrupted_chunk_is_repaired_not_accepted` |
| Corrupted chunk never reaches the final file | **pass (local)** | same, plus SHA-256 comparison |
| Whole-file hash gates success | **pass (local)** | `finalize_file`; exercised by every transfer |
| Resume skips verified chunks | **pass (local)** | `resume_after_interruption_sends_only_missing_chunks` |
| Partial + manifest survive interruption | **pass (local)** | same test |
| Atomic rename only after verification | **pass (local)** | `roundtrip_file_suite` asserts no leftovers |
| **50× random-kill resume loop** | **pass (local)** | `fifty_random_kills_never_lose_a_verified_chunk`: 50 rounds, verified count never regresses while incomplete, final file byte-identical |
| Stall detection (peer goes silent) | **pass (local)** | `stalled_peer_is_dropped_not_awaited_forever` |
| Hostile 4 GiB header rejected pre-allocation | **pass (local)** | `hostile_oversize_header_rejected_without_allocation` |

## Security

| Case | Status | Covered by |
| --- | --- | --- |
| Wrong pairing code rejected | **pass (local)** | `wrong_code_is_rejected_and_nothing_is_written` |
| Unauthenticated sender writes nothing | **pass (local)** | `unauthenticated_peer_writes_nothing` |
| Pairing code never logged | **pass (local)** | redacted `Debug`/`Display` + `code_is_redacted_in_debug_and_display` |
| Code not derivable from traffic | **pass (local)** | SPAKE2; `matching_code_establishes_key` |
| Path traversal rejected | **pass (local)** | `rejects_traversal`, `accepted_paths_are_contained` |
| Windows reserved names renamed, not dropped | **pass (local)** | `windows_reserved_names_renamed` |
| Case collisions on Windows/macOS | **pass (local)** | `case_collision_detected_on_windows_and_macos` |
| NFC/NFD collisions | **pass (local)** | `nfc_nfd_collision_detected_everywhere` |
| Existing file never overwritten | **pass (local)** | `existing_file_is_not_overwritten` |

## Interop matrix

Every sender × every receiver, both directions. Requires actual machines.

| Sender ↓ / Receiver → | Windows | macOS | Linux | Android |
| --- | --- | --- | --- | --- |
| **Windows** | **pass (local)** | **manual** | **manual** | **manual** |
| **macOS** | **manual** | **configured** | **manual** | **manual** |
| **Linux** | **manual** | **manual** | **configured** | **manual** |
| **Android** | **manual** | **manual** | **manual** | **manual** |

The Windows→Windows cell is the one combination that has been observed end to
end on real hardware (loopback sockets on one machine). Every other cell needs
two devices.

**Android cells are emulator-limited.** An Android emulator sits behind NAT, so
a desktop cannot initiate a connection to it and vice versa. Those cells must
be verified on a real device via [`MANUAL_TEST.md`](MANUAL_TEST.md) §9.

## Not implemented in this build

These are absences, not untested features. They are listed here because a
matrix that hides them is worse than no matrix.

| Item | Status | Note |
| --- | --- | --- |
| QUIC transport (`--transport quic`) | **pass (local)** | implemented over `quinn`; loopback tests transfer a multi-chunk tree byte-perfectly and reject a wrong code. Stays non-default: 88.6 MB/s vs 199.1 for TCP on loopback |
| Zero-copy `TransmitFile` / `sendfile` | **not implemented** | Buffered reads everywhere. `docs/DESIGN.md` §1 explains why the naive version cannot coexist with per-chunk hashing, and the two-pass design that would. |
| Android: Rust ABIs for arm64-v8a + x86_64 | **pass (CI)** | `cargo ndk` builds both in CI |
| Android: Kotlin bindings generated from the core | **pass (local + CI)** | generated with `tools/gen_android_bindings.sh`, committed, and CI verifies they have not drifted |
| Android: app compiles (`:app:assembleDebug`) | **pass (CI)** | |
| Android: protocol conformance test vs the Rust decoder | **pass (CI)** | JVM tests drive the host cdylib built in the same job |
| Android: `:app:lintDebug` | **pass (CI)** | one scoped exception, documented in `android/app/lint.xml` |
| Android: signed release build | **configured** | needs keystore secrets; falls back to a debug-signed APK |
| Android: installed and run on a device/emulator | **manual** | never run in this environment — see `MANUAL_TEST.md` |
| `--transport quic` benchmarks | **n/a** | depends on QUIC landing first |

## How to reproduce the local numbers

```bash
export RUSTUP_TOOLCHAIN=stable-x86_64-pc-windows-gnu   # this machine only
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all --check
```

On a normal developer machine (MSVC or a system toolchain) the first line is
unnecessary.
