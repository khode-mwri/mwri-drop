# mwri-drop

Transfer **very large files** — tens of gigabytes — between two devices on the
**same Wi-Fi network**, as fast as the link allows, with byte-for-byte
integrity. No cloud, no relay, no account, no internet.

```
 ┌──────────┐        local network only        ┌──────────┐
 │ desktop  │ ──────────────────────────────► │  phone   │
 │ Windows  │   TCP, N parallel streams,      │ Android  │
 │ macOS    │   4 MiB chunks, BLAKE3          │          │
 │ Linux    │   verified chunk by chunk       │          │
 └──────────┘                                 └──────────┘
```

## What it does

- **Any file, as raw bytes.** The extension and MIME type never influence
  how a byte is transferred.
- **Integrity you can check.** Every 4 MiB chunk is BLAKE3-hashed and verified
  by the receiver *before* it is written. The whole file is hashed again at
  the end; success is only reported when it matches.
- **Resume.** Kill the process, lose the Wi-Fi, reboot either side — the
  transfer picks up from verified chunks and never re-sends them.
- **Names survive.** Unicode names, deep trees, empty files and >4 GiB files
  all work. Names that are illegal on the receiving OS are renamed visibly and
  logged, never dropped.
- **Strangers cannot push to you.** A 6-digit code, bound to a PAKE, gates
  every transfer.

## What it does not do

- It does not work across networks, over the internet, or through a relay.
- It does not encrypt payload bytes in v1 (see [`docs/SECURITY.md`](docs/SECURITY.md)).
  Integrity and authenticity are guaranteed; confidentiality on the LAN is not.
- iOS is out of scope.

## Platform support

| Platform | Status | Notes |
| --- | --- | --- |
| Windows 10 22H2 / 11, x64 + arm64 | supported | |
| macOS 13+, Apple Silicon + Intel | supported | universal binary |
| Linux (Ubuntu LTS, Fedora), x86_64 + aarch64 | supported | static musl builds |
| Android 8.0+ (API 26), arm64-v8a + x86_64 | supported | Jetpack Compose |
| iOS | out of scope | |

Per-cell verification status — including which combinations still need a
physical device — is recorded in [`docs/TEST_MATRIX.md`](docs/TEST_MATRIX.md).

## Install

### Prebuilt binaries

**[All releases →](../../releases)** · current: **v0.1.0-beta.1**

> Links to `/releases`, not `/releases/latest`, on purpose: GitHub's "latest"
> endpoint deliberately excludes pre-releases, so a beta linked that way 404s.

| Your machine | File |
| --- | --- |
| Windows x64 (most PCs) | `mwri-drop-windows-x64.zip` |
| Windows on ARM | `mwri-drop-windows-arm64.zip` |
| macOS (Intel **or** Apple Silicon) | `mwri-drop-universal-apple-darwin.tar.gz` |
| Linux x86_64 (any distro) | `mwri-drop-x86_64-unknown-linux-musl.tar.gz` |
| Linux aarch64 | `mwri-drop-aarch64-unknown-linux-musl.tar.gz` |
| Android 8.0+ | the `.apk` |

The most recent published beta (beta.3) predates the native application: its
archives contain the CLI only. Build the app from source as shown below until the
next release includes it.

Each archive holds a single `mwri-drop` binary. Linux builds are static musl,
so they run on any distribution without matching a glibc version. Windows
builds link the C runtime statically too, so they start on a machine with no
Visual C++ redistributable ([details](docs/RELEASE.md)).

**The beta is not signed by anyone you can verify.** Windows SmartScreen warns
that the `.exe` is unsigned — *More info → Run anyway*. macOS Gatekeeper blocks
the first launch: right-click → *Open*, or
`xattr -d com.apple.quarantine ./mwri-drop`. The Android APK is debug-signed.
None of this is a bug; all of it is stated in the release notes.

### From source

Requires Rust 1.75 or newer.

```bash
git clone https://github.com/khode-mwri/mwri-drop
cd mwri-drop
cargo build --release -p mwri_drop_app -p mwri_drop_cli
# binaries: target/release/mwri-drop-app  and  target/release/mwri-drop
```

