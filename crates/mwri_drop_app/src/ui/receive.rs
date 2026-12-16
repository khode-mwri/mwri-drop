//! The receive screen, and the confirmation dialog that guards the disk.

use iced::widget::{column, container, image, row, text, Space};
use iced::{Alignment, Element, Length};

use crate::engine::{human, Mode};
use crate::i18n::K;
use crate::theme;
use crate::ui::{self, Ctx, SHAPING};
use crate::Message;

/// Render a pairing code for display: three digits, a space, three digits.
///
/// The engine generates six ASCII digits, but this must not assume anything
/// about what it is given — a replayed log, a test, or a future protocol can
/// put anything in `Snapshot::code`. Counting characters rather than bytes is
/// what makes it safe: a Persian-Indic digit is two bytes for one character, so
/// the obvious `&code[0..3]` slicing is a panic waiting on a translation.
pub fn format_code(raw: &str) -> String {
    let digits: Vec<char> = raw.chars().filter(|c| c.is_numeric()).collect();
    let shown: String = if digits.len() == 6 {
        format!(
            "{} {}",
            digits[..3].iter().collect::<String>(),
            digits[3..].iter().collect::<String>()
        )
    } else {
        digits.into_iter().collect()
    };

    // A block of nothing is worse than a dash: the label above it says what the
    // space is for, so it must never be silently blank.
    if shown.is_empty() {
        "—".to_string()
    } else {
        shown
    }
}

pub fn view<'a>(
    ctx: Ctx<'a>,
    out_dir: &'a str,
    qr: Option<&'a image::Handle>,
) -> Element<'a, Message> {
    let mut blocks: Vec<Element<'a, Message>> = Vec::new();

    blocks.push(ui::page_header(ctx, K::ReceiveTitle, K::ReceiveSubtitle));

    if let Some(err) = &ctx.snap.error {
        blocks.push(ui::error_bar(ctx, err));
    }

    let live = ctx.snap.address.is_some();
    let busy = ctx.snap.mode == Mode::Receiving;

    if !busy {
        blocks.push(idle_card(ctx, out_dir));
    } else {
        blocks.push(pairing_card(ctx, qr));

        if let Some(p) = ctx.snap.progress {
            blocks.push(progress_card(
                ctx,
                p.bytes_done,
                p.bytes_total,
                p.files_done,
            ));
        } else {
            blocks.push(ui::card(
                ctx,
                column(vec![
                    ui::section_label(ctx, ctx.t(K::Waiting)),
                    ui::spacer(8.0),
                    ui::muted(ctx, ctx.t(K::WaitingForSender)),
                ])
                .width(Length::Fill),
            ));
        }

        if !ctx.snap.rows.is_empty() {
            let mut col: Vec<Element<'a, Message>> = vec![ui::section_label(ctx, ctx.t(K::Files))];
            col.push(ui::spacer(8.0));
            col.push(ui::file_list(ctx, &ctx.snap.rows, 260.0));
            blocks.push(ui::card(ctx, column(col).width(Length::Fill)));
        }
    }

    let _ = live;
    column(blocks)
        .spacing(theme::GAP)
        .width(Length::Fill)
        .align_x(ctx.align())
        .into()
}

