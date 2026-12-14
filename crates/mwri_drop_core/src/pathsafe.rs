//! Path safety and receive-side name handling.
//!
//! Two separate jobs live here:
//!
//! 1. **Rejecting hostile paths.** Anything absolute, anything containing
//!    `..`, drive prefixes, UNC paths or root prefixes is refused outright.
//!    A receiver must never be talked into writing outside its output dir.
//!
//! 2. **Making hostile *names* survive.** A file named `CON` or `a:b?c` is
//!    perfectly legal on Linux and cannot be created on Windows. The rule is
//!    always the same: **keep the file, rename it visibly, log the rename.**
//!    Nothing is ever dropped silently.
//!
//! Collision handling is deliberately case- and normalization-aware, because
//! `File.txt` and `file.txt` are two files on Linux but one on Windows and
//! macOS, and `é` has two encodings (NFC/NFD) that look identical.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization;

use crate::error::{Error, Result};

/// Which rules the *receiving* machine plays by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostOs {
    Windows,
    MacOs,
    Linux,
    /// Android is Linux-like (ext4/f2fs) for names, but MediaStore adds its own layer.
    Android,
}

impl HostOs {
    /// The OS this binary is running on.
    pub const fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            HostOs::Windows
        }
        #[cfg(target_os = "macos")]
        {
            HostOs::MacOs
        }
        #[cfg(target_os = "android")]
        {
            HostOs::Android
        }
        #[cfg(all(
            not(target_os = "windows"),
            not(target_os = "macos"),
            not(target_os = "android")
        ))]
        {
            HostOs::Linux
        }
    }

    /// Windows and macOS default filesystems compare names case-insensitively.
    pub const fn is_case_insensitive(self) -> bool {
        matches!(self, HostOs::Windows | HostOs::MacOs)
    }

    /// macOS APFS/HFS+ normalize names; Linux and Android do not.
    pub const fn normalizes_unicode(self) -> bool {
        matches!(self, HostOs::MacOs)
    }
}

/// One reason a name had to be changed, kept for the log entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RenameReason {
    IllegalChar {
        ch: char,
        replaced_with: char,
    },
    ReservedDeviceName {
        name: String,
    },
    TrailingDotOrSpace,
    Empty,
    TooLong {
        from: usize,
        to: usize,
    },
    ControlChar {
        ch: char,
    },
    Collision {
        against: String,
    },
    /// The projected *whole path* would have exceeded Windows' `MAX_PATH`, so a
    /// directory component (or the file name) was shortened. Not the same
    /// problem as `TooLong`, which is about one component of 255 bytes.
    PathTooLong {
        from: usize,
        to: usize,
    },
}

impl std::fmt::Display for RenameReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RenameReason::IllegalChar { ch, replaced_with } => {
                write!(
                    f,
                    "illegal character {ch:?} replaced with {replaced_with:?}"
                )
            }
            RenameReason::ReservedDeviceName { name } => {
                write!(f, "reserved device name {name:?}")
            }
            RenameReason::TrailingDotOrSpace => f.write_str("trailing dot or space"),
            RenameReason::Empty => f.write_str("empty name"),
            RenameReason::TooLong { from, to } => write!(f, "name too long ({from} -> {to} bytes)"),
            RenameReason::ControlChar { ch } => write!(f, "control character {ch:?}"),
            RenameReason::Collision { against } => write!(f, "collides with {against:?}"),
            RenameReason::PathTooLong { from, to } => write!(
                f,
                "path exceeds Windows MAX_PATH of {} (shortened {from} -> {to} bytes)",
                WINDOWS_MAX_PATH
            ),
        }
    }
}

/// Outcome of sanitizing one path component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sanitized {
    pub original: String,
    pub result: String,
    pub reasons: Vec<RenameReason>,
}

impl Sanitized {
    pub fn changed(&self) -> bool {
        !self.reasons.is_empty() && self.original != self.result
    }
}

/// Windows device names, reserved with or without an extension.
const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Characters Windows forbids in a file name.
const WINDOWS_ILLEGAL: &[char] = &[':', '*', '?', '"', '<', '>', '|'];

