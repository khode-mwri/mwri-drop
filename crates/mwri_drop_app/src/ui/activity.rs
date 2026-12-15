//! The activity log.

use iced::widget::{column, row, Space};
use iced::{Alignment, Element, Length};

use crate::i18n::K;
use crate::theme;
use crate::ui::{self, Ctx};
use crate::Message;

pub fn view<'a>(ctx: Ctx<'a>) -> Element<'a, Message> {
    let head = row(ctx.order(vec![
        ui::page_header(ctx, K::ActivityTitle, K::ActivitySubtitle),
        ui::ghost_if(
            ctx,
            ctx.t(K::ClearLog),
            !ctx.snap.log.is_empty(),
            Message::ClearLog,
        ),
    ]))
    .spacing(14)
    .align_y(Alignment::Start)
    .width(Length::Fill);

    let body = if ctx.snap.log.is_empty() {
        ui::log_view(ctx, &[])
    } else {
        // Newest first: the thing that just happened is what the user is
        // looking at the window for.
        let mut lines = ctx.snap.log.clone();
        lines.reverse();
        ui::log_view(ctx, &lines)
    };

    column(vec![
        head.into(),
        Space::new(Length::Fixed(0.0), Length::Fixed(theme::GAP)).into(),
        body,
    ])
    .width(Length::Fill)
    .align_x(ctx.align())
    .into()
}
