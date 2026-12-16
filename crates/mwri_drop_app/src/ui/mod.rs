//! Shared drawing: the frame every screen sits in, and the handful of pieces
//! they all reuse.
//!
//! Deliberately icon-free. An icon font is one more asset whose glyph coverage
//! decides whether the app looks broken on someone else's machine, and a
//! typographic hierarchy carries a file-transfer tool perfectly well. The only
//! graphics in the whole app are the QR code and the progress bar, both drawn
//! from primitives.

pub mod activity;
pub mod receive;
pub mod send;
pub mod settings;

use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Alignment, Element, Font, Length};

use iced::advanced::text::Shaping;

use crate::engine::{human, Level, RowState, Snapshot};
use crate::i18n::{tr, Lang, K};
use crate::theme::{self, palette, Palette};
use crate::{Message, Tab};

pub const REGULAR: Font = Font::with_name("Vazirmatn");
pub const BOLD: Font = Font {
    weight: iced::font::Weight::Bold,
    ..Font::with_name("Vazirmatn")
};

/// Persian is a joining script: with iced's default [`Shaping::Basic`] every
/// letter is drawn with its isolated glyph and the word comes out as a row of
/// disconnected shapes. `Advanced` runs the font's GSUB tables (so letters join)
/// and falls back to other fonts for glyphs Vazirmatn lacks — which the code and
/// size readouts need anyway.
///
/// Every `text(...)` in this crate must carry it. It is a render-time setting,
/// so no widget-tree test can assert it; `tests/shaping_coverage.rs` walks the
/// sources instead and fails if a call site is missing `.shaping(SHAPING)`.
pub const SHAPING: Shaping = Shaping::Advanced;

/// What every screen is given. Kept to borrowed data so a screen cannot mutate
/// the application while it is being drawn.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub lang: Lang,
    pub mode: theme::Mode,
    pub snap: &'a Snapshot,
}

impl Ctx<'_> {
    pub fn t(&self, key: K) -> &'static str {
        tr(self.lang, key)
    }

    pub fn rtl(&self) -> bool {
        self.lang.is_rtl()
    }

    pub fn pal(&self) -> Palette {
        palette(self.mode)
    }

    /// The horizontal alignment a screen should use for its own content: iced
    /// has no right-to-left layout mode, so "start" has to be spelled out as
    /// left or right depending on the language.
    pub fn align(&self) -> Alignment {
        if self.rtl() {
            Alignment::End
        } else {
            Alignment::Start
        }
    }

    /// Reverse a horizontal row for right-to-left languages. iced lays out a
    /// `Row` left to right unconditionally, so direction has to be expressed by
    /// ordering the children, not by a flag.
    pub fn order<T>(&self, items: Vec<T>) -> Vec<T> {
        if self.rtl() {
            items.into_iter().rev().collect()
        } else {
            items
        }
    }
}

// ------------------------------------------------------------------ typography

pub fn title<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(25)
        .font(BOLD)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Body))
        .into()
}

pub fn heading<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(15)
        .font(BOLD)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Body))
        .into()
}

#[allow(dead_code)]
pub fn body<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(13)
        .font(REGULAR)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Body))
        .into()
}

pub fn muted<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(12)
        .font(REGULAR)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Muted))
        .into()
}

pub fn faint<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(11)
        .font(REGULAR)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Faint))
        .into()
}

#[allow(dead_code)]
pub fn mono<'a>(ctx: Ctx<'a>, s: impl Into<String>, size: u16) -> Element<'a, Message> {
    text(s.into())
        .size(size)
        .font(BOLD)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Body))
        .into()
}

pub fn section_label<'a>(ctx: Ctx<'a>, s: impl Into<String>) -> Element<'a, Message> {
    text(s.into())
        .size(11)
        .font(BOLD)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Faint))
        .into()
}

// ------------------------------------------------------------------- surfaces

pub fn card<'a>(ctx: Ctx<'a>, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(20)
        .width(Length::Fill)
        .align_x(ctx.align())
        .style(theme::card(ctx.mode))
        .into()
}

pub fn inset<'a>(ctx: Ctx<'a>, content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(content)
        .padding(12)
        .width(Length::Fill)
        .align_x(ctx.align())
        .style(theme::surface(ctx.mode))
        .into()
}

// -------------------------------------------------------------------- buttons

pub fn primary<'a>(ctx: Ctx<'a>, label: impl Into<String>, msg: Message) -> Element<'a, Message> {
    button(text(label.into()).size(13).font(BOLD).shaping(SHAPING))
        .padding([10, 18])
        .style(theme::primary_button(ctx.mode))
        .on_press(msg)
        .into()
}

pub fn primary_if<'a>(
    ctx: Ctx<'a>,
    label: impl Into<String>,
    enabled: bool,
    msg: Message,
) -> Element<'a, Message> {
    let b = button(text(label.into()).size(13).font(BOLD).shaping(SHAPING))
        .padding([10, 18])
        .style(theme::primary_button(ctx.mode));
    if enabled {
        b.on_press(msg).into()
    } else {
        b.into()
    }
}

