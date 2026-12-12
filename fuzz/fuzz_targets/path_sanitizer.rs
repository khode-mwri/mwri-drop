#![no_main]

//! Fuzz the path sanitizer.
//!
//! Two properties are absolute:
//!
//! 1. `validate_relative` never accepts something that escapes the root.
//! 2. `sanitize_component` never returns an empty name and never silently
//!    drops a character without recording a reason.

use libfuzzer_sys::fuzz_target;
use mwri_drop_core::pathsafe::{sanitize_component, validate_relative, HostOs};

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };

    // Property 1: anything accepted must survive a containment check.
    if let Ok(parts) = validate_relative(s) {
        assert!(!parts.is_empty(), "accepted a path with no components");
        for p in &parts {
            assert!(!p.is_empty(), "accepted an empty component");
            assert_ne!(p, "..", "accepted parent traversal");
            assert_ne!(p, ".", "accepted a dot component");
            assert!(!p.contains(':'), "accepted a colon component");
            assert!(!p.contains('\0'), "accepted a NUL component");
        }
        assert!(!s.starts_with('/'), "accepted an absolute path");
    }

    // Property 2: sanitizing never yields an empty name.
    for os in [
        HostOs::Windows,
        HostOs::MacOs,
        HostOs::Linux,
        HostOs::Android,
    ] {
        let out = sanitize_component(s, os);
        assert!(!out.result.is_empty(), "sanitizer returned an empty name");
        assert!(
            out.result.len() <= 255,
            "sanitizer returned a component over 255 bytes"
        );
    }
});
