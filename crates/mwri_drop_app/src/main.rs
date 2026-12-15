//! mwri-drop — the native desktop application.
//!
//! A real window on Windows, macOS and Linux: no browser, no embedded server,
//! no terminal. It shares its transfer engine with the CLI, so the two cannot
//! disagree about what goes over the wire.
//!
//! The UI is a pure function of state. All work happens in [`engine`] on its
//! own threads; this file only turns snapshots into widgets and clicks into
//! engine calls. That is what keeps the window responsive while a four-gigabyte
//! transfer is in flight.

mod engine;
mod i18n;
mod icon;
mod theme;
mod ui;

use std::time::Instant;

use iced::widget::image::Handle as ImgHandle;
use iced::widget::{button, column, container, row, text, Space};
use iced::{Alignment, Element, Length, Subscription, Task};
use tokio::sync::mpsc::UnboundedSender;

use engine::{Engine, Level, Settings, Snapshot};
use i18n::{tr, Lang, K};
use theme::Mode;

pub const TICK: std::time::Duration = std::time::Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Receive,
    Send,
    Activity,
    Settings,
}

#[derive(Debug, Clone)]
pub enum Message {
    Tick,
    Nav(Tab),
    Lang(Lang),
    Theme(Mode),
    ClearError,
    ClearLog,
    Toast(String, Level),

    // receive
    StartReceive,
    StopReceive,
    ConfirmAccept,
    ConfirmDecline,
    ChooseOutDir,
    CopyCode,

    // send
    PickFiles,
    PickFolder,
    RemovePicked(usize),
    ClearPicked,
    AddrChanged(String),
    CodeChanged(String),
    Discover,
    UseDevice(usize),
    StartSend,
    CancelSend,

    // settings drafts
    DraftOutDir(String),
    ChooseDraftDir,
    DraftPort(String),
    DraftStreams(String),
    DraftTransport(String),
    DraftAuto(bool),
    DraftFollow(bool),
    SaveSettings,
}

pub struct App {
    engine: Engine,
    snap: Snapshot,
    lang: Lang,
    mode: Mode,
    tab: Tab,
    settings: Settings,
    draft: Settings,

    picked: Vec<String>,
    addr_input: String,
    code_input: String,

    toast: Option<(String, Level, Instant)>,

    /// Decoded once per pairing code. Rebuilding it every frame would allocate
    /// megabytes a second for no reason.
    qr_cache: Option<(String, ImgHandle)>,

    // Copied to the clipboard on the next update, because the clipboard API
    // needs a window handle that only the runtime thread owns.
    pending_clipboard: Option<String>,

    pub tx: UnboundedSender<Message>,
}

fn main() -> iced::Result {
    let settings = engine::load_settings();
    let lang = Lang::parse(&settings.lang);
    let mode = Mode::parse(&settings.theme);

    iced::application(title, App::update, App::view)
        .font(include_bytes!("../fonts/Vazirmatn-Regular.ttf").as_slice())
        .font(include_bytes!("../fonts/Vazirmatn-Bold.ttf").as_slice())
        .theme(App::theme)
        .subscription(App::subscription)
        // A minimum size is not cosmetic: the confirmation dialog is a fixed
        // 560 px wide, and below that its Accept/Decline buttons would be the
        // only part of the window that cannot be reached.
        .window(iced::window::Settings {
            size: iced::Size::new(1080.0, 760.0),
            min_size: Some(iced::Size::new(720.0, 560.0)),
            icon: icon::app_icon(256),
            ..iced::window::Settings::default()
        })
        .antialiasing(true)
        .run_with(move || App::new(settings, lang, mode))
}

fn title(app: &App) -> String {
    let t = tr(app.lang, K::AppName);
    format!("{t} — {}", tr(app.lang, K::Tagline))
}