pub fn ghost<'a>(ctx: Ctx<'a>, label: impl Into<String>, msg: Message) -> Element<'a, Message> {
    button(text(label.into()).size(13).font(REGULAR).shaping(SHAPING))
        .padding([9, 15])
        .style(theme::ghost_button(ctx.mode))
        .on_press(msg)
        .into()
}

pub fn ghost_if<'a>(
    ctx: Ctx<'a>,
    label: impl Into<String>,
    enabled: bool,
    msg: Message,
) -> Element<'a, Message> {
    let b = button(text(label.into()).size(13).font(REGULAR).shaping(SHAPING))
        .padding([9, 15])
        .style(theme::ghost_button(ctx.mode));
    if enabled {
        b.on_press(msg).into()
    } else {
        b.into()
    }
}

pub fn danger<'a>(ctx: Ctx<'a>, label: impl Into<String>, msg: Message) -> Element<'a, Message> {
    button(text(label.into()).size(13).font(REGULAR).shaping(SHAPING))
        .padding([9, 15])
        .style(theme::danger_button(ctx.mode))
        .on_press(msg)
        .into()
}

// ------------------------------------------------------------ progress & lists

/// A determinate bar. `ratio` is 0.0..=1.0.
pub fn progress_bar<'a>(ctx: Ctx<'a>, ratio: f32) -> Element<'a, Message> {
    let p = ctx.pal();
    let pct = (ratio.clamp(0.0, 1.0) * 1000.0) as u16;
    let filled = if pct == 0 { 0 } else { pct.max(6) };
    let rest = 1000u16.saturating_sub(filled);

    let mut cells: Vec<Element<'a, Message>> = Vec::new();
    if filled > 0 {
        cells.push(
            container(Space::new(Length::Fill, Length::Fixed(8.0)))
                .width(Length::FillPortion(filled))
                .style(move |_| container::Style {
                    background: Some(iced::Background::Color(p.accent_soft)),
                    border: iced::Border {
                        radius: 99.0.into(),
                        ..iced::Border::default()
                    },
                    ..container::Style::default()
                })
                .into(),
        );
    }
    if rest > 0 {
        cells.push(Space::new(Length::FillPortion(rest), Length::Fixed(8.0)).into());
    }

    // The filled part has to start at the reading edge: in Persian the bar
    // grows from the right, so the two portions swap places.
    container(row(ctx.order(cells)).width(Length::Fill))
        .padding(1)
        .width(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(p.bg_raised)),
            border: iced::Border {
                radius: 99.0.into(),
                color: p.line_soft,
                width: 1.0,
            },
            ..container::Style::default()
        })
        .into()
}

/// One row of a file list.
pub fn file_row<'a>(
    ctx: Ctx<'a>,
    rel_path: &str,
    size: u64,
    state: RowState,
) -> Element<'a, Message> {
    let p = ctx.pal();
    let (badge_text, badge_colour) = match state {
        RowState::Pending => (ctx.t(K::Waiting), p.faint),
        RowState::Done => (ctx.t(K::Complete), p.ok),
        RowState::Failed => (ctx.t(K::TransferFailed), p.bad),
    };

    let badge = container(
        text(badge_text)
            .size(10)
            .font(REGULAR)
            .shaping(SHAPING)
            .style(theme::text_style(ctx.mode, theme::TextRole::Body)),
    )
    .padding([2, 8])
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(theme::alpha(badge_colour, 0.16))),
        border: iced::Border {
            radius: 99.0.into(),
            ..iced::Border::default()
        },
        text_color: Some(badge_colour),
        ..container::Style::default()
    });

    let name = text(rel_path.to_string())
        .size(12)
        .font(REGULAR)
        .shaping(SHAPING)
        .style(theme::text_style(ctx.mode, theme::TextRole::Body))
        .width(Length::Fill)
        .align_x(ctx.align());

    let items: Vec<Element<'a, Message>> = vec![
        name.into(),
        text(if size > 0 { human(size) } else { String::new() })
            .size(11)
            .font(REGULAR)
            .shaping(SHAPING)
            .style(theme::text_style(ctx.mode, theme::TextRole::Faint))
            .into(),
        badge.into(),
    ];

    row(ctx.order(items))
        .spacing(10)
        .align_y(Alignment::Center)
        .padding([6, 8])
        .width(Length::Fill)
        .into()
}

pub fn file_list<'a>(
    ctx: Ctx<'a>,
    rows: &[crate::engine::FileRow],
    max_height: f32,
) -> Element<'a, Message> {
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    for f in rows {
        items.push(file_row(ctx, &f.rel_path, f.size, f.state));
    }
    if items.is_empty() {
        return faint(ctx, "—");
    }
    scrollable(column(items).spacing(1).width(Length::Fill))
        .height(Length::Fixed(max_height))
        .into()
}

