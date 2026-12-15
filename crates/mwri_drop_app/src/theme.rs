//! Colours, spacing and widget styles.
//!
//! Two rendered palettes from one set of roles, so the light theme is a
//! designed pair rather than an inversion. Persian and Latin share the same
//! Vazirmatn face: it has real Latin glyphs, which keeps the two languages from
//! looking like two different applications.

use iced::widget::{button, container, text, text_input};
use iced::{Background, Border, Color, Shadow, Theme, Vector};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

impl Mode {
    pub fn other(self) -> Self {
        match self {
            Mode::Dark => Mode::Light,
            Mode::Light => Mode::Dark,
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "light" => Mode::Light,
            _ => Mode::Dark,
        }
    }

    pub fn code(self) -> &'static str {
        match self {
            Mode::Dark => "dark",
            Mode::Light => "light",
        }
    }
}

/// The palette roles the UI draws with.
#[derive(Debug, Clone, Copy)]
#[allow(dead_code)] // the full palette is a design token set, not a per-screen list
pub struct Palette {
    pub bg: Color,
    pub bg_raised: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub line: Color,
    pub line_soft: Color,
    pub text: Color,
    pub muted: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent_soft: Color,
    pub ok: Color,
    pub warn: Color,
    pub bad: Color,
    pub on_accent: Color,
}

pub const DARK: Palette = Palette {
    bg: Color::from_rgb(0.039, 0.055, 0.086),
    bg_raised: Color::from_rgb(0.055, 0.078, 0.122),
    panel: Color::from_rgb(0.071, 0.102, 0.153),
    panel_alt: Color::from_rgb(0.086, 0.125, 0.184),
    line: Color::from_rgb(0.118, 0.161, 0.235),
    line_soft: Color::from_rgb(0.094, 0.141, 0.212),
    text: Color::from_rgb(0.910, 0.933, 0.969),
    muted: Color::from_rgb(0.518, 0.592, 0.678),
    faint: Color::from_rgb(0.357, 0.420, 0.502),
    accent: Color::from_rgb(0.310, 0.549, 1.000),
    accent_soft: Color::from_rgb(0.133, 0.827, 0.933),
    ok: Color::from_rgb(0.204, 0.827, 0.600),
    warn: Color::from_rgb(0.984, 0.749, 0.141),
    bad: Color::from_rgb(0.973, 0.443, 0.443),
    on_accent: Color::from_rgb(0.024, 0.063, 0.122),
};

pub const LIGHT: Palette = Palette {
    bg: Color::from_rgb(0.965, 0.973, 0.984),
    bg_raised: Color::from_rgb(0.933, 0.949, 0.969),
    panel: Color::from_rgb(1.0, 1.0, 1.0),
    panel_alt: Color::from_rgb(0.973, 0.980, 0.988),
    line: Color::from_rgb(0.886, 0.910, 0.941),
    line_soft: Color::from_rgb(0.929, 0.949, 0.969),
    text: Color::from_rgb(0.059, 0.090, 0.165),
    muted: Color::from_rgb(0.353, 0.420, 0.502),
    faint: Color::from_rgb(0.518, 0.580, 0.659),
    accent: Color::from_rgb(0.145, 0.388, 0.922),
    accent_soft: Color::from_rgb(0.055, 0.647, 0.914),
    ok: Color::from_rgb(0.086, 0.639, 0.431),
    warn: Color::from_rgb(0.851, 0.467, 0.023),
    bad: Color::from_rgb(0.796, 0.094, 0.094),
    on_accent: Color::WHITE,
};

pub fn palette(mode: Mode) -> Palette {
    match mode {
        Mode::Dark => DARK,
        Mode::Light => LIGHT,
    }
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color {
        a: a.clamp(0.0, 1.0),
        ..c
    }
}

// ------------------------------------------------------------------ iced glue

pub const RADIUS: f32 = 14.0;
pub const RADIUS_SM: f32 = 9.0;
pub const GAP: f32 = 14.0;
pub const PAGE_MAX: f32 = 980.0;