/// Replacement for illegal characters — visually distinct, legal everywhere.
const REPLACEMENT: char = '_';

/// Maximum single-component length on common filesystems (bytes).
pub const MAX_COMPONENT_BYTES: usize = 255;

/// Windows `MAX_PATH`: the ceiling the Win32 path APIs enforce unless the
/// machine has opted into long paths.
pub const WINDOWS_MAX_PATH: usize = 260;

/// Room kept for the longest sidecar written next to a receiving file
/// (`.mwridrop-manifest.json`). The partial file and its manifest are created
/// *before* the rename, so they — not the final name — are what a too-long path
/// breaks first.
pub const WINDOWS_SIDECAR_RESERVE: usize = 23;

/// Longest final path we allow on Windows: `MAX_PATH` minus the terminating NUL
/// and the sidecar reserve.
pub const WINDOWS_MAX_FINAL_PATH: usize = WINDOWS_MAX_PATH - 1 - WINDOWS_SIDECAR_RESERVE;

/// Room a file name always gets when a path has to be shortened. Small on
/// purpose: the directory components carry the structure, the file name only
/// has to stay recognisable.
const WINDOWS_FILE_NAME_RESERVE: usize = 32;

/// A shortened directory component is never cut below this many bytes.
const MIN_SHORTENED_COMPONENT: usize = 8;

fn is_windows_reserved(name: &str) -> Option<&'static str> {
    // Windows compares the *stem* (text before the first dot) and ignores
    // trailing spaces/dots, so "CON.txt" and "CON " are both reserved.
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches([' ', '.']);
    let upper = stem.to_ascii_uppercase();
    WINDOWS_RESERVED.iter().find(|r| **r == upper).copied()
}

/// Sanitize a single path component for the destination OS.
///
/// Never returns an empty string and never returns a name that differs from
/// `original` without a matching entry in `reasons`.
pub fn sanitize_component(name: &str, os: HostOs) -> Sanitized {
    let original = name.to_string();
    let mut reasons = Vec::new();
    let mut out = String::with_capacity(name.len());

    for ch in name.chars() {
        let illegal = match os {
            HostOs::Windows => {
                WINDOWS_ILLEGAL.contains(&ch) || (ch as u32) < 0x20 || ch == '\\' || ch == '/'
            }
            // macOS forbids '/' and NUL; NUL cannot appear in a Rust &str anyway.
            HostOs::MacOs => ch == '/',
            HostOs::Linux | HostOs::Android => ch == '/' || ch == '\0',
        };

        if (ch as u32) < 0x20 {
            // Control characters are a log-injection and UI hazard everywhere.
            reasons.push(RenameReason::ControlChar { ch });
            out.push(REPLACEMENT);
            continue;
        }

        if illegal {
            reasons.push(RenameReason::IllegalChar {
                ch,
                replaced_with: REPLACEMENT,
            });
            out.push(REPLACEMENT);
        } else {
            out.push(ch);
        }
    }

    if os == HostOs::Windows {
        windows_cleanup(&mut out, &mut reasons);
    }

    // Truncation comes last for length, but the Windows rules must run *again*
    // afterwards: cutting a long name can leave a trailing dot, and in
    // principle can leave a stem that is a device name. A property test found
    // exactly that (a 300-byte name truncated to a trailing '.').
    if out.len() > MAX_COMPONENT_BYTES {
        let original_len = out.len();
        out = truncate_preserving_extension(&out, MAX_COMPONENT_BYTES);
        reasons.push(RenameReason::TooLong {
            from: original_len,
            to: out.len(),
        });

        if os == HostOs::Windows {
            windows_cleanup(&mut out, &mut reasons);
        }
    }

    if out.is_empty() {
        reasons.push(RenameReason::Empty);
        out.push(REPLACEMENT);
    }

    // Final guard so the post-truncation cleanup above can never exceed the cap.
    if out.len() > MAX_COMPONENT_BYTES {
        out = truncate_on_boundary(&out, MAX_COMPONENT_BYTES);
    }

    Sanitized {
        original,
        result: out,
        reasons,
    }
}