fn idle_card<'a>(ctx: Ctx<'a>, out_dir: &'a str) -> Element<'a, Message> {
    let field = column(vec![
        ui::section_label(ctx, ctx.t(K::SaveTo)),
        ui::spacer(6.0),
        ui::inset(
            ctx,
            text(if out_dir.is_empty() { "…" } else { out_dir })
                .size(12)
                .font(ui::REGULAR)
                .shaping(SHAPING)
                .style(theme::text_style(ctx.mode, theme::TextRole::Muted))
                .width(Length::Fill)
                .align_x(ctx.align()),
        ),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let sending = ctx.snap.mode == Mode::Sending;
    let actions = row(ctx.order(vec![
        ui::ghost(ctx, ctx.t(K::Choose), Message::ChooseOutDir),
        ui::primary_if(ctx, ctx.t(K::ReceiveStart), !sending, Message::StartReceive),
    ]))
    .spacing(10)
    .align_y(Alignment::Center);
    let blocked: Option<Element<'a, Message>> = if sending {
        Some(ui::faint(ctx, ctx.t(K::ReceiveBlockedBySend)))
    } else {
        None
    };

    ui::card(
        ctx,
        column(vec![
            field.into(),
            ui::spacer(14.0),
            // A content-sized group has to be pinned to the reading edge: iced
            // lays a row out from the left whatever the language, so reversing
            // the children alone would leave the buttons hugging the left edge
            // of a right-to-left card.
            container(actions)
                .width(Length::Fill)
                .align_x(ctx.align())
                .into(),
            ui::spacer(if blocked.is_some() { 10.0 } else { 0.0 }),
            blocked.unwrap_or_else(|| ui::spacer(0.0)),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
}

fn pairing_card<'a>(ctx: Ctx<'a>, qr: Option<&image::Handle>) -> Element<'a, Message> {
    let code = ctx
        .snap
        .code
        .as_deref()
        .map(format_code)
        .unwrap_or_else(|| "—".into());

    let address = ctx
        .snap
        .address
        .as_deref()
        .filter(|a| !a.trim().is_empty())
        .unwrap_or("—");

    let code_block = column(vec![
        ui::section_label(ctx, ctx.t(K::PairingCode)),
        ui::spacer(4.0),
        text(code)
            .size(42)
            .font(ui::BOLD)
            .shaping(SHAPING)
            .align_x(ctx.align())
            .style(theme::text_style(ctx.mode, theme::TextRole::Accent))
            .into(),
        ui::spacer(4.0),
        ui::faint(ctx, ctx.t(K::CodeHint)),
        ui::spacer(12.0),
        ui::section_label(ctx, ctx.t(K::Address)),
        ui::spacer(4.0),
        text(address.to_string())
            .size(13)
            .font(ui::REGULAR)
            .shaping(SHAPING)
            .align_x(ctx.align())
            .style(theme::text_style(ctx.mode, theme::TextRole::Muted))
            .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let qr_block: Element<'a, Message> = match qr {
        Some(handle) => container(
            image(handle.clone())
                .width(Length::Fixed(196.0))
                .height(Length::Fixed(196.0)),
        )
        .padding(10)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(iced::Color::WHITE)),
            border: iced::Border {
                radius: 12.0.into(),
                ..iced::Border::default()
            },
            ..container::Style::default()
        })
        .into(),
        None => ui::inset(ctx, ui::faint(ctx, ctx.t(K::QrUnavailable))),
    };

    let actions = row(ctx.order(vec![
        ui::ghost(ctx, ctx.t(K::Copy), Message::CopyCode),
        ui::danger(ctx, ctx.t(K::ReceiveStop), Message::StopReceive),
    ]))
    .spacing(10);

    let right = column(vec![code_block.into(), ui::spacer(14.0), actions.into()])
        .width(Length::Fill)
        .align_x(ctx.align());

    let body = row(ctx.order(vec![qr_block, right.into()]))
        .spacing(22)
        .align_y(Alignment::Center)
        .width(Length::Fill);

    container(ui::card(ctx, body))
        .style(move |_| container::Style {
            ..container::Style::default()
        })
        .into()
}