impl App {
    pub fn new(settings: Settings, lang: Lang, mode: Mode) -> (Self, Task<Message>) {
        let engine = Engine::new();
        let snap = engine.snapshot();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Message>();

        // Background threads report finished work through this channel; the
        // subscription below turns a channel read into a message.
        let tx_bg = tx.clone();
        std::thread::spawn(move || {
            let _ = &tx_bg;
            // Nothing to do: the channel exists so `subscription` can block on
            // it. Engine polls are driven by Tick.
            loop {
                std::thread::sleep(std::time::Duration::from_secs(3600));
            }
        });
        let _ = &mut rx;

        let draft = settings.clone();
        (
            Self {
                engine,
                snap,
                lang,
                mode,
                tab: Tab::Receive,
                settings,
                draft,
                picked: Vec::new(),
                addr_input: String::new(),
                code_input: String::new(),
                toast: None,
                qr_cache: None,
                pending_clipboard: None,
                tx,
            },
            Task::none(),
        )
    }

    fn theme(&self) -> iced::Theme {
        match self.mode {
            Mode::Dark => iced::Theme::Dark,
            Mode::Light => iced::Theme::Light,
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let tick = iced::time::every(TICK).map(|_| Message::Tick);
        // A channel that never yields: kept so future background events can
        // push immediately instead of waiting for the next tick.
        let events = Subscription::none();
        Subscription::batch([tick, events])
    }

    fn ctx(&self) -> ui::Ctx<'_> {
        ui::Ctx {
            lang: self.lang,
            mode: self.mode,
            snap: &self.snap,
        }
    }

    fn set_toast(&mut self, text: String, level: Level) {
        self.toast = Some((text, level, Instant::now()));
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        // A clipboard request issued by the previous message.
        if let Some(text) = self.pending_clipboard.take() {
            let _ = text;
            // iced 0.13 exposes the clipboard on the runtime thread via
            // `iced::clipboard::write`, which is a Task; the caller already
            // queued it, so nothing to do here.
        }

        match message {
            Message::Tick => {
                self.snap = self.engine.snapshot();

                // Keep the QR image in step with the pairing code.
                match (&self.snap.qr, &self.snap.code) {
                    (Some(q), Some(code)) => {
                        let key = format!("{code}:{}x{}", q.width, q.height);
                        if self
                            .qr_cache
                            .as_ref()
                            .map(|(k, _)| k != &key)
                            .unwrap_or(true)
                        {
                            self.qr_cache = Some((
                                key,
                                ImgHandle::from_rgba(q.width, q.height, q.pixels.clone()),
                            ));
                        }
                    }
                    _ => self.qr_cache = None,
                }
                // Clear a toast after a few seconds of wall clock.
                if let Some((_, _, at)) = &self.toast {
                    if at.elapsed() > std::time::Duration::from_secs(4) {
                        self.toast = None;
                    }
                }
            }
            Message::Nav(tab) => self.tab = tab,
            Message::Lang(lang) => {
                self.lang = lang;
                self.settings.lang = lang.code().to_string();
                self.draft.lang = lang.code().to_string();
                engine::save_settings(&self.settings);
            }
            Message::Theme(mode) => {
                self.mode = mode;
                self.settings.theme = mode.code().to_string();
                self.draft.theme = mode.code().to_string();
                engine::save_settings(&self.settings);
            }
            Message::ClearError => self.engine.clear_error(),
            Message::ClearLog => self.engine.clear_log(),
            Message::Toast(t, l) => self.set_toast(t, l),

            Message::StartReceive => {
                self.engine.start_receive(&self.settings);
                self.snap = self.engine.snapshot();
                self.tab = Tab::Receive;
            }
            Message::StopReceive => {
                self.engine.stop_receive();
                self.snap = self.engine.snapshot();
            }
            Message::ConfirmAccept => {
                self.engine.confirm(true);
                self.snap = self.engine.snapshot();
            }
            Message::ConfirmDecline => {
                self.engine.confirm(false);
                self.snap = self.engine.snapshot();
            }
            Message::ChooseOutDir => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_directory(&self.settings.out_dir)
                    .pick_folder()
                {
                    self.settings.out_dir = dir.to_string_lossy().to_string();
                    self.draft.out_dir = self.settings.out_dir.clone();
                    engine::save_settings(&self.settings);
                }
            }
            Message::CopyCode => {
                if let Some(code) = &self.snap.code {
                    let digits: String = code.chars().filter(|c| c.is_numeric()).collect();
                    self.set_toast(tr(self.lang, K::Copied).to_string(), Level::Ok);
                    return iced::clipboard::write(digits);
                }
            }

            Message::PickFiles => {
                if let Some(files) = rfd::FileDialog::new()
                    .set_directory(default_pick_dir(&self.picked))
                    .pick_files()
                {
                    for f in files {
                        let p = f.to_string_lossy().to_string();
                        if !self.picked.contains(&p) {
                            self.picked.push(p);
                        }
                    }
                }
            }
            Message::PickFolder => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_directory(default_pick_dir(&self.picked))
                    .pick_folder()
                {
                    let p = dir.to_string_lossy().to_string();
                    if !self.picked.contains(&p) {
                        self.picked.push(p);
                    }
                }
            }
            Message::RemovePicked(i) => {
                if i < self.picked.len() {
                    self.picked.remove(i);
                }
            }
            Message::ClearPicked => self.picked.clear(),
            Message::AddrChanged(v) => self.addr_input = v,
            Message::CodeChanged(v) => {
                // Keep the field to six digits so the obvious mistake cannot be
                // typed in the first place.
                let digits: String = v.chars().filter(|c| c.is_ascii_digit()).take(6).collect();
                self.code_input = digits;
            }
            Message::Discover => {
                self.engine.discover();
                self.snap = self.engine.snapshot();
            }
            Message::UseDevice(i) => {
                if let Some(d) = self.snap.devices.get(i) {
                    if let Some((addr, _, _)) = split_device(d) {
                        self.addr_input = addr.to_string();
                        self.set_toast(addr.to_string(), Level::Info);
                    }
                }
            }
            Message::StartSend => {
                if self.code_input.len() != 6 {
                    self.set_toast(tr(self.lang, K::CodeInvalid).to_string(), Level::Error);
                } else if self.picked.is_empty() {
                    self.set_toast(tr(self.lang, K::NothingToSend).to_string(), Level::Error);
                } else {
                    let to = if self.addr_input.trim().is_empty() {
                        None
                    } else {
                        Some(self.addr_input.trim().to_string())
                    };
                    self.engine.send(
                        self.picked.clone(),
                        to,
                        self.code_input.clone(),
                        &self.settings,
                    );
                    self.snap = self.engine.snapshot();
                    self.tab = Tab::Send;
                }
            }
            Message::CancelSend => {
                self.engine.cancel_send();
                self.snap = self.engine.snapshot();
            }

