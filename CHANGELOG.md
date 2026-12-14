# Changelog

All notable changes are recorded here. This project follows
[Semantic Versioning](https://semver.org/); the wire protocol has its own major
version, documented in [`docs/PROTOCOL.md`](docs/PROTOCOL.md).

## [Unreleased]

### Added

- **A graphical interface.** `mwri-drop` with no arguments (or a double-click on
  the `.exe`) now opens a window in your browser: receive with a large pairing
  code, scannable QR and a confirmation prompt that lists the files first; send
  with a built-in file browser, mDNS discovery, and a progress bar with
  throughput and time remaining; an activity log; and settings that persist.
  Dark and light themes.

  The page is compiled into the binary and served on `127.0.0.1` only, so it
  adds no dependency, no installer and no network traffic. `mwri-drop gui`
  launches it explicitly; `mwri-drop receive` and `send` are unchanged for
  scripts.

## [0.1.0-beta.2] — 2026-12-14

Fixes for everything the first beta's test pass found. **Update if you tried
beta.1**: on Android it could not transfer at all, and on Windows the executable
appeared to do nothing when double-clicked.

### Fixed — Android

- Every transfer aborted the process. The FFI exported `async fn`s without an
  async runtime, so the first Tokio call panicked with no reactor running, and
  `panic = "abort"` turned that into a `SIGABRT` the service could not catch.
  Now built with the `tokio` feature, `async_runtime = "tokio"` and
  `panic = "unwind"`.
- A failure notification was posted and deleted in the same instant; failures
  now leave a dismissible notification that says what happened.
- The transfer buttons latched forever after one tap. The service now broadcasts
  its state and the UI follows it.
- Opening the app by sharing a file to it could crash before the first frame
  (unchecked `Parcelable` cast). Extras are read type-safely now.
- Publishing a received file whose relative path contained a directory put a
  slash into `DISPLAY_NAME`, which MediaStore rejects; the path is now split
  into a display name plus `RELATIVE_PATH`.
- A failed publish deleted the only copy of the received file. Staging is kept
  until every file is published.
- The wake lock the docs promised was never acquired.
- The advertised address came from guessing interface names and could be
  `0.0.0.0`; it now comes from `ConnectivityManager`.
- The on-screen QR was drawn at 4sp, too small to scan; it is now sized from the
  available width.
- `android.hardware.wifi` is no longer `required`, so the app installs on
  devices that do not declare it.

### Fixed — Windows

- **Double-clicking the exe showed nothing.** It ran for 12–34 ms, printed help
  to stderr and exited 2, so the console window vanished. Running with no
  arguments now prints getting-started text on stdout and, when attached to a
  real console, waits for Enter.
- The binaries imported `VCRUNTIME140.dll`. They are now built with
  `+crt-static`, so they run on a machine with no VC++ redistributable.
- Deep trees created paths over 260 characters and reported success, leaving
  files that normal Windows APIs cannot see. Paths are shortened under a
  whole-transfer budget and the rename is reported.
- Assets are named `windows-x64` / `windows-arm64` instead of the compiler
  triple, so the wrong download is harder to pick.

### Fixed — all platforms

- When the receiver failed after the handshake, the sender reported only
  `early eof`. Receivers now send an `ERROR` frame before closing and the sender
  shows the cause, e.g. `receiver error (io_error): … Access is denied`.
- The receiver exits after one transfer, which was undocumented and forced a
  restart plus a new pairing code. It now keeps serving until interrupted.
- A confusing `--to` without a port now says so; a failed host lookup no longer
  blames socket syntax.

## [0.1.0-beta.1] — 2026-12-13

First beta, published so the thing can actually be tried on real machines.
Everything is listed under *Unreleased* below; the caveats specific to this
build are:

- **macOS binaries are unsigned** (no Developer ID), so Gatekeeper blocks them
  on first launch. `README.md` has the two-step workaround.
- **The Android APK is debug-signed**, because no keystore was supplied. It is
  installable and testable, but not distributable, and a later release-signed
  build cannot update it over the top without an uninstall.
- **Nothing has been run on a physical device yet.** The four platform builds
  are automated and green; the Wi-Fi, permission-prompt and screen-off cases
  in `docs/MANUAL_TEST.md` still need hardware.
- QUIC works and is benchmarked, but is not the default: 88.6 MB/s against
  TCP's 199.1 on loopback.

## [Unreleased]

### Added

- Protocol library (`crates/mwri_drop_core`): versioned 16-byte framing with a
  CRC-32C header checksum and hard payload ceilings, u64 chunk arithmetic,
  BLAKE3 per chunk and per whole file, sidecar manifest with resume, path
  rejection and destination name handling, SPAKE2 pairing bound to a 6-digit
  code, and a TCP transfer engine with N parallel streams.
- Desktop CLI (`mwri-drop`): `receive` and `send`, mDNS discovery, QR fallback,
  pairing prompt, live progress with throughput, `--json` output.
- Protocol specification with machine-generated test vectors shared by the Rust
  conformance test, the Android test and the spec table.
- Property tests for chunking, manifests, path sanitizing and collision
  handling.
- Fault injection: stalled peer, abrupt close, corrupted chunk with retry,
  unauthenticated sender, hostile oversized header.
- Resume proven by interrupting a transfer and asserting only missing chunks
  are re-sent.
- UniFFI bindings and an Android app (Compose, `dataSync` foreground service,
  Wi-Fi network binding, MediaStore publishing, share-intent intake). Builds,
  runs its protocol conformance tests against the real Rust decoder, and
  passes lint in CI. Not yet run on a physical device.
- CI for Windows, macOS (Intel + Apple Silicon), Linux (Ubuntu, Fedora,
  x86_64 + aarch64, static musl), Android, plus fuzz, fault injection,
  sanitizers, Miri, `cargo audit` and `cargo deny`.
- QUIC transport (`--transport quic`) over `quinn`: the same frames on
  bidirectional streams, self-signed ephemeral certificate, and the pairing code
  doing the authenticating because there is no PKI on a LAN. Measured 88.6 MB/s
  against TCP's 199.1 on loopback, so it stays behind the flag.
- Benchmarks: data generation, loopback sanity checks, and a real-Wi-Fi script
  that prints a table to paste back.
- Large-input tests: a file just over 4 GiB (verified byte-for-byte at
  279 MB/s) and a directory of 10,000 small files. The latter found a real
  framing bug — see `docs/BUGS.md` BUG-010.
- A 50-round random-kill resume stress test, asserting that the verified-chunk
  count never regresses while a transfer is incomplete and that the final file
  is byte-identical.
- Documentation: protocol, security threat model, Android notes, design
  decisions, test matrix, manual checklist, bug log.

### Changed

- The receiver keeps serving: it accepts transfer after transfer on the same
  listener, with the same pairing code, until the process is stopped, and
  prints `Ready for the next transfer...` after each one. It used to exit after
  a single transfer, so a second send got "connection refused" and the user had
  to restart it and read out a new code.
- Windows release assets are named `mwri-drop-windows-x64` and
  `mwri-drop-windows-arm64` instead of carrying the Rust target triple; the
  release-page download table says which one most PCs need.
- The macOS universal binary is ad-hoc signed (`codesign --sign -`) on both
  slices after `lipo`, instead of shipping one unsigned slice. It is still not
  notarized, so the quarantine bit still has to be cleared — the release notes
  now say so explicitly.

### Fixed

- **Android: every transfer aborted the whole process.** The exported async
  `send`/`receive` ran with no Tokio runtime context (uniffi's `tokio` feature
  was off and the export had no `async_runtime`), and `panic = "abort"`
  removed the `catch_unwind` UniFFI uses to turn a panic into a Kotlin
  exception. Both are fixed, so a failure is now an error the app can show.
- **Windows binaries needed the VC++ redistributable.** `.cargo/config.toml`
  now links the CRT statically for the two `windows-msvc` targets, so the
  `.exe` starts on a clean machine instead of failing with `0xC0000135`.
- **Double-clicking `mwri-drop.exe` looked like it did nothing.** With no
  arguments the CLI now prints a short getting-started message (two commands,
  one example each, where the full help is) to stdout and waits for Enter when
  stdout is a terminal, so the console window stays readable. Exit code 0; every
  other invocation still goes through clap unchanged.
- **The sender only saw "early eof" when the receiver failed.** After the
  manifest was acknowledged the receiver now sends an `ERROR` frame (2 s
  deadline, best effort) before giving up, and the sender reports
  `receiver error (<code>): <message>` — the actual reason, e.g. an unwritable
  destination. Covered by TCP and QUIC regression tests.
- **Windows paths over `MAX_PATH` were written but unreachable.** The receiver
  now shortens directory components (keeping sibling folders distinct with a
  short hash suffix) so the whole path, sidecars included, stays under 260
  characters, and reports the rename. The `--out` directory being too deep is
  refused before a byte moves.
- `send --to not-a-host` no longer says "invalid socket address"; a missing
  port and a name that will not resolve are now reported as what they are.
- `receiver declined the transfer: declined by receiver` now reads
  `the receiver declined the transfer: not accepted at the receiver's prompt;
  use --yes to accept unattended`.

### Known gaps

- Zero-copy paths (`sendfile`, `TransmitFile`) are not implemented; buffered
  reads are used everywhere, including desktop.
- Zero-copy paths (`sendfile`, `TransmitFile`) are not implemented; buffered
  reads are used everywhere, including desktop.
- The Android app has not been built or run in the development environment
  used for this work; CI is the first place it compiles.
- Real Wi-Fi throughput numbers require two physical devices and are still
  pending — see [`docs/MANUAL_TEST.md`](docs/MANUAL_TEST.md).

## [0.1.0] — unreleased

First version. Not yet published.