fn progress_card<'a>(ctx: Ctx<'a>, done: u64, total: u64, files_done: u64) -> Element<'a, Message> {
    let ratio = if total == 0 {
        0.0
    } else {
        done as f32 / total as f32
    };
    let pct = (ratio * 100.0).round() as i32;

    let left = text(format!("{pct}%"))
        .size(26)
        .font(ui::BOLD)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Body));

    let right = text(format!("{} / {}", human(done), human(total)))
        .size(12)
        .font(ui::REGULAR)
        .shaping(SHAPING)
        .align_x(ctx.align())
        .style(theme::text_style(ctx.mode, theme::TextRole::Muted));

    let head = row(ctx.order(vec![left.into(), right.into()]))
        .spacing(10)
        .align_y(Alignment::End)
        .width(Length::Fill);

    let mut col: Vec<Element<'a, Message>> = vec![head.into(), ui::spacer(10.0)];
    col.push(ui::progress_bar(ctx, ratio));
    if files_done > 0 {
        col.push(ui::spacer(8.0));
        col.push(ui::faint(ctx, format!("{}: {files_done}", ctx.t(K::Files))));
    }

    ui::card(ctx, column(col).width(Length::Fill).align_x(ctx.align()))
}

/// The dialog shown before anything is written to disk.
pub fn confirm_modal<'a>(ctx: Ctx<'a>) -> Element<'a, Message> {
    let p = ctx.pal();

    let head = row(ctx.order(vec![
        ui::heading(ctx, ctx.t(K::IncomingTitle)),
        Space::new(Length::Fill, Length::Fixed(0.0)).into(),
    ]))
    .width(Length::Fill);

    let summary = ui::faint(
        ctx,
        format!(
            "{}: {} · {} {}",
            ctx.t(K::TotalSize),
            human(ctx.snap.confirm_total),
            ctx.snap.confirm_files.len(),
            ctx.t(K::Files)
        ),
    );

    let mut items: Vec<Element<'a, Message>> = Vec::new();
    for f in &ctx.snap.confirm_files {
        items.push(ui::file_row(ctx, &f.rel_path, f.size, f.state));
    }
    let list = container(
        iced::widget::scrollable(column(items).spacing(1).width(Length::Fill))
            .height(Length::Fixed(240.0)),
    )
    .padding(4)
    .width(Length::Fill)
    .style(theme::surface(ctx.mode));

    let actions = row(ctx.order(vec![
        ui::danger(ctx, ctx.t(K::Decline), Message::ConfirmDecline),
        ui::primary(ctx, ctx.t(K::Accept), Message::ConfirmAccept),
    ]))
    .spacing(10);

    let dialog = container(
        column(vec![
            head.into(),
            ui::spacer(6.0),
            ui::muted(ctx, ctx.t(K::IncomingBody)),
            ui::spacer(12.0),
            summary,
            ui::spacer(8.0),
            list.into(),
            ui::spacer(14.0),
            container(actions)
                .width(Length::Fill)
                .align_x(ctx.align())
                .into(),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
    .padding(22)
    // A Fill width clamped to 560: on a wide window this is the same 560 px
    // dialog as a fixed width would give, but a window dragged narrower than
    // that shrinks the dialog instead of pushing the Accept button off-screen —
    // which, for a modal that is the only way to answer a transfer, would leave
    // the user with nothing to click.
    .width(Length::Fill)
    .max_width(560.0)
    .style(move |_| container::Style {
        background: Some(iced::Background::Color(p.panel)),
        border: iced::Border {
            radius: 18.0.into(),
            color: p.line,
            width: 1.0,
        },
        shadow: theme::shadow(&p),
        ..container::Style::default()
    });

    // Scrim: a full-size dim panel with the dialog centred on top.
    let scrim = container(container(dialog).center(Length::Fill))
        .width(Length::Fill)
        .height(Length::Fill)
        .style(move |_| container::Style {
            background: Some(iced::Background::Color(theme::alpha(
                iced::Color::BLACK,
                0.62,
            ))),
            ..container::Style::default()
        });

    // `opaque` is iced's marker for "this layer swallows pointer events". A
    // plain container does not: clicks outside the dialog fell through the
    // scrim to the buttons underneath it, so a stray click on the dimmed area
    // could press "Stop" or switch tabs while a modal asked a question.
    iced::widget::opaque(scrim)
}
