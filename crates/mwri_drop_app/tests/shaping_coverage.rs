//! Persian is a joining script, and iced's `Text` widget defaults to
//! `Shaping::Basic`, which draws every character with its isolated glyph: no
//! GSUB, no ligatures, no joining forms. A Persian sentence rendered that way is
//! unreadable — it is not "slightly off", it is broken.
//!
//! This bit the project once: the interface shipped with `Shaping::Basic`
//! everywhere and the Persian UI drew disconnected letters. Nothing caught it,
//! because glyph joining is decided at render time and a widget tree cannot be
//! inspected for it — the test suite has no window to render into.
//!
//! So the guard has to be structural: walk the sources, find every `text(...)`
//! widget, follow its full builder chain, and fail if the chain never asks for
//! advanced shaping. The chain is found by scanning parentheses (and skipping
//! string literals) rather than by looking at the next few characters, because
//! the naive version both misses real gaps and flags correct code.

use std::path::{Path, PathBuf};

fn src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read src").flatten() {
        let path = entry.path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Skip over a string literal starting at `i` (which must be the quote).
fn skip_string(bytes: &[u8], mut i: usize) -> usize {
    let quote = bytes[i];
    i += 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            c if c == quote => return i + 1,
            _ => i += 1,
        }
    }
    i
}

/// Return the source of the whole widget expression that starts at the `text(`
/// found at `at`: the call plus every chained `.method(...)` that follows it.
fn widget_chain(source: &str, at: usize) -> &str {
    let bytes = source.as_bytes();
    let open = match source[at..].find('(') {
        Some(rel) => at + rel,
        None => return &source[at..],
    };

    let mut i = open;
    let mut depth = 0usize;
    let mut end = source.len();

    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                i = skip_string(bytes, i);
                continue;
            }
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    end = i + 1;
                    // Continue only if a method chain follows.
                    let mut probe = end;
                    while probe < bytes.len() && (bytes[probe] as char).is_whitespace() {
                        probe += 1;
                    }
                    if probe < bytes.len() && bytes[probe] == b'.' {
                        i = probe + 1;
                        // Walk to the method's own parenthesis.
                        while i < bytes.len() && bytes[i] != b'(' {
                            i += 1;
                        }
                        depth = 0;
                        continue;
                    }
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    &source[at..end]
}

#[test]
fn every_text_widget_requests_advanced_shaping() {
    let mut files = Vec::new();
    rust_files(&src_dir(), &mut files);
    assert!(!files.is_empty(), "found no sources to check");

    let mut missing = Vec::new();
    let mut counted = 0usize;

    for file in files {
        let source = std::fs::read_to_string(&file).expect("read source");
        for (idx, _) in source.match_indices("text(") {
            let before = &source[..idx];
            // `body_text(`, `set_text(` and friends are not the widget.
            if before
                .chars()
                .last()
                .is_some_and(|c| c.is_alphanumeric() || c == '_')
            {
                continue;
            }
            let line_start = before.rfind('\n').map(|p| p + 1).unwrap_or(0);
            let prefix = &source[line_start..idx];

            // Ignore comments and identifiers like `text_input(` or `.text(`.
            let trimmed = prefix.trim_start();
            if trimmed.starts_with("//") || trimmed.starts_with("///") {
                continue;
            }
            if before.ends_with("_input") || before.ends_with('.') || before.ends_with("::") {
                continue;
            }

            counted += 1;
            let chain = widget_chain(&source, idx);
            if !chain.contains(".shaping(") {
                let lineno = before.matches('\n').count() + 1;
                missing.push(format!(
                    "{}:{lineno}",
                    file.file_name().unwrap_or_default().to_string_lossy()
                ));
            }
        }
    }

    assert!(
        counted > 20,
        "only found {counted} text widgets; the scan is broken"
    );
    assert!(
        missing.is_empty(),
        "these text widgets do not set Shaping::Advanced, so Persian will render \
         with unjoined letters:\n  {}",
        missing.join("\n  ")
    );
}

#[test]
fn the_shaping_constant_is_advanced() {
    let source = std::fs::read_to_string(src_dir().join("ui/mod.rs")).expect("read ui/mod.rs");
    assert!(
        source.contains("Shaping::Advanced"),
        "ui::SHAPING must be Shaping::Advanced for Persian to join"
    );
    assert!(
        !source.contains("pub const SHAPING: Shaping = Shaping::Basic"),
        "ui::SHAPING regressed to Basic"
    );
}

#[test]
fn the_chain_scanner_finds_chains_and_respects_strings() {
    let src = r#"text(format!("a(b) {x}")).size(13).shaping(S).style(f), other"#;
    let chain = widget_chain(src, src.find("text(").unwrap());
    assert!(chain.contains(".shaping("), "scanner missed a real chain");
    assert!(
        chain.ends_with("style(f)") || chain.ends_with("f)"),
        "chain end: {chain:?}"
    );

    let src2 = r#"text("unshaped")"#;
    let chain2 = widget_chain(src2, 0);
    assert!(!chain2.contains(".shaping("), "scanner invented a chain");
}
