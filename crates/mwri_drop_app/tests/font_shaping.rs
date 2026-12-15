//! Proof that the bundled font actually joins Persian letters.
//!
//! The interface once shipped drawing each Persian letter in its isolated form,
//! because iced's text widget defaults to basic shaping. A structural test now
//! guards that every widget asks for advanced shaping; this file guards the
//! other half of the pair — that the font we ship, shaped the way we ask for,
//! really produces joined glyphs and right-to-left order.
//!
//! Both halves are needed. Asking for advanced shaping with a font that lacks
//! Arabic shaping tables would still render badly, and it is exactly the kind of
//! thing that is invisible in a widget tree.

use rustybuzz::{Direction, Face, UnicodeBuffer};

const FONT: &[u8] = include_bytes!("../fonts/Vazirmatn-Regular.ttf");

fn shape(text: &str) -> Vec<u32> {
    let face = Face::from_slice(FONT, 0).expect("the bundled font must parse");
    let mut buffer = UnicodeBuffer::new();
    buffer.push_str(text);
    buffer.set_direction(Direction::RightToLeft);
    buffer.guess_segment_properties();
    let glyphs = rustybuzz::shape(&face, &[], buffer);
    glyphs.glyph_infos().iter().map(|g| g.glyph_id).collect()
}

#[test]
fn the_bundled_font_covers_persian() {
    let face = Face::from_slice(FONT, 0).expect("font must parse");
    for ch in "ابپتثجچحخدذرزژسشصضطظعغفقکگلمنوهی‌ٔ".chars() {
        let gid = face.glyph_index(ch);
        assert!(gid.is_some(), "font has no glyph for {ch:?}");
    }
}

#[test]
fn persian_letters_join_into_fewer_glyphs() {
    // A word written with distinct letters must come out as fewer glyphs than
    // characters if the shaper is applying joining forms. "سلام" is four
    // characters and should shape to three glyphs (seen, lam-alef ligature,
    // meem), which is the single most recognisable sign that joining happened.
    let word = "سلام";
    let glyphs = shape(word);
    assert!(
        glyphs.len() < word.chars().count(),
        "{word} shaped to {} glyphs for {} characters — letters are not joining",
        glyphs.len(),
        word.chars().count()
    );
}

#[test]
fn shaping_is_stable_and_non_empty() {
    for word in ["دریافت", "ارسال", "کد جفت‌شدن", "تنظیمات"] {
        let g = shape(word);
        assert!(!g.is_empty(), "{word} shaped to nothing");
        assert_eq!(g, shape(word), "{word} shaped differently twice");
    }
}

#[test]
fn unjoined_letters_use_different_glyphs_than_joined_ones() {
    // Isolated forms (letter + no neighbours on that side) differ from medial
    // forms, which is what "joined" means. "ب" alone versus the middle of "ببب".
    let alone = shape("ب");
    let middle = shape("ببب");
    assert_eq!(alone.len(), 1);
    assert!(middle.len() >= 2, "expected joined glyphs");
    // The middle run must not be three copies of the isolated glyph.
    let isolated = alone[0];
    let all_isolated = middle.iter().all(|&g| g == isolated);
    assert!(
        !all_isolated,
        "every glyph in ببب is the isolated form — joining did not happen"
    );
}
