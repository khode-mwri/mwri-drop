//! Settings: everything here is persisted, so the window opens the way it was
//! left.

use iced::widget::{column, row, text_input};
use iced::{Alignment, Element, Length};

use crate::engine::Settings;
use crate::i18n::K;
use crate::theme;
use crate::ui::{self, Ctx};
use crate::Message;

pub fn view<'a>(ctx: Ctx<'a>, draft: &Settings) -> Element<'a, Message> {
    let blocks: Vec<Element<'a, Message>> = vec![
        ui::page_header(ctx, K::SettingsTitle, K::SettingsSubtitle),
        transfer_card(ctx, draft),
        behaviour_card(ctx, draft),
        about_card(ctx),
    ];

    column(blocks)
        .spacing(theme::GAP)
        .width(Length::Fill)
        .align_x(ctx.align())
        .into()
}

fn transfer_card<'a>(ctx: Ctx<'a>, draft: &Settings) -> Element<'a, Message> {
    let out = column(vec![
        ui::section_label(ctx, ctx.t(K::DefaultSaveFolder)),
        ui::spacer(5.0),
        text_input("…", &draft.out_dir)
            .on_input(Message::DraftOutDir)
            .padding([9, 11])
            .size(12)
            .font(ui::REGULAR)
            .style(theme::field(ctx.mode))
            .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let port = column(vec![
        ui::section_label(ctx, ctx.t(K::ListenPort)),
        ui::spacer(5.0),
        text_input("47820", &draft.port.to_string())
            .on_input(Message::DraftPort)
            .padding([9, 11])
            .size(12)
            .font(ui::REGULAR)
            .style(theme::field(ctx.mode))
            .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let streams = column(vec![
        ui::section_label(ctx, ctx.t(K::ParallelStreams)),
        ui::spacer(5.0),
        text_input("4", &draft.streams.to_string())
            .on_input(Message::DraftStreams)
            .padding([9, 11])
            .size(12)
            .font(ui::REGULAR)
            .style(theme::field(ctx.mode))
            .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let is_quic = draft.transport == "quic";
    let transport = column(vec![
        ui::section_label(ctx, ctx.t(K::Transport)),
        ui::spacer(6.0),
        row(ctx.order(vec![
            ui::ghost_if(
                ctx,
                ctx.t(K::TransportTcp),
                is_quic,
                Message::DraftTransport("tcp".into()),
            ),
            ui::ghost_if(
                ctx,
                ctx.t(K::TransportQuic),
                !is_quic,
                Message::DraftTransport("quic".into()),
            ),
        ]))
        .spacing(6)
        .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let choose = ui::ghost(ctx, ctx.t(K::Choose), Message::ChooseDraftDir);

    ui::card(
        ctx,
        column(vec![
            ui::section_label(ctx, ctx.t(K::SettingsTitle)),
            ui::spacer(10.0),
            row(ctx.order(vec![out.into(), choose]))
                .spacing(10)
                .align_y(Alignment::End)
                .into(),
            ui::spacer(14.0),
            row(ctx.order(vec![port.into(), streams.into()]))
                .spacing(14)
                .width(Length::Fill)
                .into(),
            ui::spacer(14.0),
            transport.into(),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
}

fn behaviour_card<'a>(ctx: Ctx<'a>, draft: &Settings) -> Element<'a, Message> {
    let auto = column(vec![
        ui::section_label(ctx, ctx.t(K::AutoAccept)),
        ui::spacer(6.0),
        row(ctx.order(vec![
            ui::ghost_if(
                ctx,
                ctx.t(K::AutoAcceptNo),
                draft.auto_accept,
                Message::DraftAuto(false),
            ),
            ui::ghost_if(
                ctx,
                ctx.t(K::AutoAcceptYes),
                !draft.auto_accept,
                Message::DraftAuto(true),
            ),
        ]))
        .spacing(6)
        .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    let links = column(vec![
        ui::section_label(ctx, ctx.t(K::Symlinks)),
        ui::spacer(6.0),
        row(ctx.order(vec![
            ui::ghost_if(
                ctx,
                ctx.t(K::SymlinksSkip),
                draft.follow_symlinks,
                Message::DraftFollow(false),
            ),
            ui::ghost_if(
                ctx,
                ctx.t(K::SymlinksFollow),
                !draft.follow_symlinks,
                Message::DraftFollow(true),
            ),
        ]))
        .spacing(6)
        .into(),
    ])
    .spacing(0)
    .width(Length::Fill)
    .align_x(ctx.align());

    ui::card(
        ctx,
        column(vec![
            row(ctx.order(vec![auto.into(), links.into()]))
                .spacing(16)
                .width(Length::Fill)
                .into(),
            ui::spacer(18.0),
            row(ctx.order(vec![ui::primary(
                ctx,
                ctx.t(K::SaveSettings),
                Message::SaveSettings,
            )]))
            .into(),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
}

fn about_card<'a>(ctx: Ctx<'a>) -> Element<'a, Message> {
    ui::card(
        ctx,
        column(vec![
            ui::section_label(ctx, ctx.t(K::About)),
            ui::spacer(8.0),
            ui::muted(ctx, ctx.t(K::AboutBody)),
            ui::spacer(12.0),
            row(ctx.order(vec![
                ui::faint(
                    ctx,
                    format!("{}: {}", ctx.t(K::Version), mwri_drop_core::VERSION),
                ),
                ui::faint(ctx, format!("· {}", mwri_drop_core::platform_tag())),
            ]))
            .spacing(8)
            .into(),
        ])
        .width(Length::Fill)
        .align_x(ctx.align()),
    )
}
