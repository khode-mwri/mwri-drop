//! The send screen.

use iced::widget::{column, container, row, text, text_input, Space};
use iced::{Alignment, Element, Length};

use crate::engine::{human, Mode};
use crate::i18n::K;
use crate::theme;
use crate::ui::{self, Ctx, SHAPING};
use crate::{split_device, Message};

pub fn view<'a>(ctx: Ctx<'a>, picked: &[String], addr: &str, code: &str) -> Element<'a, Message> {
    let mut blocks: Vec<Element<'a, Message>> = Vec::new();
    blocks.push(ui::page_header(ctx, K::SendTitle, K::SendSubtitle));

    if let Some(err) = &ctx.snap.error {
        blocks.push(ui::error_bar(ctx, err));
    }

    blocks.push(selection_card(ctx, picked));
    blocks.push(target_card(ctx, addr, code, picked.is_empty()));

    if ctx.snap.mode == Mode::Sending {
        if let Some(p) = ctx.snap.progress {
            blocks.push(transfer_card(
                ctx,
                p.bytes_done,
                p.bytes_total,
                p.files_done,
                p.files_total,
            ));
        }
    } else if let Some(p) = ctx.snap.progress {
        if p.bytes_total > 0 && p.bytes_done >= p.bytes_total && !ctx.snap.rows.is_empty() {
            blocks.push(transfer_card(
                ctx,
                p.bytes_done,
                p.bytes_total,
                p.files_done,
                p.files_total,
            ));
        }
    }

    if !ctx.snap.rows.is_empty() {
        let mut col: Vec<Element<'a, Message>> = vec![ui::section_label(ctx, ctx.t(K::Files))];
        col.push(ui::spacer(8.0));
        col.push(ui::file_list(ctx, &ctx.snap.rows, 240.0));
        blocks.push(ui::card(ctx, column(col).width(Length::Fill)));
    }

    column(blocks)
        .spacing(theme::GAP)
        .width(Length::Fill)
        .align_x(ctx.align())
        .into()
}

fn selection_card<'a>(ctx: Ctx<'a>, picked: &[String]) -> Element<'a, Message> {
    let count = if picked.is_empty() {
        ctx.t(K::NothingSelected).to_string()
    } else {
        format!("{} {}", picked.len(), ctx.t(K::Selected))
    };

    let actions = row(ctx.order(vec![
        ui::ghost(ctx, ctx.t(K::AddFiles), Message::PickFiles),
        ui::ghost(ctx, ctx.t(K::AddFolder), Message::PickFolder),
        ui::ghost_if(
            ctx,
            ctx.t(K::Clear),
            !picked.is_empty(),
            Message::ClearPicked,
        ),
        Space::new(Length::Fill, Length::Fixed(0.0)).into(),
        ui::faint(ctx, count),
    ]))
    .spacing(8)
    .align_y(Alignment::Center);

    let mut rows: Vec<Element<'a, Message>> = Vec::new();
    for (i, path) in picked.iter().enumerate() {
        let remove = iced::widget::button(
            text(ctx.t(K::Remove))
                .size(11)
                .font(ui::REGULAR)
                .shaping(ui::SHAPING),
        )
        .padding([4, 9])
        .style(theme::ghost_button(ctx.mode))
        .on_press(Message::RemovePicked(i));

        rows.push(
            row(ctx.order(vec![
                text(shorten(path, 72))
                    .size(12)
                    .font(ui::REGULAR)
                    .shaping(SHAPING)
                    .style(theme::text_style(ctx.mode, theme::TextRole::Body))
                    .width(Length::Fill)
                    .align_x(ctx.align())
                    .into(),
                remove.into(),
            ]))
            .spacing(10)
            .align_y(Alignment::Center)
            .padding([4, 6])
            .width(Length::Fill)
            .into(),
        );
    }

    let mut col: Vec<Element<'a, Message>> = vec![
        ui::section_label(ctx, ctx.t(K::WhatToSend)),
        ui::spacer(8.0),
        actions.into(),
    ];
    if !rows.is_empty() {
        col.push(ui::spacer(10.0));
        col.push(
            container(
                iced::widget::scrollable(column(rows).spacing(1).width(Length::Fill))
                    .height(Length::Fixed(150.0)),
            )
            .padding(4)
            .width(Length::Fill)
            .style(theme::surface(ctx.mode))
            .into(),
        );
    }

    ui::card(ctx, column(col).width(Length::Fill).align_x(ctx.align()))
}

