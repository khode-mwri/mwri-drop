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