/// Windows drops trailing dots and spaces silently, and reserves device names
/// with or without an extension. Both must be applied whenever the name
/// changes, including after truncation.
fn windows_cleanup(s: &mut String, reasons: &mut Vec<RenameReason>) {
    let trimmed = s.trim_end_matches([' ', '.']);
    if trimmed.len() != s.len() {
        reasons.push(RenameReason::TrailingDotOrSpace);
        *s = trimmed.to_string();
    }

    if let Some(reserved) = is_windows_reserved(s) {
        reasons.push(RenameReason::ReservedDeviceName {
            name: reserved.to_string(),
        });
        s.insert(0, REPLACEMENT);
    }
}

/// Truncate on a char boundary, keeping the extension when there is one.
fn truncate_preserving_extension(name: &str, max_bytes: usize) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 32 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };

    let budget = max_bytes.saturating_sub(ext.len());
    if budget == 0 {
        // Absurdly long extension: keep the extension only, truncated.
        return truncate_on_boundary(name, max_bytes);
    }
    let mut stem_trunc = truncate_on_boundary(stem, budget);
    if stem_trunc.is_empty() {
        stem_trunc.push(REPLACEMENT);
    }
    format!("{stem_trunc}{ext}")
}

fn truncate_on_boundary(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

/// FNV-1a over the string's bytes.
///
/// Used only to keep shortened names distinct. It is deliberately not the
/// protocol's BLAKE3: this is a naming detail, and a 32-bit value is plenty to
/// tell two long directory names apart in one tree.
fn short_hash(s: &str) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for b in s.as_bytes() {
        h ^= *b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    h
}

/// Shorten one path component to at most `max_bytes`, keeping it *distinct*.
///
/// Plain truncation would merge two directories that share a 40-byte prefix
/// (`.../holiday-photos-2019` and `.../holiday-photos-2020`), which silently
/// puts files in the wrong folder. A six-hex-digit hash of the full name keeps
/// them apart, and the `~` marks the name as generated rather than sent.
pub fn shorten_component(name: &str, max_bytes: usize) -> String {
    if name.len() <= max_bytes {
        return name.to_string();
    }
    // "~" + 6 hex digits.
    const SUFFIX_LEN: usize = 7;
    if max_bytes <= SUFFIX_LEN + 1 {
        return truncate_on_boundary(name, max_bytes);
    }

    let suffix = format!("~{:06x}", short_hash(name) & 0x00ff_ffff);
    let keep = max_bytes - SUFFIX_LEN;
    let mut stem = truncate_on_boundary(name, keep);
    if stem.is_empty() {
        stem.push(REPLACEMENT);
    }
    // Trailing dots and spaces are silently dropped by Windows; never leave one.
    while stem.ends_with([' ', '.']) {
        stem.pop();
    }
    if stem.is_empty() {
        stem.push(REPLACEMENT);
    }
    format!("{stem}{suffix}")
}

/// Length of the absolute path an output directory will really have.
///
/// `MAX_PATH` applies to the resolved path, so a relative `--out .` has to be
/// measured from the current directory. Falls back to the given path when the
/// current directory cannot be read.
pub fn projected_path_len(dir: &Path) -> usize {
    let abs = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|c| c.join(dir))
            .unwrap_or_else(|_| dir.to_path_buf())
    };
    abs.to_string_lossy().len()
}

