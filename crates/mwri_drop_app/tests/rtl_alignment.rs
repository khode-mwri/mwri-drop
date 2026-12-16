//! Right-to-left text must be aligned exactly once.
//!
//! iced 0.13 applies horizontal alignment to an RTL paragraph twice: cosmic-text
//! right-aligns the line inside the paragraph buffer when the line has no
//! explicit alignment (the buffer is as wide as the available space, even for a
//! `Shrink`-width text widget), and then iced positions the paragraph again
//! using `horizontal_alignment`. Every Persian string therefore came out
//! displaced right by (available width - text width): labels left their cards,
//! button labels vanished, navigation items overlapped the page.
//!
//! The workspace patches `iced_graphics` (see `vendor/iced_graphics/README.md`)
//! with the fix that iced 0.14 made upstream. These tests pin the patched
//! behaviour by inspecting the cosmic-text layout positions directly — no
//! renderer, no window, and deterministic because the bundled Vazirmatn faces
//! are loaded into the font system first.

use std::borrow::Cow;

use iced::advanced::text::{LineHeight, Paragraph as _, Shaping, Text, Wrapping};
use iced::Font;
use iced_graphics::text::Paragraph;

const REGULAR: &[u8] = include_bytes!("../fonts/Vazirmatn-Regular.ttf");
const BOLD: &[u8] = include_bytes!("../fonts/Vazirmatn-Bold.ttf");

fn load_fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let mut fonts = iced_graphics::text::font_system()
            .write()
            .expect("font system");
        fonts.load_font(Cow::Borrowed(REGULAR));
        fonts.load_font(Cow::Borrowed(BOLD));
    });
}

fn paragraph(content: &str, width: f32, alignment: iced::alignment::Horizontal) -> Paragraph {
    load_fonts();

    Paragraph::with_text(Text {
        content,
        bounds: iced::Size::new(width, 400.0),
        size: iced::Pixels(13.0),
        line_height: LineHeight::Relative(1.3),
        font: Font::with_name("Vazirmatn"),
        horizontal_alignment: alignment,
        vertical_alignment: iced::alignment::Vertical::Top,
        shaping: Shaping::Advanced,
        wrapping: Wrapping::Word,
    })
}

fn glyph_span(paragraph: &Paragraph) -> (f32, f32) {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut count = 0usize;

    for run in paragraph.buffer().layout_runs() {
        for glyph in run.glyphs {
            min_x = min_x.min(glyph.x);
            max_x = max_x.max(glyph.x + glyph.w);
            count += 1;
        }
    }

    assert!(count > 0, "the paragraph produced no glyphs at all");
    (min_x, max_x)
}

/// A Persian label in a 600-pixel-wide slot must be laid out on its own width,
/// not at the far edge of the slot. Before the patch the glyphs started around
/// x = 600 - text_width instead of 0.
#[test]
fn rtl_text_is_not_offset_by_the_available_width() {
    let label = "کد جفت‌شدن";

    for alignment in [
        iced::alignment::Horizontal::Right,
        iced::alignment::Horizontal::Left,
        iced::alignment::Horizontal::Center,
    ] {
        let p = paragraph(label, 600.0, alignment);
        let measured = p.min_bounds();
        let (min_x, max_x) = glyph_span(&p);

        assert!(
            measured.width > 10.0 && measured.width < 300.0,
            "the Persian label measured an unexpected width: {:.1}",
            measured.width
        );
        assert!(
            min_x >= -1.0,
            "{alignment:?}: the text starts at x={min_x:.1} — displaced by the available width"
        );
        assert!(
            max_x <= measured.width + 1.0,
            "{alignment:?}: the text ends at x={max_x:.1}, past its measured width {:.1}; \
             cosmic-text's own RTL alignment is still active on top of iced's ({alignment:?})",
            measured.width
        );
    }
}

/// Wide available space must not widen the paragraph either: the buffer is
/// refitted to the text before it is stored.
#[test]
fn rtl_paragraph_fits_its_own_text() {
    let p = paragraph("نمایش", 900.0, iced::alignment::Horizontal::Right);
    let measured = p.min_bounds();
    let (_, max_x) = glyph_span(&p);

    assert!(
        max_x <= measured.width + 1.0,
        "RTL glyphs span up to {max_x:.1} while the paragraph is only {:.1} wide",
        measured.width
    );
}

/// Left-to-right text has no implicit alignment from cosmic-text (it already
/// starts at zero), so it was never affected. Make sure the patch did not
/// disturb it, and that right alignment still lands on the measured width.
#[test]
fn ltr_text_keeps_its_positions() {
    let p = paragraph("Pairing code", 600.0, iced::alignment::Horizontal::Left);
    let measured = p.min_bounds();
    let (min_x, max_x) = glyph_span(&p);

    assert!(min_x >= -1.0, "LTR text starts at x={min_x:.1}");
    assert!(
        max_x <= measured.width + 1.0,
        "LTR text ends at x={max_x:.1}, measured {:.1}",
        measured.width
    );
}

/// A multi-line Persian paragraph wraps, and every line must stay inside the
/// measured bounds — this is the case where a wrong buffer width would also
/// change the wrapping itself.
#[test]
fn wrapped_rtl_paragraph_stays_within_bounds() {
    let content = "کد را به فرستنده بدهید. هر تکه پیش از نوشتن با BLAKE3 بررسی می‌شود \
                   و فایل تنها پس از تطابق کامل هش نهایی، نام نهایی می‌گیرد.";
    let p = paragraph(content, 300.0, iced::alignment::Horizontal::Right);
    let measured = p.min_bounds();

    let lines = p.buffer().layout_runs().count();
    assert!(
        lines >= 2,
        "expected the long Persian text to wrap, got {lines} line(s)"
    );

    for (i, run) in p.buffer().layout_runs().enumerate() {
        for glyph in run.glyphs {
            let right = glyph.x + glyph.w;
            assert!(
                glyph.x >= -1.0 && right <= measured.width + 1.0,
                "line {i}: glyph spans {:.1}..{:.1}, outside the measured width {:.1}",
                glyph.x,
                right,
                measured.width
            );
        }
    }
}