pub fn shadow(p: &Palette) -> Shadow {
    Shadow {
        color: alpha(Color::BLACK, if p.text.r > 0.5 { 0.06 } else { 0.35 }),
        offset: Vector::new(0.0, 8.0),
        blur_radius: 24.0,
    }
}

/// Card surface: the one container nearly every screen is built from.
pub fn card(mode: Mode) -> impl Fn(&Theme) -> container::Style {
    let p = palette(mode);
    move |_| container::Style {
        background: Some(Background::Color(p.panel)),
        border: Border {
            color: p.line_soft,
            width: 1.0,
            radius: RADIUS.into(),
        },
        shadow: shadow(&p),
        text_color: Some(p.text),
    }
}

/// A quieter surface: inset areas, list rows, the side rail.
pub fn surface(mode: Mode) -> impl Fn(&Theme) -> container::Style {
    let p = palette(mode);
    move |_| container::Style {
        background: Some(Background::Color(p.panel_alt)),
        border: Border {
            color: p.line_soft,
            width: 1.0,
            radius: RADIUS_SM.into(),
        },
        text_color: Some(p.text),
        ..container::Style::default()
    }
}

pub fn primary_button(mode: Mode) -> impl Fn(&Theme, button::Status) -> button::Style {
    let p = palette(mode);
    move |_, status| {
        let (bg, text) = match status {
            button::Status::Hovered => (lighten(p.accent, 0.08), p.on_accent),
            button::Status::Pressed => (darken(p.accent, 0.08), p.on_accent),
            button::Status::Disabled => (alpha(p.accent, 0.35), alpha(p.on_accent, 0.55)),
            _ => (p.accent, p.on_accent),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: text,
            border: Border {
                radius: RADIUS_SM.into(),
                color: alpha(Color::WHITE, 0.14),
                width: 1.0,
            },
            shadow: Shadow {
                color: alpha(p.accent, 0.35),
                offset: Vector::new(0.0, 6.0),
                blur_radius: 18.0,
            },
        }
    }
}

pub fn ghost_button(mode: Mode) -> impl Fn(&Theme, button::Status) -> button::Style {
    let p = palette(mode);
    move |_, status| {
        let (bg, border) = match status {
            button::Status::Hovered => (p.panel, p.muted),
            button::Status::Pressed => (p.panel_alt, p.muted),
            button::Status::Disabled => (alpha(p.panel_alt, 0.5), alpha(p.line, 0.5)),
            _ => (p.panel_alt, p.line),
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if matches!(status, button::Status::Disabled) {
                p.faint
            } else {
                p.text
            },
            border: Border {
                radius: RADIUS_SM.into(),
                color: border,
                width: 1.0,
            },
            ..button::Style::default()
        }
    }
}

pub fn danger_button(mode: Mode) -> impl Fn(&Theme, button::Status) -> button::Style {
    let p = palette(mode);
    move |_, status| {
        let a = if matches!(status, button::Status::Hovered) {
            0.24
        } else {
            0.16
        };
        button::Style {
            background: Some(Background::Color(alpha(p.bad, a))),
            text_color: p.bad,
            border: Border {
                radius: RADIUS_SM.into(),
                color: alpha(p.bad, 0.34),
                width: 1.0,
            },
            ..button::Style::default()
        }
    }
}

/// A selectable row in the side rail.
pub fn nav_button(mode: Mode, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    let p = palette(mode);
    move |_, status| {
        let bg = if active {
            p.panel
        } else if matches!(status, button::Status::Hovered) {
            alpha(p.panel, 0.6)
        } else {
            Color::TRANSPARENT
        };
        button::Style {
            background: Some(Background::Color(bg)),
            text_color: if active { p.text } else { p.muted },
            border: Border {
                radius: RADIUS_SM.into(),
                color: if active { p.line } else { Color::TRANSPARENT },
                width: 1.0,
            },
            ..button::Style::default()
        }
    }
}