/// How long each directory component may be so every path in a transfer stays
/// inside [`WINDOWS_MAX_FINAL_PATH`].
///
/// Returns `usize::MAX` when nothing has to be shortened (always, off Windows).
/// One cap is chosen for the whole transfer rather than a per-file allowance:
/// two files in the same folder must stay in the same folder, so a component's
/// shortened form can depend only on the component itself.
pub fn windows_dir_component_cap(paths: &[&str], dir_len: usize) -> Result<usize> {
    let limit = WINDOWS_MAX_FINAL_PATH;
    // Everything is measured below `<dir>\`.
    let fixed = dir_len + 1 + 1 + WINDOWS_FILE_NAME_RESERVE;

    // Sanitizing is idempotent, so the lengths here are the real ones; the
    // paths are built again file by file when the plan is assembled.
    let mut dirs: Vec<Vec<String>> = Vec::with_capacity(paths.len());
    for rel in paths {
        let Ok(comps) = validate_relative(rel) else {
            // An unusable path is refused later, with a better error than this
            // helper could give.
            continue;
        };
        let n = comps.len();
        dirs.push(
            comps[..n.saturating_sub(1)]
                .iter()
                .map(|c| sanitize_component(c, HostOs::Windows).result)
                .collect(),
        );
    }

    // Every single file has to fit; the budget is per path, not shared.
    let fits = |cap: usize| dirs.iter().all(|d| fixed + dir_len_of(d, cap) <= limit);

    if fits(MAX_COMPONENT_BYTES) {
        return Ok(usize::MAX);
    }
    if !fits(MIN_SHORTENED_COMPONENT) {
        return Err(Error::UnsafePath(format!(
            "destination path is too deep for Windows: {} bytes of output directory plus \
             {} levels of subdirectories leave no room for a {WINDOWS_MAX_PATH}-byte path; \
             choose a shorter destination",
            dir_len,
            dirs.iter().map(Vec::len).max().unwrap_or(0),
        )));
    }

    // Monotone in `cap`, so binary-search the largest cap that still fits:
    // shorten as little as possible.
    let (mut lo, mut hi) = (MIN_SHORTENED_COMPONENT, MAX_COMPONENT_BYTES);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if fits(mid) {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Ok(lo)
}

/// Bytes taken by a component chain, one separator each, capped per component.
fn dir_len_of(dirs: &[String], cap: usize) -> usize {
    dirs.iter().map(|d| d.len().min(cap) + 1).sum()
}

/// The key used to decide whether two names collide.
///
/// Case folding covers Windows/macOS case-insensitivity; NFC normalization
/// covers the `é` vs `e\u{301}` trap so two distinct source files can never
/// resolve to one destination file.
pub fn collision_key(name: &str, os: HostOs) -> String {
    let normalized: String = if os.normalizes_unicode() || os.is_case_insensitive() {
        // Always normalize to NFC for the key: an NFD and an NFC name must
        // collide on every OS so we never silently overwrite one with the other.
        name.nfc().collect()
    } else {
        name.to_string()
    };

    if os.is_case_insensitive() {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

/// Rejects any relative path that could escape the output directory.
///
/// Accepts both `/` and `\` as separators (a Windows sender will send `\`);
/// returns the cleaned component list on success.
pub fn validate_relative(rel: &str) -> Result<Vec<String>> {
    if rel.is_empty() {
        return Err(Error::UnsafePath("empty path".into()));
    }
    if rel.contains('\0') {
        return Err(Error::UnsafePath(format!("NUL byte in path {rel:?}")));
    }

    // UNC: \\server\share or //server/share
    let normalized_seps = rel.replace('\\', "/");
    if normalized_seps.starts_with("//") {
        return Err(Error::UnsafePath(format!("UNC path {rel:?}")));
    }

    // Absolute POSIX path.
    if normalized_seps.starts_with('/') {
        return Err(Error::UnsafePath(format!("absolute path {rel:?}")));
    }

    // Drive-relative ("C:foo") or drive-absolute ("C:\foo" / "C:/foo").
    let bytes = normalized_seps.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && (bytes[0] as char).is_ascii_alphabetic() {
        return Err(Error::UnsafePath(format!("drive prefix in {rel:?}")));
    }

    // A bare "~" or "$HOME" style prefix is not expanded by us; refuse it so
    // nobody assumes it will be.
    if normalized_seps.starts_with('~') {
        return Err(Error::UnsafePath(format!("home-relative path {rel:?}")));
    }

    let mut out = Vec::new();
    for comp in normalized_seps.split('/') {
        match comp {
            "" | "." => continue,
            ".." => {
                return Err(Error::UnsafePath(format!(
                    "parent traversal component in {rel:?}"
                )))
            }
            other => {
                if other.contains(':') {
                    // Alternate data streams / drive tricks on Windows.
                    return Err(Error::UnsafePath(format!(
                        "colon in path component {other:?} of {rel:?}"
                    )));
                }
                out.push(other.to_string());
            }
        }
    }

    if out.is_empty() {
        return Err(Error::UnsafePath(format!(
            "path {rel:?} resolves to nothing"
        )));
    }
    Ok(out)
}

/// Resolve a validated relative path inside `root`, re-checking the result.
///
/// This is belt-and-braces: even if validation above missed something, the
/// joined path must still be lexically inside `root`.
pub fn safe_join(root: &Path, components: &[String]) -> Result<PathBuf> {
    let mut p = root.to_path_buf();
    for c in components {
        if c == ".." || c.contains('/') || c.contains('\\') {
            return Err(Error::UnsafePath(format!(
                "bad component {c:?} after validation"
            )));
        }
        p.push(c);
    }

    // Lexical containment check without touching the filesystem.
    if !p.starts_with(root) {
        return Err(Error::UnsafePath(format!(
            "{} escapes {}",
            p.display(),
            root.display()
        )));
    }
    for comp in p.components() {
        if matches!(comp, Component::ParentDir) {
            return Err(Error::UnsafePath(format!(
                "parent dir in resolved path {}",
                p.display()
            )));
        }
    }
    Ok(p)
}

/// Allocates unique destination names within one directory.
///
/// Tracks case- and normalization-insensitive keys so `File.txt` and
/// `file.txt` arriving in the same folder become `File.txt` and
/// `file (1).txt` rather than one overwriting the other.
#[derive(Debug)]
pub struct NameAllocator {
    os: HostOs,
    used: HashMap<String, String>, // collision key -> chosen name
    /// Existing names found on disk before the transfer started.
    seed_count: usize,
}

impl NameAllocator {
    pub fn new(os: HostOs) -> Self {
        Self {
            os,
            used: HashMap::new(),
            seed_count: 0,
        }
    }

    /// Pre-populate from what is already in the destination directory, so a
    /// resume or a second transfer never clobbers an existing file.
    pub fn seed<I: IntoIterator<Item = String>>(&mut self, names: I) {
        for n in names {
            let key = collision_key(&n, self.os);
            self.used.entry(key).or_insert(n);
            self.seed_count += 1;
        }
    }

    pub fn seed_count(&self) -> usize {
        self.seed_count
    }

    /// Allocate a free name for `desired`, appending ` (n)` before the
    /// extension when needed. Always returns a name, never overwrites.
    pub fn allocate(&mut self, desired: &str) -> (String, Vec<RenameReason>) {
        self.allocate_within(desired, usize::MAX)
    }

    /// As [`NameAllocator::allocate`], but every candidate — including the
    /// collision counters — is kept within `max_bytes`.
    ///
    /// Used on Windows, where the room left for a name depends on how deep the
    /// destination path already is.
    pub fn allocate_within(
        &mut self,
        desired: &str,
        max_bytes: usize,
    ) -> (String, Vec<RenameReason>) {
        let mut reasons = Vec::new();

        // Truncate first: a free name and every collision candidate below must
        // obey the same budget, or "shortened" and "shortened (1)" differ in
        // whether they fit at all.
        let trimmed = if desired.len() > max_bytes {
            let from = desired.len();
            let t = truncate_preserving_extension(desired, max_bytes);
            reasons.push(RenameReason::TooLong { from, to: t.len() });
            Some(t)
        } else {
            None
        };
        let desired = trimmed.as_deref().unwrap_or(desired);

        let key = collision_key(desired, self.os);

        if let std::collections::hash_map::Entry::Vacant(e) = self.used.entry(key.clone()) {
            e.insert(desired.to_string());
            return (desired.to_string(), reasons);
        }

        let (stem, ext) = split_extension(desired);
        for n in 1..=usize::MAX {
            let counter = format!(" ({n})");
            // Keep `stem (n) ext` inside the budget: shorten the stem, never the
            // counter (two files must not collapse to one name) or the extension.
            let allowed = max_bytes.saturating_sub(counter.len() + ext.len());
            let stem = if stem.len() > allowed {
                truncate_on_boundary(stem, allowed.max(1))
            } else {
                stem.to_string()
            };
            let candidate = if ext.is_empty() {
                format!("{stem}{counter}")
            } else {
                format!("{stem}{counter}{ext}")
            };
            let ckey = collision_key(&candidate, self.os);
            if !self.used.contains_key(&ckey) {
                reasons.push(RenameReason::Collision {
                    against: self
                        .used
                        .get(&key)
                        .cloned()
                        .unwrap_or_else(|| desired.to_string()),
                });
                self.used.insert(ckey, candidate.clone());
                return (candidate, reasons);
            }
        }
        unreachable!("usize::MAX candidate names exhausted")
    }
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(0) | None => (name, ""),
        Some(i) => (&name[..i], &name[i..]),
    }
}

/// Filesystem capabilities that decide whether a file can land at all.
#[derive(Debug, Clone, Copy)]
pub struct DestFs {
    pub max_file_size: u64,
    pub is_case_insensitive: bool,
    pub normalizes_unicode: bool,
}

impl DestFs {
    pub const FAT32: DestFs = DestFs {
        max_file_size: 4 * 1024 * 1024 * 1024 - 1, // 4 GiB - 1 byte
        is_case_insensitive: true,
        normalizes_unicode: false,
    };

    pub const NTFS: DestFs = DestFs {
        max_file_size: u64::MAX,
        is_case_insensitive: true,
        normalizes_unicode: false,
    };

    pub const EXT4: DestFs = DestFs {
        max_file_size: u64::MAX,
        is_case_insensitive: false,
        normalizes_unicode: false,
    };

    pub fn fits(&self, file_size: u64) -> Result<()> {
        if file_size > self.max_file_size {
            return Err(Error::DestinationTooSmall {
                needed: file_size,
                reason: format!(
                    "destination filesystem caps a file at {} bytes",
                    self.max_file_size
                ),
            });
        }
        Ok(())
    }
}

/// Check total transfer size plus per-file limits before any byte moves.
pub fn check_destination_capacity(
    fs: DestFs,
    files: impl IntoIterator<Item = (String, u64)>,
    free_bytes: Option<u64>,
) -> Result<()> {
    let mut total: u64 = 0;
    for (name, size) in files {
        fs.fits(size)?;
        total = total.saturating_add(size);
        let _ = name;
    }
    if let Some(free) = free_bytes {
        if total > free {
            return Err(Error::DestinationTooSmall {
                needed: total,
                reason: format!("only {free} bytes free"),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_traversal() {
        for bad in [
            "../etc/passwd",
            "a/../../b",
            "/abs/path",
            "\\\\server\\share\\f",
            "//server/share/f",
            "C:\\Windows\\evil",
            "C:relative",
            "~/secrets",
            "",
            ".",
            "..",
            "a/b/../../../c",
        ] {
            assert!(validate_relative(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn accepts_normal_relative() {
        assert_eq!(
            validate_relative("a/b/c.txt").unwrap(),
            vec!["a", "b", "c.txt"]
        );
        assert_eq!(
            validate_relative("a\\b\\c.txt").unwrap(),
            vec!["a", "b", "c.txt"]
        );
        assert_eq!(validate_relative("./a//b").unwrap(), vec!["a", "b"]);
        assert_eq!(
            validate_relative("پوشه/فایل.txt").unwrap(),
            vec!["پوشه", "فایل.txt"]
        );
    }

    #[test]
    fn windows_reserved_names_renamed() {
        for name in [
            "CON",
            "con",
            "CON.txt",
            "PRN.tar.gz",
            "AUX",
            "NUL",
            "COM1",
            "LPT9.dat",
        ] {
            let s = sanitize_component(name, HostOs::Windows);
            assert_ne!(s.result, name, "{name} should have been renamed");
            assert!(s
                .reasons
                .iter()
                .any(|r| matches!(r, RenameReason::ReservedDeviceName { .. })));
            assert!(!s.result.is_empty());
        }
    }

    #[test]
    fn windows_reserved_kept_on_linux() {
        let s = sanitize_component("CON", HostOs::Linux);
        assert_eq!(s.result, "CON");
        assert!(s.reasons.is_empty());
    }

    #[test]
    fn illegal_chars_replaced_on_windows() {
        let s = sanitize_component("a:b*c?d\"e<f>g|h.txt", HostOs::Windows);
        assert_eq!(s.result, "a_b_c_d_e_f_g_h.txt");
        assert_eq!(s.reasons.len(), 7);
    }

    #[test]
    fn trailing_dot_and_space_trimmed_on_windows() {
        let s = sanitize_component("report. . .", HostOs::Windows);
        assert_eq!(s.result, "report");
        assert!(s.reasons.contains(&RenameReason::TrailingDotOrSpace));
    }

    #[test]
    fn unicode_names_preserved() {
        let s = sanitize_component("تست-فایل-۱۲۳.txt", HostOs::Windows);
        assert_eq!(s.result, "تست-فایل-۱۲۳.txt");
        assert!(s.reasons.is_empty());
    }

    #[test]
    fn truncated_name_never_ends_with_dot_or_space() {
        // Regression: found by proptest. A long name whose truncation lands on
        // a '.' used to produce a name Windows would silently alter.
        for name in [
            format!("{}.", "a".repeat(300)),
            format!("{}. .", "b".repeat(260)),
            format!("{} ", "c".repeat(400)),
        ] {
            let s = sanitize_component(&name, HostOs::Windows);
            assert!(
                !s.result.ends_with('.'),
                "result ends with a dot: {:?}",
                s.result
            );
            assert!(!s.result.ends_with(' '), "result ends with a space");
            assert!(s.result.len() <= MAX_COMPONENT_BYTES);
        }
    }

    #[test]
    fn empty_after_sanitize_becomes_placeholder() {
        let s = sanitize_component("   ", HostOs::Windows);
        assert!(!s.result.is_empty());
    }

    #[test]
    fn long_name_truncated_preserving_extension() {
        let long = format!("{}.txt", "x".repeat(400));
        let s = sanitize_component(&long, HostOs::Linux);
        assert!(s.result.len() <= MAX_COMPONENT_BYTES);
        assert!(s.result.ends_with(".txt"));
    }

    #[test]
    fn case_collision_detected_on_windows_and_macos() {
        let mut a = NameAllocator::new(HostOs::Windows);
        assert_eq!(a.allocate("File.txt").0, "File.txt");
        let (second, reasons) = a.allocate("file.txt");
        assert_ne!(second.to_lowercase(), "file.txt");
        assert!(reasons
            .iter()
            .any(|r| matches!(r, RenameReason::Collision { .. })));

        let mut m = NameAllocator::new(HostOs::MacOs);
        m.allocate("File.txt");
        assert_ne!(m.allocate("file.txt").0, "file.txt");

        // On Linux they are genuinely distinct files.
        let mut l = NameAllocator::new(HostOs::Linux);
        assert_eq!(l.allocate("File.txt").0, "File.txt");
        assert_eq!(l.allocate("file.txt").0, "file.txt");
    }

    #[test]
    fn nfc_nfd_collision_detected_everywhere() {
        let nfc = "café.txt"; // U+00E9
        let nfd = "cafe\u{301}.txt"; // e + combining acute
        assert_ne!(nfc, nfd);

        for os in [
            HostOs::Linux,
            HostOs::Windows,
            HostOs::MacOs,
            HostOs::Android,
        ] {
            let mut a = NameAllocator::new(os);
            let (first, _) = a.allocate(nfc);
            let (second, _) = a.allocate(nfd);
            assert_ne!(
                collision_key(&first, os),
                collision_key(&second, os),
                "NFC/NFD pair collided on {os:?}"
            );
        }
    }

    #[test]
    fn counter_format() {
        let mut a = NameAllocator::new(HostOs::Linux);
        a.seed(vec!["report.pdf".into(), "report (1).pdf".into()]);
        let (n, _) = a.allocate("report.pdf");
        assert_eq!(n, "report (2).pdf");
    }

    #[test]
    fn no_extension_counter() {
        let mut a = NameAllocator::new(HostOs::Linux);
        a.allocate("README");
        assert_eq!(a.allocate("README").0, "README (1)");
    }

    #[test]
    fn dotfile_is_not_extension() {
        let (stem, ext) = split_extension(".gitignore");
        assert_eq!((stem, ext), (".gitignore", ""));
    }

    #[test]
    fn fat32_refuses_over_4gib() {
        assert!(DestFs::FAT32.fits(4 * 1024 * 1024 * 1024).is_err());
        assert!(DestFs::FAT32.fits(4 * 1024 * 1024 * 1024 - 2).is_ok());
        assert!(DestFs::NTFS.fits(50 * 1024 * 1024 * 1024).is_ok());
    }

    #[test]
    fn capacity_check_reports_free_space() {
        let files = vec![("a".to_string(), 100u64), ("b".to_string(), 100u64)];
        assert!(check_destination_capacity(DestFs::EXT4, files.clone(), Some(1000)).is_ok());
        let err = check_destination_capacity(DestFs::EXT4, files, Some(50)).unwrap_err();
        assert!(matches!(err, Error::DestinationTooSmall { .. }));
    }

    #[test]
    fn safe_join_blocks_escape() {
        let root = Path::new("/out");
        assert_eq!(
            safe_join(root, &["a".into(), "b.txt".into()]).unwrap(),
            Path::new("/out/a/b.txt")
        );
        assert!(safe_join(root, &["..".into()]).is_err());
    }

    #[test]
    fn shortened_components_stay_distinct_and_bounded() {
        let a = "holiday-photos-2019-in-iceland-with-the-family";
        let b = "holiday-photos-2019-in-iceland-with-the-children";
        let sa = shorten_component(a, 24);
        let sb = shorten_component(b, 24);
        assert!(sa.len() <= 24, "{sa}");
        assert!(sb.len() <= 24, "{sb}");
        // The whole point of the hash suffix: two long names must not collapse
        // into one directory, which would drop files in the wrong folder.
        assert_ne!(sa, sb, "shortening merged two distinct directory names");
        assert!(
            sa.starts_with("holiday"),
            "the readable prefix survives: {sa}"
        );
        // A name that already fits is returned untouched.
        assert_eq!(shorten_component("photos", 24), "photos");
    }

    #[test]
    fn windows_dir_cap_fits_every_path_under_max_path() {
        let deep = format!(
            "{}/{}/{}/payload.bin",
            "a".repeat(80),
            "b".repeat(80),
            "c".repeat(80)
        );
        let cap = windows_dir_component_cap(&[deep.as_str()], 40).unwrap();
        assert!(cap < 80, "cap {cap} did not shorten anything");
        // Output directory, three components with separators, the separator
        // before the name and a usable name must all fit.
        assert!(
            40 + 3 * (cap + 1) + 1 + 12 <= WINDOWS_MAX_FINAL_PATH,
            "cap {cap} still overflows MAX_PATH"
        );
    }

    #[test]
    fn windows_dir_cap_is_unbounded_when_short_paths_fit() {
        assert_eq!(
            windows_dir_component_cap(&["a/b/c.txt"], 20).unwrap(),
            usize::MAX,
            "short paths must not be renamed at all"
        );
        // The budget is per path: many files at mixed depths must not be added
        // up until the tree looks too deep. (Found by the loopback suite: a
        // real transfer of 30 files at four depths failed here.)
        assert_eq!(
            windows_dir_component_cap(
                &[
                    "a.txt",
                    "nested/a/b/c/deep.bin",
                    "many/small-00.txt",
                    "many2/x/y.bin"
                ],
                90
            )
            .unwrap(),
            usize::MAX
        );
    }

    #[test]
    fn windows_dir_cap_refuses_an_impossible_depth() {
        // 250 bytes of output directory leaves nothing for a file name.
        let err = windows_dir_component_cap(&["a/b/c.txt"], 250).unwrap_err();
        assert!(err.to_string().contains("too deep for Windows"), "{err}");
    }

    #[test]
    fn allocate_within_keeps_the_budget_and_the_counter() {
        let long = format!("{}.txt", "x".repeat(40));
        let mut a = NameAllocator::new(HostOs::Windows);

        let (first, reasons) = a.allocate_within(&long, 20);
        assert!(first.len() <= 20, "{first}");
        assert!(first.ends_with(".txt"), "extension survives: {first}");
        assert!(reasons
            .iter()
            .any(|r| matches!(r, RenameReason::TooLong { .. })));

        let (second, _) = a.allocate_within(&long, 20);
        assert!(second.len() <= 20, "{second}");
        assert!(second.contains(" (1)"), "counter survives: {second}");
        assert_ne!(first, second, "two files must never share a name");
    }
}
