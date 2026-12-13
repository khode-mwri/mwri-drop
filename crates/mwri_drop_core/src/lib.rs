//! # mwri-drop core
//!
//! The protocol library behind every mwri-drop client. No UI code lives here:
//! the desktop CLI and the Android app are both thin layers over this crate,
//! which is what makes wire compatibility between them a build-time property
//! rather than a promise.
//!
//! Layout:
//! - [`frame`] — versioned, length-prefixed framing with a header checksum
//! - [`chunk`] — u64 chunk arithmetic for multi-GB files
//! - [`hash`] — BLAKE3 per chunk and per file
//! - [`manifest`] — the sidecar that makes resume safe
//! - [`pathsafe`] — path rejection and destination name handling
//! - [`vectors`] — protocol test vectors, shared by Rust and Android
//! - [`handshake`] — PAKE pairing bound to the 6-digit code
//! - [`transfer`] — the transfer engine (TCP parallel streams, QUIC)

#![forbid(unsafe_op_in_unsafe_fn)]
#![warn(missing_debug_implementations)]

pub mod chunk;
pub mod crc32c;
pub mod discovery;
pub mod error;
pub mod frame;
pub mod handshake;
pub mod hash;
pub mod manifest;
pub mod pathsafe;
pub mod quic;
pub mod transfer;
pub mod vectors;

pub use error::{Error, Result};
pub use frame::{Frame, FrameType, CHUNK_SIZE, MAX_PAYLOAD, PROTO_MAJOR, PROTO_MINOR};

/// Which platform this build runs on, as it appears on the wire.
pub fn platform_tag() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "android") {
        "android"
    } else {
        "linux"
    }
}

/// Version string of this build, shown in `--version` and in the handshake.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Service type advertised over mDNS, per spec.
pub const MDNS_SERVICE: &str = "_mwridrop._tcp.local";

/// Default TCP port. Chosen high and uncommon so it is unlikely to collide.
pub const DEFAULT_PORT: u16 = 47820;