pub fn field(mode: Mode) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    let p = palette(mode);
    move |_, status| {
        let border = match status {
            text_input::Status::Focused => p.accent,
            _ => p.line,
        };
        text_input::Style {
            background: Background::Color(p.bg_raised),
            border: Border {
                radius: RADIUS_SM.into(),
                color: border,
                width: 1.0,
            },
            icon: p.muted,
            placeholder: p.faint,
            value: p.text,
            selection: alpha(p.accent, 0.35),
        }
    }
}

#[allow(dead_code)]
pub fn pick_list(
    mode: Mode,
) -> impl Fn(&Theme, iced::widget::pick_list::Status) -> iced::widget::pick_list::Style {
    let p = palette(mode);
    move |_, _status| iced::widget::pick_list::Style {
        text_color: p.text,
        placeholder_color: p.faint,
        handle_color: p.muted,
        background: Background::Color(p.bg_raised),
        border: Border {
            radius: RADIUS_SM.into(),
            color: p.line,
            width: 1.0,
        },
    }
}

pub fn text_style(mode: Mode, role: TextRole) -> impl Fn(&Theme) -> text::Style {
    let p = palette(mode);
    move |_| text::Style {
        color: Some(match role {
            TextRole::Body => p.text,
            TextRole::Muted => p.muted,
            TextRole::Faint => p.faint,
            TextRole::Accent => p.accent,
            TextRole::Ok => p.ok,
            TextRole::Warn => p.warn,
            TextRole::Bad => p.bad,
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextRole {
    Body,
    Muted,
    Faint,
    Accent,
    Ok,
    Warn,
    Bad,
}

fn lighten(mut c: Color, by: f32) -> Color {
    c.r = (c.r + by).min(1.0);
    c.g = (c.g + by).min(1.0);
    c.b = (c.b + by).min(1.0);
    c
}

fn darken(mut c: Color, by: f32) -> Color {
    c.r = (c.r - by).max(0.0);
    c.g = (c.g - by).max(0.0);
    c.b = (c.b - by).max(0.0);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color) -> f32 {
        0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
    }

    #[test]
    fn themes_are_actually_different_and_contrasting() {
        for (p, name) in [(DARK, "dark"), (LIGHT, "light")] {
            let fg = luminance(p.text);
            let bg = luminance(p.bg);
            let ratio = (fg.max(bg) + 0.05) / (fg.min(bg) + 0.05);
            assert!(
                ratio > 7.0,
                "{name} body text contrast is only {ratio:.1}:1"
            );
        }
    }

    #[test]
    fn accent_is_distinguishable_from_body_text() {
        for p in [DARK, LIGHT] {
            let d = (luminance(p.accent) - luminance(p.text)).abs();
            assert!(d > 0.08, "accent blends into body text");
        }
    }

    #[test]
    fn mode_round_trips_and_defaults_to_dark() {
        assert_eq!(Mode::parse(Mode::Light.code()), Mode::Light);
        assert_eq!(Mode::parse("garbage"), Mode::Dark);
        assert_eq!(Mode::default(), Mode::Dark);
        assert_eq!(Mode::Dark.other(), Mode::Light);
    }

    fn distance(a: Color, b: Color) -> f32 {
        ((a.r - b.r).powi(2) + (a.g - b.g).powi(2) + (a.b - b.b).powi(2)).sqrt()
    }

    #[test]
    fn status_colours_are_distinguishable() {
        // Success and failure are told apart by hue, not brightness: a green
        // that reads as clearly "done" next to a red that reads as "broken" can
        // sit at a similar luminance. Comparing colour distance is the property
        // that matters; comparing luminance would reject a correct palette.
        for p in [DARK, LIGHT] {
            for (a, b, what) in [
                (p.ok, p.bad, "ok/bad"),
                (p.ok, p.warn, "ok/warn"),
                (p.warn, p.bad, "warn/bad"),
            ] {
                let d = distance(a, b);
                assert!(d > 0.35, "{what} are too close: distance {d:.2}");
            }
        }
    }

    #[test]
    fn body_text_is_not_a_status_colour() {
        for p in [DARK, LIGHT] {
            assert!(distance(p.text, p.ok) > 0.2);
            assert!(distance(p.text, p.bad) > 0.2);
        }
    }
}