The desktop application needs the usual GUI development packages on Linux
(X11/Wayland headers, `libxkbcommon-dev`, Mesa headers); the CLI needs nothing.
`cargo build --release -p mwri_drop_app` alone builds just the window.

Linux static build (musl):

```bash
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl -p mwri_drop_cli
```

## Usage

### The application

`mwri-drop-app` is a native window on Windows, macOS and Linux — not a web page
served to a browser, and not a terminal. Start it and you are looking at it:

```
mwri-drop-app
```

It is bilingual: **Persian (right-to-left) and English**, switchable at runtime,
with the choice remembered. Both are complete translations, not partial ones.

- **Receive** — a large pairing code, a scannable QR, the address, and a
  confirmation prompt that lists every incoming file and the total size before a
  single byte is written to disk.
- **Send** — native file and folder pickers, automatic receiver discovery,
  the pairing-code field, and progress with throughput and time remaining.
- **Activity** — every step of the session in a timestamped log.
- **Settings** — save folder, port, streams, transport, auto-accept, symlinks;
  kept between runs.

Dark and light themes. The engine is shared with the CLI below, so the two
cannot disagree about anything that goes over the wire.

### Receive

```bash
mwri-drop receive --out ~/Downloads
```

The receiver prints its address, a 6-digit pairing code and a QR code:

```
mwri-drop receiver
  address: 192.168.1.42:47820
  pairing code: 481905

  ████  ██    ████ ...
```

It advertises itself over mDNS (`_mwridrop._tcp.local`) so a sender on the
same network can find it automatically.

It keeps serving: after each finished transfer it prints
`Ready for the next transfer...` and stays listening, with the same pairing
code, until you press Ctrl-C. A second send does not need a fresh code or a
restarted receiver.

### Send

```bash
# discover the receiver automatically
mwri-drop send ./holiday-videos

# or point straight at it
mwri-drop send ./backup.tar --to 192.168.1.42:47820
```

The sender asks for the code, shows progress and a live throughput figure, and
reports success only after the receiver confirms the whole-file hash.

### Flags

| Flag | Applies to | Meaning |
| --- | --- | --- |
| `--out <dir>` | receive | destination directory (default: `.`) |
| `--yes` | receive | accept without the interactive file-list confirmation |
| `--port <n>` | receive | listen port (default `47820`) |
| `--to <host:port>` | send | skip discovery |
| `--code <digits>` | send | supply the pairing code non-interactively |
| `--streams <n>` | both | parallel data streams (default 4) |
| `--transport tcp\|quic` | both | `tcp` is the default; QUIC works and is benchmarked, see below |
| `--follow-symlinks` | send | send symlink targets instead of skipping them |
| `--json` | both | machine-readable output |

## How it works

A single control connection carries the handshake, the manifest and the final
verification. N data connections carry disjoint sets of chunks, so one slow
stream cannot stall the transfer.

1. **Discover.** mDNS, or a QR code, or a typed `host:port`.
2. **Pair.** Both sides show/enter the same 6-digit code. SPAKE2 turns it into
   a session key without ever putting the code on the wire; confirmation tags
   prove both sides derived the same key.
3. **Manifest.** The sender describes every file: relative path, size, mtime,
   mode, chunk count, whole-file BLAKE3.
4. **Confirm.** The receiver shows the file list and total size and asks.
   It also refuses up front if the destination filesystem cannot hold a file.
5. **Transfer.** Chunks stream over the data connections. Each carries its own
   BLAKE3 digest; a bad chunk is re-requested individually.
6. **Verify and rename.** The receiver checks the whole-file hash and only then
   renames `name.mwridrop-partial` to its final name, atomically.

Full details, including the byte layout of every frame and the protocol test
vectors, are in [`docs/PROTOCOL.md`](docs/PROTOCOL.md).

## Security model, in one paragraph

