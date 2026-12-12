# Changelog

All notable changes are recorded here. This project follows
[Semantic Versioning](https://semver.org/); the wire protocol has its own major
version, documented in [`docs/PROTOCOL.md`](docs/PROTOCOL.md).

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
  Wi-Fi network binding, MediaStore publishing, share-intent intake).
- CI for Windows, macOS (Intel + Apple Silicon), Linux (Ubuntu, Fedora,
  x86_64 + aarch64, static musl), Android, plus fuzz, fault injection,
  sanitizers, Miri, `cargo audit` and `cargo deny`.
- Benchmarks: data generation, loopback sanity checks, and a real-Wi-Fi script
  that prints a table to paste back.
- Documentation: protocol, security threat model, Android notes, test matrix,
  manual checklist, bug log.

### Known gaps

- QUIC (`--transport quic`) parses but is not implemented; it has not been
  benchmarked on real Wi-Fi and must not become the default until it is.
- Zero-copy paths (`sendfile`, `TransmitFile`) are not implemented; buffered
  reads are used everywhere, including desktop.
- The Android app has not been built or run in the development environment
  used for this work; CI is the first place it compiles.
- Real Wi-Fi throughput numbers require two physical devices and are still
  pending — see [`docs/MANUAL_TEST.md`](docs/MANUAL_TEST.md).

## [0.1.0] — unreleased

First version. Not yet published.