pub fn log_view<'a>(ctx: Ctx<'a>, lines: &[crate::engine::LogLine]) -> Element<'a, Message> {
    if lines.is_empty() {
        return card(ctx, faint(ctx, ctx.t(K::EmptyLog)));
    }
    let mut items: Vec<Element<'a, Message>> = Vec::new();
    for l in lines {
        let role = match l.level {
            Level::Info => theme::TextRole::Muted,
            Level::Ok => theme::TextRole::Ok,
            Level::Warn => theme::TextRole::Warn,
            Level::Error => theme::TextRole::Bad,
        };
        let stamp = format_time(l.at);
        let parts: Vec<Element<'a, Message>> = vec![
            text(stamp)
                .size(11)
                .font(REGULAR)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, theme::TextRole::Faint))
                .into(),
            text(l.text.clone())
                .size(12)
                .font(REGULAR)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, role))
                .width(Length::Fill)
                .align_x(ctx.align())
                .into(),
        ];
        items.push(
            row(ctx.order(parts))
                .spacing(10)
                .padding([3, 6])
                .width(Length::Fill)
                .into(),
        );
    }
    card(
        ctx,
        scrollable(column(items).spacing(1).width(Length::Fill)).height(Length::Fixed(360.0)),
    )
}

fn format_time(t: std::time::SystemTime) -> String {
    // Local time, not UTC. This was a UTC stamp with a comment saying local time
    // was unavailable in std — which is true, and irrelevant: the user is
    // staring at their own clock, and entries that read three and a half hours
    // off for Tehran (or a day off past the date line) look like a bug in the
    // transfer rather than a choice of time zone.
    let dt = time::OffsetDateTime::from(t);
    let offset = time::OffsetDateTime::now_local()
        .map(|now| now.offset())
        .unwrap_or(time::UtcOffset::UTC);
    let local = dt.to_offset(offset);
    format!(
        "{:02}:{:02}:{:02}",
        local.hour(),
        local.minute(),
        local.second()
    )
}

// ------------------------------------------------------------------ error bar

pub fn error_bar<'a>(ctx: Ctx<'a>, message: &str) -> Element<'a, Message> {
    let p = ctx.pal();
    container(
        row(ctx.order(vec![
            text(format!("{}:", ctx.t(K::ErrorPrefix)))
                .size(12)
                .font(BOLD)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, theme::TextRole::Bad))
                .into(),
            text(message.to_string())
                .size(12)
                .font(REGULAR)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, theme::TextRole::Bad))
                .width(Length::Fill)
                .align_x(ctx.align())
                .into(),
            button(text("×").size(14).shaping(SHAPING))
                .padding([2, 8])
                .style(theme::ghost_button(ctx.mode))
                .on_press(Message::ClearError)
                .into(),
        ]))
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([10, 12])
    .width(Length::Fill)
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(theme::alpha(p.bad, 0.12))),
        border: iced::Border {
            radius: theme::RADIUS_SM.into(),
            color: theme::alpha(p.bad, 0.28),
            width: 1.0,
        },
        ..container::Style::default()
    })
    .into()
}

// ----------------------------------------------------------------------- nav

pub fn tab_label(tab: Tab) -> K {
    match tab {
        Tab::Receive => K::NavReceive,
        Tab::Send => K::NavSend,
        Tab::Activity => K::NavActivity,
        Tab::Settings => K::NavSettings,
    }
}

pub fn page_header<'a>(ctx: Ctx<'a>, title_key: K, subtitle_key: K) -> Element<'a, Message> {
    let texts = column(vec![
        title(ctx, ctx.t(title_key)),
        Space::new(Length::Fixed(4.0), Length::Fixed(4.0)).into(),
        muted(ctx, ctx.t(subtitle_key)),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    container(texts).width(Length::Fill).into()
}

pub fn spacer<'a>(height: f32) -> Element<'a, Message> {
    Space::new(Length::Fixed(0.0), Length::Fixed(height)).into()
}

// ---------------------------------------------------------------------- toast

pub fn toast<'a>(ctx: Ctx<'a>, message: &str, level: Level) -> Element<'a, Message> {
    let p = ctx.pal();
    let colour = match level {
        Level::Info => p.accent,
        Level::Ok => p.ok,
        Level::Warn => p.warn,
        Level::Error => p.bad,
    };
    container(
        row(ctx.order(vec![
            container(Space::new(Length::Fixed(3.0), Length::Fixed(18.0)))
                .style(move |_| container::Style {
                    background: Some(iced::Background::Color(colour)),
                    border: iced::Border {
                        radius: 99.0.into(),
                        ..iced::Border::default()
                    },
                    ..container::Style::default()
                })
                .into(),
            text(message.to_string())
                .size(12)
                .font(REGULAR)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, theme::TextRole::Body))
                .into(),
        ]))
        .spacing(10)
        .align_y(Alignment::Center),
    )
    .padding([11, 16])
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(p.panel)),
        border: iced::Border {
            radius: 11.0.into(),
            color: p.line,
            width: 1.0,
        },
        shadow: theme::shadow(&p),
        ..container::Style::default()
    })
    .into()
}
