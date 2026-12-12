//! Property tests.
//!
//! These state invariants over *arbitrary* input rather than hand-picked
//! examples, which is the only practical way to gain confidence in chunk
//! arithmetic, path sanitizing and collision handling — the three places where
//! a single bad edge case means data loss.

use proptest::prelude::*;

use mwri_drop_core::chunk::ChunkPlan;
use mwri_drop_core::hash::Digest;
use mwri_drop_core::manifest::{FileEntry, Manifest};
use mwri_drop_core::pathsafe::{
    collision_key, sanitize_component, validate_relative, HostOs, NameAllocator,
    MAX_COMPONENT_BYTES,
};

const OSES: [HostOs; 4] = [
    HostOs::Windows,
    HostOs::MacOs,
    HostOs::Linux,
    HostOs::Android,
];

fn any_os() -> impl Strategy<Value = HostOs> {
    prop::sample::select(OSES.to_vec())
}

// ---------------------------------------------------------------- chunking

proptest! {
    /// Chunks tile the file exactly: no gaps, no overlaps, full coverage.
    #[test]
    fn chunks_tile_the_file(size in 0u64..(64u64 << 30), chunk in 1u64..(16u64 << 20)) {
        let plan = ChunkPlan::with_chunk_size(size, chunk);
        let mut covered: u64 = 0;
        let mut cursor: u64 = 0;

        for i in 0..plan.count() {
            let r = plan.range(i).expect("index in range");
            prop_assert_eq!(r.start, cursor, "gap or overlap at chunk {}", i);
            prop_assert!(r.end > r.start, "empty chunk {}", i);
            prop_assert!(r.end <= size, "chunk {} runs past the file end", i);
            covered += r.end - r.start;
            cursor = r.end;
        }

        prop_assert_eq!(cursor, size);
        prop_assert_eq!(covered, size);
    }

    /// The number of chunks is exactly ceil(size / chunk), and 0 for an empty file.
    #[test]
    fn chunk_count_is_ceil(size in 0u64..(64u64 << 30), chunk in 1u64..(16u64 << 20)) {
        let plan = ChunkPlan::with_chunk_size(size, chunk);
        let expected = if size == 0 { 0 } else { (size - 1) / chunk + 1 };
        prop_assert_eq!(plan.count(), expected);
    }

    /// `index_of` inverts `range` for every offset inside the file.
    #[test]
    fn index_of_inverts_range(size in 1u64..(8u64 << 30), chunk in 1u64..(4u64 << 20), which in 0usize..8) {
        let plan = ChunkPlan::with_chunk_size(size, chunk);
        let n = plan.count();
        if n == 0 {
            return Ok(());
        }
        let idx = (which as u64) % n;
        let r = plan.range(idx).unwrap();
        prop_assert_eq!(plan.index_of(r.start), Some(idx));
        prop_assert_eq!(plan.index_of(r.end - 1), Some(idx));
    }
}

// ---------------------------------------------------------------- manifest

proptest! {
    /// Verifying chunks in any order, with duplicates, yields the same state
    /// and never reports a chunk as both verified and missing.
    #[test]
    fn verified_set_is_order_insensitive(
        chunk_count in 0u64..600,
        marks in prop::collection::vec(0u32..700, 0..800),
    ) {
        let mut e = FileEntry::new("f".into(), chunk_count * 4 * 1024 * 1024, Digest::empty());
        e.chunk_count = chunk_count;
        e.verified.clear();

        for m in &marks {
            e.mark_verified(*m);
        }
        e.prune();

        let missing = e.missing();
        // No index may be both verified and missing.
        for v in &e.verified {
            prop_assert!(!missing.contains(v));
        }
        // Verified + missing accounts for every chunk exactly once.
        prop_assert_eq!(e.verified.len() + missing.len(), chunk_count as usize);

        // Order of marking does not matter.
        let mut other = e.clone();
        other.verified.reverse();
        other.prune();
        prop_assert_eq!(other.verified, e.verified.clone());
    }

    /// A manifest survives a JSON round trip with identical content.
    #[test]
    fn manifest_roundtrip(names in prop::collection::vec("[a-zA-Z0-9_./-]{1,40}", 0..30)) {
        let mut m = Manifest::new("tid".into());
        for n in &names {
            let mut e = FileEntry::new(n.clone(), 1024, Digest::empty());
            e.mark_verified(0);
            m.files.push(e);
        }
        let json = m.to_json().expect("serialize");
        let back = Manifest::from_json(&json).expect("parse");
        prop_assert_eq!(back, m);
    }
}