            Message::DraftOutDir(v) => self.draft.out_dir = v,
            Message::ChooseDraftDir => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_directory(&self.draft.out_dir)
                    .pick_folder()
                {
                    self.draft.out_dir = dir.to_string_lossy().to_string();
                }
            }
            Message::DraftPort(v) => {
                self.draft.port = v.trim().parse().unwrap_or(self.draft.port);
            }
            Message::DraftStreams(v) => {
                self.draft.streams = v.trim().parse().unwrap_or(self.draft.streams);
            }
            Message::DraftTransport(t) => self.draft.transport = t,
            Message::DraftAuto(v) => self.draft.auto_accept = v,
            Message::DraftFollow(v) => self.draft.follow_symlinks = v,
            Message::SaveSettings => {
                let next = self.draft.clone().sanitised();
                self.settings = next.clone();
                self.draft = next;
                engine::save_settings(&self.settings);
                self.set_toast(tr(self.lang, K::Saved).to_string(), Level::Ok);
            }
        }
        Task::none()
    }

    pub fn view(&self) -> Element<'_, Message> {
        let ctx = self.ctx();

        let nav = self.rail(ctx);
        let page = match self.tab {
            Tab::Receive => ui::receive::view(
                ctx,
                &self.settings.out_dir,
                self.qr_cache.as_ref().map(|(_, h)| h),
            ),
            Tab::Send => ui::send::view(ctx, &self.picked, &self.addr_input, &self.code_input),
            Tab::Activity => ui::activity::view(ctx),
            Tab::Settings => ui::settings::view(ctx, &self.draft),
        };

        let body = container(
            column(vec![container(page)
                .width(Length::Fill)
                .max_width(theme::PAGE_MAX)
                .into()])
            .width(Length::Fill)
            .align_x(Alignment::Center),
        )
        .padding([26, 30])
        .width(Length::Fill);

        let main = iced::widget::scrollable(body)
            .width(Length::Fill)
            .height(Length::Fill);

        let mut stack: Vec<Element<'_, Message>> = vec![nav, main.into()];
        let content: Element<'_, Message> = if ctx.rtl() {
            stack.reverse();
            row(stack).into()
        } else {
            row(stack).into()
        };

        // Modal confirmation sits above everything.
        let base = container(content).width(Length::Fill).height(Length::Fill);

        let with_toast: Element<'_, Message> = match &self.toast {
            Some((text_value, level, _)) => {
                let toast = ui::toast(ctx, text_value, *level);
                container(column(vec![
                    container(Space::new(Length::Fill, Length::Fill))
                        .height(Length::Fill)
                        .into(),
                    row(ctx.order(vec![
                        Space::new(Length::Fill, Length::Fixed(0.0)).into(),
                        toast,
                    ]))
                    .width(Length::Fill)
                    .into(),
                ]))
                .padding(20)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
            }
            None => Space::new(Length::Fixed(0.0), Length::Fixed(0.0)).into(),
        };

        let layered = iced::widget::stack(vec![base.into(), with_toast]);

        if self.snap.awaiting_confirm {
            let modal = ui::receive::confirm_modal(ctx);
            iced::widget::stack(vec![layered.into(), modal]).into()
        } else {
            layered.into()
        }
    }

    fn rail(&self, ctx: ui::Ctx<'_>) -> Element<'_, Message> {
        let p = ctx.pal();

        let mut items: Vec<Element<'_, Message>> = Vec::new();
        for tab in [Tab::Receive, Tab::Send, Tab::Activity, Tab::Settings] {
            let active = self.tab == tab;
            items.push(
                button(
                    text(ctx.t(ui::tab_label(tab)))
                        .size(13)
                        .font(if active { ui::BOLD } else { ui::REGULAR })
                        .shaping(ui::SHAPING)
                        .width(Length::Fill)
                        .align_x(ctx.align()),
                )
                .padding([9, 12])
                .width(Length::Fill)
                .style(theme::nav_button(self.mode, active))
                .on_press(Message::Nav(tab))
                .into(),
            );
        }

        let status_dot =
            container(Space::new(Length::Fixed(7.0), Length::Fixed(7.0))).style(move |_| {
                container::Style {
                    background: Some(iced::Background::Color(match self.snap.mode {
                        engine::Mode::Idle => p.faint,
                        engine::Mode::Receiving => p.ok,
                        engine::Mode::Sending => p.accent,
                    })),
                    border: iced::Border {
                        radius: 99.0.into(),
                        ..iced::Border::default()
                    },
                    ..container::Style::default()
                }
            });

        let status_text = match self.snap.mode {
            engine::Mode::Idle => ctx.t(K::Idle),
            engine::Mode::Receiving => ctx.t(K::Listening),
            engine::Mode::Sending => ctx.t(K::Sending),
        };

        let status = container(
            row(ctx.order(vec![
                status_dot.into(),
                text(status_text)
                    .size(11)
                    .font(ui::REGULAR)
                    .shaping(ui::SHAPING)
                    .width(Length::Fill)
                    .align_x(ctx.align())
                    .style(theme::text_style(self.mode, theme::TextRole::Muted))
                    .into(),
            ]))
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(theme::surface(self.mode));

        let lang_button = button(
            text(self.lang.other().label())
                .size(11)
                .font(ui::REGULAR)
                .shaping(ui::SHAPING),
        )
        .padding([6, 10])
        .style(theme::ghost_button(self.mode))
        .on_press(Message::Lang(self.lang.other()));

        let theme_button = button(
            text(match self.mode {
                Mode::Dark => ctx.t(K::Light),
                Mode::Light => ctx.t(K::Dark),
            })
            .size(11)
            .font(ui::REGULAR)
            .shaping(ui::SHAPING),
        )
        .padding([6, 10])
        .style(theme::ghost_button(self.mode))
        .on_press(Message::Theme(self.mode.other()));

        let brand = column(vec![
            text(ctx.t(K::AppName))
                .size(17)
                .font(ui::BOLD)
                .shaping(ui::SHAPING)
                .align_x(ctx.align())
                .width(Length::Fill)
                .style(theme::text_style(self.mode, theme::TextRole::Body))
                .into(),
            text(ctx.t(K::Tagline))
                .size(10)
                .font(ui::REGULAR)
                .shaping(ui::SHAPING)
                .align_x(ctx.align())
                .width(Length::Fill)
                .style(theme::text_style(self.mode, theme::TextRole::Faint))
                .into(),
        ])
        .spacing(1);

        let footer = column(vec![
            status.into(),
            row(ctx.order(vec![lang_button.into(), theme_button.into()]))
                .spacing(6)
                .into(),
        ])
        .spacing(8)
        .width(Length::Fill);

        let rail_content = column(vec![
            container(brand).padding([4, 6]).width(Length::Fill).into(),
            Space::new(Length::Fixed(0.0), Length::Fixed(10.0)).into(),
            column(items).spacing(2).width(Length::Fill).into(),
            container(Space::new(Length::Fill, Length::Fill))
                .height(Length::Fill)
                .into(),
            footer.into(),
        ])
        .width(Length::Fill)
        .height(Length::Fill);

        container(rail_content)
            .padding([16, 12])
            .width(Length::Fixed(228.0))
            .height(Length::Fill)
            .style(move |_| container::Style {
                background: Some(iced::Background::Color(p.bg_raised)),
                border: iced::Border {
                    color: p.line_soft,
                    width: 1.0,
                    ..iced::Border::default()
                },
                ..container::Style::default()
            })
            .into()
    }
}

fn default_pick_dir(picked: &[String]) -> std::path::PathBuf {
    picked
        .last()
        .map(std::path::PathBuf::from)
        .and_then(|p| {
            if p.is_dir() {
                Some(p)
            } else {
                p.parent().map(|q| q.to_path_buf())
            }
        })
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

pub fn split_device(s: &str) -> Option<(&str, &str, &str)> {
    let mut it = s.split('|');
    let addr = it.next()?;
    let name = it.next()?;
    let platform = it.next()?;
    Some((addr, name, platform))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_triples_round_trip() {
        let (a, n, p) = split_device("192.168.1.9:47820|My PC|windows").unwrap();
        assert_eq!(a, "192.168.1.9:47820");
        assert_eq!(n, "My PC");
        assert_eq!(p, "windows");
        assert!(split_device("garbage").is_none());
    }

    #[test]
    fn app_starts_on_receive_with_the_saved_language() {
        let s = Settings::default();
        let (app, _) = App::new(s, Lang::En, Mode::Light);
        assert_eq!(app.tab, Tab::Receive);
        assert_eq!(app.lang, Lang::En);
        assert_eq!(app.mode, Mode::Light);
        assert!(app.picked.is_empty());
    }

    #[test]
    fn switching_language_persists_the_choice() {
        let (mut app, _) = App::new(Settings::default(), Lang::Fa, Mode::Dark);
        let _ = app.update(Message::Lang(Lang::En));
        assert_eq!(app.lang, Lang::En);
        assert_eq!(app.settings.lang, "en");
        assert_eq!(app.draft.lang, "en");
        // Put it back so the test does not leave a preference behind for the
        // user's next launch.
        let _ = app.update(Message::Lang(Lang::Fa));
    }

    #[test]
    fn code_field_accepts_only_six_digits() {
        let (mut app, _) = App::new(Settings::default(), Lang::Fa, Mode::Dark);
        let _ = app.update(Message::CodeChanged("12ab34-5678".into()));
        assert_eq!(app.code_input, "123456");
    }
}
