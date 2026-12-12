#![no_main]

//! Fuzz the frame decoder.
//!
//! Invariants that must hold for *any* input, including a hostile one:
//!
//! 1. No panic, ever — a malformed frame is an `Err`, not a crash.
//! 2. No allocation proportional to an attacker-controlled length. A header
//!    claiming 4 GiB must be rejected by the length check *before* the buffer
//!    is created; a crash here is a memory-exhaustion bug.
//! 3. Anything that decodes must re-encode to the identical bytes, or the
//!    encoder and decoder disagree and the wire format is ambiguous.

use libfuzzer_sys::fuzz_target;
use mwri_drop_core::frame::{decode_header, Frame, HEADER_LEN};

fuzz_target!(|data: &[u8]| {
    // Header-only path: exactly what a peer controls before we allocate.
    if data.len() >= HEADER_LEN {
        let mut hbuf = [0u8; HEADER_LEN];
        hbuf.copy_from_slice(&data[..HEADER_LEN]);

        if let Ok((hdr, _crc)) = decode_header(&hbuf) {
            // The decoder promised this length is within limits; verify it.
            assert!(
                hdr.payload_len as u64 <= mwri_drop_core::frame::MAX_PAYLOAD,
                "decoder accepted an out-of-range payload length"
            );
            assert!(
                hdr.payload_len as u64 <= hdr.frame_type.max_payload(),
                "decoder accepted a payload over the per-type limit"
            );
        }
    }

    // Full-frame path.
    //
    // Round-tripping is only a valid assertion because `from_bytes` rejects a
    // header whose major version is not ours: re-encoding always stamps the
    // current major, so accepting a foreign one would make the assertion lie.
    // The fuzzer found exactly that (a header with major 27210) before the
    // decoder was tightened.
    if let Ok(frame) = Frame::from_bytes(data) {
        let re = frame.to_bytes().expect("a decoded frame must re-encode");
        assert_eq!(re, data, "round-trip changed the bytes");
    }
});