// ------------------------------------------------------------------- paths

proptest! {
    /// A sanitized name is never empty, never over the byte limit, and is
    /// always usable as a single path component.
    #[test]
    fn sanitize_always_yields_a_usable_component(name in ".{0,600}", os in any_os()) {
        let out = sanitize_component(&name, os);
        prop_assert!(!out.result.is_empty(), "empty result for {:?}", name);
        prop_assert!(out.result.len() <= MAX_COMPONENT_BYTES);
        prop_assert!(!out.result.contains('/'));
        prop_assert!(!out.result.contains('\0'));
        if os == HostOs::Windows {
            prop_assert!(!out.result.contains('\\'));
            prop_assert!(!out.result.contains(':'));
            prop_assert!(!out.result.contains('*'));
            prop_assert!(!out.result.contains('?'));
            prop_assert!(!out.result.ends_with(' '));
            prop_assert!(!out.result.ends_with('.'));
        }
    }

    /// Sanitizing an already-sanitized name changes nothing (idempotence).
    /// Without this, a rename could cascade forever.
    #[test]
    fn sanitize_is_idempotent(name in ".{0,200}", os in any_os()) {
        let once = sanitize_component(&name, os).result;
        let twice = sanitize_component(&once, os);
        prop_assert_eq!(twice.result, once);
        prop_assert!(twice.reasons.is_empty(), "second pass renamed again: {:?}", twice.reasons);
    }

    /// The allocator never hands out two names that collide under the
    /// destination OS's comparison rules.
    #[test]
    fn allocator_never_collides(names in prop::collection::vec("[a-zA-Z0-9 ]{1,12}", 1..40), os in any_os()) {
        let mut alloc = NameAllocator::new(os);
        let mut issued = Vec::new();
        for n in &names {
            let (got, _) = alloc.allocate(n);
            let key = collision_key(&got, os);
            prop_assert!(!issued.contains(&key), "allocator issued {:?} twice", got);
            issued.push(key);
        }
    }

    /// Any path accepted by `validate_relative` is relative, component-safe and
    /// cannot walk upward.
    #[test]
    fn accepted_paths_are_contained(p in ".{0,200}") {
        if let Ok(parts) = validate_relative(&p) {
            prop_assert!(!parts.is_empty());
            for c in &parts {
                prop_assert!(!c.is_empty());
                prop_assert_ne!(c.as_str(), "..");
                prop_assert_ne!(c.as_str(), ".");
                prop_assert!(!c.contains('\0'));
            }
        }
    }
}

// ------------------------------------------------------------------ hashing

proptest! {
    /// Different bytes never share a digest, and the same bytes always do.
    #[test]
    fn digest_distinguishes_inputs(a in prop::collection::vec(any::<u8>(), 0..4096),
                                  b in prop::collection::vec(any::<u8>(), 0..4096)) {
        let da = Digest::of(&a);
        let db = Digest::of(&b);
        if a == b {
            prop_assert_eq!(da, db);
        } else {
            prop_assert_ne!(da, db);
        }
    }

    /// Hex encoding round-trips for every digest.
    #[test]
    fn digest_hex_roundtrip(bytes in prop::collection::vec(any::<u8>(), 0..1024)) {
        let d = Digest::of(&bytes);
        prop_assert_eq!(Digest::from_hex(&d.to_hex()).unwrap(), d);
    }
}