The pairing code is a low-entropy secret; SPAKE2 makes an off-line guess
useless and limits an active attacker to one guess per connection. Payload
integrity is BLAKE3 per chunk and per file. Payload confidentiality is **not**
provided in v1: someone who can passively capture the LAN traffic can read
the bytes you send. Read [`docs/SECURITY.md`](docs/SECURITY.md) before sending
anything you would not put on a shared network.

## Benchmarks

Loopback numbers are **sanity checks only** — they measure this machine, not
Wi-Fi. Measured on Windows 11 x64, Intel i5-11400H, 256 MiB incompressible
payload, release build:

| Scenario | Transport | Streams | Throughput | Integrity |
| --- | --- | ---: | ---: | --- |
| loopback, Windows x64 | TCP | 1 | 211.6 MB/s | SHA-256 match |
| loopback, Windows x64 | TCP | 4 | 199.1 MB/s | SHA-256 match |
| loopback, Windows x64 | TCP | 8 | 165.5 MB/s | SHA-256 match |
| loopback, **4.3 GiB file** | TCP | 4 | **279 MB/s** | SHA-256 match, 14.7 s |
| loopback, **10,000 files** | TCP | 4 | ~95 files/s | all verified, 105.7 s |
| real Wi-Fi | — | — | _needs two devices_ | see `docs/MANUAL_TEST.md` |

On loopback more streams is *slower*: the bottleneck is CPU and lock contention
rather than the link. Real Wi-Fi has the opposite profile, which is why the
protocol supports N streams — but the default of 4 is justified by the Wi-Fi
measurement in [`docs/MANUAL_TEST.md`](docs/MANUAL_TEST.md) §9, not by these
numbers. Full detail in [`docs/BENCHMARKS.md`](docs/BENCHMARKS.md).

## Known limitations

- **No payload encryption in v1.** Integrity yes, confidentiality no.
- **QUIC is behind a flag and is not the default.** It works and is tested,
  but measured 88.6 MB/s against TCP's 199.1 on loopback, so it has to earn
  default status on real Wi-Fi before that changes.
- **AP isolation** (common on guest networks) blocks all device-to-device
  traffic. Nothing on our side can work around a router that forbids it.
- **FAT32 destinations** cannot hold a file over 4 GiB; the receiver refuses
  before starting and says why.
- **Android emulator** sits behind NAT, so desktop↔emulator cells are marked
  `emulator-limited` in the test matrix and are verified on a real device by
  the manual checklist instead.
- **Windows long paths**: every destination path, including the
  `.mwridrop-partial` sidecar, is kept under the 260-character `MAX_PATH` —
  always, whether or not the machine has enabled long paths. Directory
  components that would not fit are shortened with a short hash suffix (so two
  long sibling folders never merge) and the rename is reported. The alternative
  was writing a file that exists but that Explorer and most Windows APIs cannot
  open.

## Repository layout

```
crates/mwri_drop_core   protocol library — framing, chunking, hashing, resume, paths
crates/mwri_drop_app    native desktop application (Iced), Persian + English
crates/mwri_drop_cli    desktop CLI (Windows, macOS, Linux)
crates/mwri_drop_ffi    UniFFI bindings for Android
android/                Kotlin + Jetpack Compose app
vendor/iced_graphics/   patched iced_graphics: RTL text alignment fix (see its README)
fuzz/                   cargo-fuzz targets
bench/                  benchmark scripts
tests/interop/          cross-implementation tests
docs/                   protocol, security, test matrix, bug log, manual checklist
```

## Testing

```bash
cargo test --workspace          # unit + property + loopback integration
cargo clippy -- -D warnings
cargo fmt --check
cargo audit                     # dependency advisories
```

The desktop application has a headless preview renderer, which draws the real
window with the CPU backend and writes PNGs — useful for reviewing layout and
right-to-left text without a display:

```bash
MWRI_PREVIEW_DIR=preview cargo test -p mwri_drop_app --bin mwri-drop-app \
    render_preview -- --ignored --nocapture
```

Fuzzing and fault injection run in CI; see
[`docs/TEST_MATRIX.md`](docs/TEST_MATRIX.md) for what is verified where.

## License

MIT. See [LICENSE](LICENSE).
