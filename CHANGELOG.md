# Changelog

All notable changes are recorded here. This project follows
[Semantic Versioning](https://semver.org/); the wire protocol has its own major
version, documented in [`docs/PROTOCOL.md`](docs/PROTOCOL.md).

## [Unreleased]

### Added - a native desktop application

`mwri-drop-app` is a real window on Windows, macOS and Linux: not a web page
served to a browser, and not a terminal. It drives the same `mwri_drop_core` the
CLI uses, so the two cannot disagree about anything that goes over the wire.

It is fully bilingual, **Persian (right-to-left) and English**, switchable at
runtime and remembered. Both languages are complete; the compiler refuses to
build a key that has only one translation.

- Receive: a large pairing code, a scannable QR, the address, and a confirmation
  prompt that lists every incoming file and the total size before a byte reaches
  the disk.
- Send: native file and folder pickers, receiver discovery, the code field, and
  progress with throughput and time remaining.
- Activity log with local-time timestamps; settings that persist between runs.
- Dark and light themes. The window icon is drawn in code, so there is no asset
  to lose.

### Removed

- The browser-based interface that shipped in beta.3. Replaced by the native app.

### Fixed - debugging pass over the native app

- **Every Persian label was drawn in the wrong place.** iced 0.13 applied
  horizontal alignment to right-to-left text twice: cosmic-text aligns an RTL
  line to the right edge of its paragraph buffer — which is as wide as the
  available space, even for a `Shrink`-width text — and iced then positions the
  paragraph again using `horizontal_alignment`. Each string was displaced to the
  right by (available width - text width): labels left their cards, button
  labels vanished, navigation items overlapped the page. The English interface
  was unaffected, which is why it looked perfect while the Persian one was
  unusable. Fixed by vendoring `iced_graphics` 0.13 with a backport of iced
  0.14's `text::align` (see `vendor/iced_graphics/README.md`), with regression
  tests that pin the glyph positions and a negative control proving they fail
  without the patch.
- **A Stop pressed before a session cancelled the next session's first
  transfer.** The receiver's cancel signal was one Tokio `Notify` for the life of
  the process. `notify_one` stores a permit when nobody is waiting, and between
  sessions the receiver sits in `accept`, not in a transfer; the permit was still
  armed when the next session's first transfer started, and cancelled it
  immediately. Every receiver session now gets a fresh notifier.
- **Stop and "Decline" left a red error banner.** Both surface from the core as
  the same `Cancelled` variant, which the engine reported as a failure. They are
  user decisions: logged, with the banner left clear.
- **Sending with the address left blank froze the window for four seconds.**
  Receiver discovery and source collection ran on the UI thread. Both moved to
  the sender thread, and Cancel is honoured while preparation is still running.
- **The confirmation dialog let clicks through to the window behind it.** The
  dimmed scrim did not capture pointer events, so a stray click could press
  "Stop" or change tabs while a modal asked a question. It is opaque now.
- **A Persian keyboard could not enter the pairing code.** The field accepted
  only ASCII digits, so Persian-Indic keystrokes were silently dropped and the
  field stayed empty. Persian and Arabic-Indic digits are folded to ASCII.
- Error banners from one screen followed the user to every other screen; they are
  cleared on navigation and dismissed immediately.
- The QR code showed "unavailable" for up to 250 ms after starting a receiver; it
  is ready on the first frame now.
- Activity-log timestamps were UTC, which reads as a wrong clock; they are local.
- Running the tests overwrote the developer's saved language and theme in the
  real settings file; the test now points every platform's config root at a
  temporary directory.

### Added - tests

- A headless preview renderer (`render_preview`, ignored by default) that draws
  the real window through the CPU backend and saves PNGs of every screen in both
  languages and themes. It is what exposed the RTL misplacement above — and it
  is the first time this interface was ever looked at rather than counted.
- Tests that pin the RTL paragraph fix at the glyph level (four cases, using the
  bundled font, no renderer): they fail on the unpatched crate.
- Layout tests for the real window: dimensions are not collapsed, and the rail
  is on the right in Persian and on the left in English.
- The receive flow driven through the application's own message loop, and
  Stop/Start followed by a transfer (both regressions found this pass).

The desktop engine is covered end to end: a real transfer with confirmation,
declining writing nothing, a wrong code not killing the receiver, two transfers
in a row, unicode and awkward file names, a busy port, cancellation mid-flight,
and settings clamping. This pass added: Stop then Start followed by a transfer
(the bug above), Stop during the prompt and mid-transfer, sending without an
address returning immediately, cancellation during preparation, the app's own
message loop driving a full receive, a headless layout check (real dimensions and
right-to-left rail placement), and the Persian shaping guards.

## [0.1.0-beta.3] - 2026-12-15

### Added

- A graphical interface: `mwri-drop` with no arguments opened a window in the
  browser, served from `127.0.0.1`. It covered receive with a QR and a file
  confirmation prompt, send with a built-in file browser and discovery, an
  activity log and settings. It was English-only; the bilingual interface is the
  native application above.

  It was replaced in the next beta by the native application; a second interface
  that needs a browser was a liability, not a feature.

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
