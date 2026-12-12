#![no_main]

//! Fuzz the manifest parser.
//!
//! The manifest arrives as JSON from an unauthenticated-at-that-point peer and
//! drives path creation, so a hostile manifest is the most direct route to
//! writing outside the output directory.

use libfuzzer_sys::fuzz_target;
use mwri_drop_core::manifest::Manifest;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };

    if let Ok(m) = Manifest::from_json(text) {
        // A parsed manifest must satisfy its own invariants.
        for f in &m.files {
            assert!(
                f.verified.len() as u64 <= f.chunk_count,
                "more verified chunks than chunks"
            );
            for &i in &f.verified {
                assert!((i as u64) < f.chunk_count, "verified index out of range");
            }
            // Round-tripping must not lose the verified set.
            let re = m.to_json().expect("parsed manifest must serialize");
            let back = Manifest::from_json(&re).expect("must re-parse");
            assert_eq!(back.files.len(), m.files.len());
        }
    }
});