fn target_card<'a>(ctx: Ctx<'a>, addr: &str, code: &str, no_files: bool) -> Element<'a, Message> {
    let addr_field = column(vec![
        ui::section_label(ctx, ctx.t(K::ReceiverAddress)),
        ui::spacer(5.0),
        text_input("192.168.1.42:47820", addr)
            .on_input(Message::AddrChanged)
            .padding([9, 11])
            .size(12)
            .font(ui::REGULAR)
            .style(theme::field(ctx.mode))
            .into(),
        ui::spacer(4.0),
        ui::faint(ctx, ctx.t(K::AutoFind)),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let code_field = column(vec![
        ui::section_label(ctx, ctx.t(K::PairingCodeEnter)),
        ui::spacer(5.0),
        text_input("123456", code)
            .on_input(Message::CodeChanged)
            .padding([9, 11])
            .size(16)
            .font(ui::BOLD)
            .style(theme::field(ctx.mode))
            .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let search = ui::ghost_if(
        ctx,
        if ctx.snap.busy_discovering {
            ctx.t(K::Searching).to_string()
        } else {
            ctx.t(K::FindReceivers).to_string()
        },
        !ctx.snap.busy_discovering,
        Message::Discover,
    );

    let mut devices: Vec<Element<'a, Message>> = Vec::new();
    for (i, d) in ctx.snap.devices.iter().enumerate() {
        let (a, name, platform) = match split_device(d) {
            Some(v) => v,
            None => continue,
        };
        devices.push(
            iced::widget::button(
                text(format!("{name} · {a} · {platform}"))
                    .size(11)
                    .font(ui::REGULAR)
                    .shaping(SHAPING),
            )
            .padding([5, 10])
            .style(theme::ghost_button(ctx.mode))
            .on_press(Message::UseDevice(i))
            .into(),
        );
    }
    if devices.is_empty() && !ctx.snap.busy_discovering {
        devices.push(ui::faint(ctx, ctx.t(K::NoReceiverFound)));
    }

    // Receivers arrive from discovery, so the count is not ours to bound. A
    // single non-wrapping row silently clipped every chip past the fourth, and
    // left no way to reach them: keep a short list on one wrapping line, and
    // give a long one the same bounded scroll the file list uses.
    let devices_block: Element<'a, Message> = if devices.len() > 3 {
        iced::widget::scrollable(
            column(devices)
                .spacing(6)
                .width(Length::Fill)
                .align_x(ctx.align()),
        )
        .height(Length::Fixed(168.0))
        .into()
    } else {
        row(ctx.order(devices))
            .spacing(6)
            .width(Length::Fill)
            .wrap()
            .into()
    };

    let sending = ctx.snap.mode == Mode::Sending;
    let receiving = ctx.snap.mode == Mode::Receiving;
    let action = if sending {
        ui::danger(ctx, ctx.t(K::CancelSend), Message::CancelSend)
    } else {
        ui::primary_if(
            ctx,
            ctx.t(K::SendAction),
            code.len() == 6 && !no_files && !receiving,
            Message::StartSend,
        )
    };
    let blocked: Option<Element<'a, Message>> = if receiving {
        Some(ui::faint(ctx, ctx.t(K::SendBlockedByReceive)))
    } else {
        None
    };

    ui::card(
        ctx,
        column(vec![
            ui::section_label(ctx, ctx.t(K::Receiver)),
            ui::spacer(10.0),
            row(ctx.order(vec![
                addr_field.into(),
                column(vec![
                    code_field.into(),
                    ui::spacer(8.0),
                    row(ctx.order(vec![search])).into(),
                ])
                .width(Length::Fill)
                .into(),
            ]))
            .spacing(16)
            .width(Length::Fill)
            .into(),
            ui::spacer(12.0),
            devices_block,
            ui::spacer(16.0),
            row(ctx.order(vec![action, blocked.unwrap_or(ui::spacer(0.0))]))
                .spacing(12)
                .align_y(Alignment::Center)
                .into(),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
}

fn transfer_card<'a>(
    ctx: Ctx<'a>,
    done: u64,
    total: u64,
    files_done: u64,
    files_total: u64,
) -> Element<'a, Message> {
    let ratio = if total == 0 {
        0.0
    } else {
        done as f32 / total as f32
    };
    let pct = (ratio * 100.0).round() as i32;
    let finished = done >= total && total > 0;

    let left = text(format!("{pct}%"))
        .size(26)
        .font(ui::BOLD)
        .shaping(SHAPING)
        .style(theme::text_style(
            ctx.mode,
            if finished {
                theme::TextRole::Ok
            } else {
                theme::TextRole::Body
            },
        ));

    let right = column(vec![
        text(format!("{} / {}", human(done), human(total)))
            .size(12)
            .font(ui::REGULAR)
            .shaping(SHAPING)
            .style(theme::text_style(ctx.mode, theme::TextRole::Muted))
            .into(),
        text(format!("{} {files_done}/{files_total}", ctx.t(K::Files)))
            .size(11)
            .font(ui::REGULAR)
            .shaping(SHAPING)
            .style(theme::text_style(ctx.mode, theme::TextRole::Faint))
            .into(),
    ])
    .align_x(if ctx.rtl() {
        Alignment::Start
    } else {
        Alignment::End
    });

    let head = row(ctx.order(vec![
        left.into(),
        Space::new(Length::Fill, Length::Fixed(0.0)).into(),
        right.into(),
    ]))
    .spacing(10)
    .align_y(Alignment::Center)
    .width(Length::Fill);

    let mut col: Vec<Element<'a, Message>> = vec![head.into(), ui::spacer(10.0)];
    col.push(ui::progress_bar(ctx, ratio));

    // Throughput and time remaining, from the average rate since the transfer
    // started. An average rather than an instantaneous sample: a file transfer
    // reads far more evenly that way, and it needs no history to display.
    if !finished {
        if let Some(started) = ctx.snap.started {
            let secs = started.elapsed().as_secs_f32();
            if secs > 0.5 && done > 0 {
                let bps = done as f32 / secs;
                let left = (total.saturating_sub(done)) as f32 / bps;
                col.push(ui::spacer(8.0));
                col.push(
                    row(ctx.order(vec![
                        ui::faint(ctx, format!("{}: {}/s", ctx.t(K::Speed), human(bps as u64))),
                        ui::faint(ctx, "·"),
                        ui::faint(ctx, format!("{}: {}", ctx.t(K::TimeLeft), format_eta(left))),
                    ]))
                    .spacing(8)
                    .into(),
                );
            }
        }
    }

    if finished {
        col.push(ui::spacer(8.0));
        col.push(ui::muted(ctx, ctx.t(K::TransferDone)));
    }

    ui::card(ctx, column(col).width(Length::Fill).align_x(ctx.align()))
}

/// Seconds as something a person reads at a glance.
fn format_eta(secs: f32) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}

/// Show the tail of a long path so the useful part survives truncation.
fn shorten(path: &str, max: usize) -> String {
    let chars: Vec<char> = path.chars().collect();
    if chars.len() <= max {
        return path.to_string();
    }
    let tail: String = chars[chars.len() - max..].iter().collect();
    format!("…{}", tail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eta_reads_in_human_units() {
        assert_eq!(format_eta(0.0), "0s");
        assert_eq!(format_eta(42.4), "42s");
        assert_eq!(format_eta(90.0), "1m 30s");
        assert_eq!(format_eta(3725.0), "1h 2m");
        // A negative or absurd value must not produce nonsense.
        assert_eq!(format_eta(-5.0), "0s");
    }

    #[test]
    fn long_paths_keep_their_tail() {
        let p = "/very/deeply/nested/folder/structure/with/many/parts/file.txt";
        let s = shorten(p, 20);
        assert!(s.starts_with('…'));
        assert!(s.ends_with("file.txt"));
        assert_eq!(s.chars().count(), 21);
    }

    #[test]
    fn short_paths_are_untouched() {
        assert_eq!(shorten("/a/b.txt", 40), "/a/b.txt");
    }

    #[test]
    fn shortening_counts_characters_not_bytes() {
        // Persian paths must not be cut mid-glyph.
        let p = "پوشهٔ/بسیار/طولانی/برای/آزمایش/فایل.txt";
        let s = shorten(p, 12);
        assert!(s.ends_with("fایل.txt") || s.ends_with("فایل.txt") || s.ends_with(".txt"));
        assert!(s.chars().count() <= 13);
    }
}
