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
        // One timer. Everything else is polled through the engine snapshot.
        iced::time::every(TICK).map(|_| Message::Tick)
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

    /// Keep the QR image in step with the pairing code. Decoded once per code:
    /// rebuilding it on every frame would allocate megabytes a second.
    fn sync_qr(&mut self) {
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
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Tick => {
                self.snap = self.engine.snapshot();
                self.sync_qr();
                // Clear a toast after a few seconds of wall clock.
                if let Some((_, _, at)) = &self.toast {
                    if at.elapsed() > std::time::Duration::from_secs(4) {
                        self.toast = None;
                    }
                }
            }
            Message::Nav(tab) => {
                self.tab = tab;
                // A send's error belongs to the send screen; carrying it to
                // every other tab made unrelated pages show a red banner. The
                // activity log keeps the full record.
                self.engine.clear_error();
                self.snap = self.engine.snapshot();
            }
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
            Message::ClearError => {
                self.engine.clear_error();
                self.snap = self.engine.snapshot();
            }
            Message::ClearLog => self.engine.clear_log(),

            Message::StartReceive => {
                self.engine.start_receive(&self.settings);
                self.snap = self.engine.snapshot();
                // The QR is part of the snapshot. Turning it into an image
                // handle has to happen now, not on the next timer tick:
                // otherwise the screen the user just asked for shows the
                // code, the address and "QR unavailable" for up to 250 ms.
                self.sync_qr();
                self.tab = Tab::Receive;
            }
            Message::StopReceive => {
                self.engine.stop_receive();
                self.snap = self.engine.snapshot();
                self.sync_qr();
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
                // Keep the field to six digits, and fold Persian-Indic and
                // Arabic-Indic digits to ASCII. The code is generated as ASCII
                // and the core only accepts ASCII, so on a Persian keyboard
                // typing the digits as they are written in the interface used
                // to leave the field completely empty — the keystrokes were
                // discarded with no feedback.
                self.code_input = normalise_digits(&v);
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

/// Keep up to six digits from any digit set, folded to ASCII.
fn normalise_digits(input: &str) -> String {
    input
        .chars()
        .filter_map(|c| match c {
            '0'..='9' => Some(c),
            // Persian-Indic ۰..۹ (U+06F0..U+06F9)
            '\u{06F0}'..='\u{06F9}' => Some(char::from_u32('0' as u32 + (c as u32 - 0x06F0))?),
            // Arabic-Indic ٠..٩ (U+0660..U+0669)
            '\u{0660}'..='\u{0669}' => Some(char::from_u32('0' as u32 + (c as u32 - 0x0660))?),
            _ => None,
        })
        .take(6)
        .collect()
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

    /// A unique directory under the system temp, cleaned up on drop.
    struct TempDir {
        path: std::path::PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU32, Ordering};
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "mwri-drop-app-unit-{}-{tag}-{nanos}-{n}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self { path }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("bind");
        let port = l.local_addr().expect("addr").port();
        drop(l);
        port
    }

    fn settings_in(dir: &std::path::Path) -> Settings {
        Settings {
            out_dir: dir.to_string_lossy().to_string(),
            port: free_port(),
            streams: 2,
            transport: "tcp".into(),
            auto_accept: true,
            follow_symlinks: false,
            lang: "en".into(),
            theme: "dark".into(),
        }
    }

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
        // Point every platform's config root at a temp directory. Without
        // this, running the tests overwrote the developer's own saved
        // settings — including the language and theme they had chosen.
        let tmp = TempDir::new("lang");
        let prev: Vec<(&str, Option<std::ffi::OsString>)> =
            ["LOCALAPPDATA", "XDG_CONFIG_HOME", "HOME"]
                .iter()
                .map(|k| (*k, std::env::var_os(k)))
                .collect();
        for k in ["LOCALAPPDATA", "XDG_CONFIG_HOME", "HOME"] {
            std::env::set_var(k, &tmp.path);
        }

        let (mut app, _) = App::new(Settings::default(), Lang::Fa, Mode::Dark);
        let _ = app.update(Message::Lang(Lang::En));
        assert_eq!(app.lang, Lang::En);
        assert_eq!(app.settings.lang, "en");
        assert_eq!(app.draft.lang, "en");

        let saved = engine::load_settings();
        assert_eq!(
            saved.lang, "en",
            "the language choice was not written to disk"
        );

        for (k, v) in prev {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }

    #[test]
    fn code_field_accepts_only_six_digits() {
        let (mut app, _) = App::new(Settings::default(), Lang::Fa, Mode::Dark);
        let _ = app.update(Message::CodeChanged("12ab34-5678".into()));
        assert_eq!(app.code_input, "123456");
    }

    #[test]
    fn persian_and_arabic_digits_are_folded_to_ascii() {
        // A Persian keyboard produces these; silently discarding every
        // keystroke left the field empty with no explanation.
        assert_eq!(normalise_digits("۱۲۳۴۵۶"), "123456");
        assert_eq!(normalise_digits("١٢٣٤٥٦"), "123456");
        assert_eq!(normalise_digits("12 ۳۴ ۵۶"), "123456");
        assert_eq!(normalise_digits("1234567"), "123456");
        assert_eq!(normalise_digits("abc"), "");

        let (mut app, _) = App::new(Settings::default(), Lang::Fa, Mode::Dark);
        let _ = app.update(Message::CodeChanged("۴۸۱۹۰۵".into()));
        assert_eq!(
            app.code_input, "481905",
            "a Persian-digit pairing code was not accepted"
        );
    }

    #[test]
    fn starting_and_stopping_a_receiver_updates_the_window() {
        let tmp = TempDir::new("recv");
        let settings = settings_in(&tmp.path);
        let (mut app, _) = App::new(settings.clone(), Lang::Fa, Mode::Dark);

        let _ = app.update(Message::StartReceive);
        // The port was free, so this must have worked; retry once if a
        // parallel test picked the same port between reservation and bind.
        if app.snap.mode != engine::Mode::Receiving {
            let mut retry = settings.clone();
            retry.port = free_port();
            app.settings = retry.clone();
            let _ = app.update(Message::StartReceive);
        }
        assert_eq!(
            app.snap.mode,
            engine::Mode::Receiving,
            "StartReceive did not start listening: error={:?}",
            app.snap.error
        );
        assert!(app.snap.code.as_ref().is_some_and(|c| c.len() == 6));
        assert!(app.snap.address.is_some());
        assert!(app.snap.qr.is_some(), "no QR for the pairing code");

        // The QR must be ready on the very frame the receiver starts, not one
        // timer tick later; and the window has to build in that state.
        assert!(
            app.qr_cache.is_some(),
            "the QR was not ready on the frame the receiver started"
        );
        let _ = app.view();
        let _ = app.update(Message::Tick);
        let _ = app.view();

        let _ = app.update(Message::StopReceive);
        assert_eq!(app.snap.mode, engine::Mode::Idle);
        assert!(app.snap.code.is_none(), "a stopped receiver kept its code");
        assert!(app.snap.address.is_none());
        let _ = app.view();
    }

    #[test]
    fn the_send_button_explains_what_is_missing() {
        let (mut app, _) = App::new(Settings::default(), Lang::En, Mode::Dark);

        let _ = app.update(Message::CodeChanged("123".into()));
        let _ = app.update(Message::StartSend);
        assert!(app.toast.is_some(), "a short code produced no feedback");
        assert_eq!(app.snap.mode, engine::Mode::Idle);

        app.code_input = "123456".into();
        app.set_toast(String::new(), Level::Info);
        let _ = app.update(Message::StartSend);
        let toast = app
            .toast
            .as_ref()
            .map(|(t, _, _)| t.clone())
            .unwrap_or_default();
        assert!(
            toast.contains("Choose something"),
            "sending with no files produced an unhelpful toast: {toast:?}"
        );
        assert_eq!(app.snap.mode, engine::Mode::Idle);
    }

    #[test]
    fn navigation_clears_the_previous_screens_error() {
        let tmp = TempDir::new("nav");
        let mut settings = settings_in(&tmp.path);
        // Hold the port so starting fails and produces an error.
        let holder = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("hold");
        settings.port = holder.local_addr().unwrap().port();
        let (mut app, _) = App::new(settings, Lang::En, Mode::Dark);

        let _ = app.update(Message::StartReceive);
        assert!(app.snap.error.is_some(), "a busy port produced no error");

        let _ = app.update(Message::Nav(Tab::Send));
        assert_eq!(app.tab, Tab::Send);
        assert!(
            app.snap.error.is_none(),
            "the receive error followed the user to the send screen"
        );
        drop(holder);
    }

    /// Lay the real window out at a given size with the CPU renderer (no GPU,
    /// no window). Returns the layout tree, which is what a widget-tree test
    /// cannot see.
    fn layout_of(app: &App, width: f32, height: f32) -> iced::advanced::layout::Node {
        use iced::advanced::layout;
        use iced::advanced::widget::Tree;

        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::default(),
            iced::Pixels(16.0),
        ));
        let limits = layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, height));
        let element = app.view();
        let mut tree = Tree::new(element.as_widget());
        element.as_widget().layout(&mut tree, &renderer, &limits)
    }

    fn all_bounds(node: &iced::advanced::layout::Node, out: &mut Vec<iced::Rectangle>) {
        out.push(node.bounds());
        for child in node.children() {
            all_bounds(child, out);
        }
    }

    /// The layout of the real window must give the page a real height. A
    /// `Row`'s default height in iced is `Shrink`; a `Fill`-height child inside
    /// such a row is laid out against a cross-axis size of zero, so content can
    /// vanish even though the widget tree is perfectly well-formed. That is
    /// exactly the class of bug a widget-tree smoke test cannot see.
    #[test]
    fn the_window_layout_gives_the_page_real_height() {
        let tmp = TempDir::new("layout");
        let settings = settings_in(&tmp.path);
        let (mut app, _) = App::new(settings, Lang::Fa, Mode::Dark);
        let _ = app.update(Message::StartReceive);

        let node = layout_of(&app, 1080.0, 760.0);
        let root = node.bounds();
        assert!(
            root.height > 700.0 && root.width > 1000.0,
            "the window root has no size: {:.0}x{:.0}",
            root.width,
            root.height
        );

        let mut bounds = Vec::new();
        all_bounds(&node, &mut bounds);
        let tallest = bounds.iter().map(|b| b.height).fold(0.0f32, f32::max);
        assert!(
            tallest > 700.0,
            "no region has real height; the row collapsed its Fill-height children \
             (tallest={tallest:.0})"
        );

        // The page column: something about a full window wide, nearly a full
        // window tall — the scrollable, not its (shorter) content.
        let page = bounds
            .iter()
            .filter(|b| b.height > 700.0 && b.width > 600.0 && b.width < 1000.0)
            .count();
        assert!(
            page > 0,
            "the main page has no scrollable region of full height"
        );
    }

    /// In Persian the rail belongs on the right; in English on the left. iced
    /// has no RTL layout mode, so this is implemented by reordering the row's
    /// children — and if that ordering is ever dropped, only a layout check
    /// notices: the widget tree is identical either way.
    #[test]
    fn the_rail_mirrors_for_persian() {
        let tmp = TempDir::new("rtl");
        let settings = settings_in(&tmp.path);
        let rail = |lang: Lang| -> f32 {
            let (app, _) = App::new(settings.clone(), lang, Mode::Dark);
            let node = layout_of(&app, 1080.0, 760.0);
            let mut bounds = Vec::new();
            all_bounds(&node, &mut bounds);
            bounds
                .iter()
                .find(|b| (b.width - 228.0).abs() < 0.5 && b.height > 700.0)
                .map(|b| b.x)
                .unwrap_or_else(|| panic!("no rail of width 228 found for {lang:?}"))
        };

        assert!(
            (rail(Lang::Fa) - (1080.0 - 228.0)).abs() < 0.5,
            "the rail is not on the right in Persian (x={})",
            rail(Lang::Fa)
        );
        assert!(
            rail(Lang::En).abs() < 0.5,
            "the rail is not on the left in English (x={})",
            rail(Lang::En)
        );
    }

    /// The whole receive flow driven through the application's own message
    /// loop: Start, a real sender over a real socket, the confirmation prompt
    /// arriving as state, Accept, the completed rows, and the file on disk.
    /// This is the path a user takes and the one the engine tests cannot see:
    /// from the app's point of view the prompt is a snapshot field that must
    /// appear on time, and the accept is a message that must reach the engine.
    #[test]
    fn a_receive_flow_through_the_application_completes() {
        use mwri_drop_core::handshake::PairingCode;
        use mwri_drop_core::transfer::{self, Progress, SendConfig};

        let tmp = TempDir::new("appflow");
        let src = tmp.path.join("hello.txt");
        let payload = b"a whole receive flow through the app\n".repeat(12);
        std::fs::write(&src, &payload).expect("write the payload");
        let out = tmp.path.join("out");

        let mut settings = settings_in(&out);
        settings.auto_accept = false;
        let (mut app, _) = App::new(settings.clone(), Lang::Fa, Mode::Dark);

        let _ = app.update(Message::StartReceive);
        if app.snap.mode != engine::Mode::Receiving {
            let mut retry = settings.clone();
            retry.port = free_port();
            app.settings = retry;
            let _ = app.update(Message::StartReceive);
        }
        assert_eq!(
            app.snap.mode,
            engine::Mode::Receiving,
            "the receiver did not start: {:?}",
            app.snap.error
        );
        let code = app
            .snap
            .code
            .clone()
            .expect("no pairing code in the window");
        let port = app.settings.port;

        let sender = std::thread::spawn(move || -> Result<u64, String> {
            let mut warnings = Vec::new();
            let files = transfer::collect_sources(std::slice::from_ref(&src), false, &mut |w| {
                warnings.push(w)
            })
            .map_err(|e| e.to_string())?;
            let total: u64 = files.iter().map(|f| f.size).sum();
            let progress = Progress::new(total, files.len() as u64);
            let mut cfg = SendConfig::new(PairingCode::parse(&code).expect("valid code"));
            cfg.streams = 2;
            cfg.deadline = std::time::Duration::from_secs(20);
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .map_err(|e| e.to_string())?;
            let addr = format!("127.0.0.1:{port}").parse().expect("addr");
            rt.block_on(transfer::send_to(addr, files, cfg, progress))
                .map(|r| r.bytes_sent)
                .map_err(|e| e.to_string())
        });

        // Drive the window's timer until the prompt state shows up.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let _ = app.update(Message::Tick);
            if app.snap.awaiting_confirm {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the confirmation prompt never arrived: {:?}",
                app.snap.error
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(app.snap.confirm_files.len(), 1);
        assert_eq!(app.snap.confirm_total, payload.len() as u64);
        // The window has to build with the modal on top.
        let _ = app.view();

        let _ = app.update(Message::ConfirmAccept);

        let bytes = sender
            .join()
            .expect("sender thread")
            .expect("sender failed");
        assert_eq!(bytes, payload.len() as u64);

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        loop {
            let _ = app.update(Message::Tick);
            if !app.snap.rows.is_empty()
                && app
                    .snap
                    .rows
                    .iter()
                    .all(|r| r.state == engine::RowState::Done)
            {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the transfer never completed in the window: {:?}",
                app.snap.error
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(
            app.snap.error.is_none(),
            "a successful receive left an error: {:?}",
            app.snap.error
        );
        let landed = out.join("hello.txt");
        assert!(
            landed.is_file(),
            "the file never landed in {}",
            out.display()
        );
        assert_eq!(std::fs::read(&landed).expect("read"), payload);
        let _ = app.view();

        let _ = app.update(Message::StopReceive);
        assert_eq!(app.snap.mode, engine::Mode::Idle);
    }

    /// Draw the real window into a PNG with the CPU renderer and no window,
    /// for visual review. The renderer is the tiny-skia backend (no GPU), and
    /// iced writes its pixels in BGRA order, so red and blue are swapped back
    /// before saving.
    ///
    /// One caveat when reading these images: iced's tiny-skia backend does not
    /// clip a text field's contents to the field (its editor path carries
    /// `clip_bounds: _, // TODO`), so a long value can be seen spilling past
    /// its box. The wgpu backend clips it; that overflow is not an app bug.
    fn render_to_png(app: &App, dir: &std::path::Path, name: &str) {
        use iced::advanced::layout;
        use iced::advanced::widget::Tree;

        let width = 1080.0f32;
        let height = 760.0f32;

        let renderer = iced::Renderer::Secondary(iced_tiny_skia::Renderer::new(
            iced::Font::default(),
            iced::Pixels(16.0),
        ));
        let limits = layout::Limits::new(iced::Size::ZERO, iced::Size::new(width, height));
        let element = app.view();
        let mut tree = Tree::new(element.as_widget());
        let node = element.as_widget().layout(&mut tree, &renderer, &limits);

        if std::env::var_os("MWRI_LAYOUT_DUMP").is_some() {
            fn walk(l: layout::Layout<'_>, out: &mut Vec<String>) {
                let b = l.bounds();
                let children: Vec<_> = l.children().collect();
                if children.is_empty() {
                    if b.width > 0.0 && b.height > 0.0 {
                        out.push(format!(
                            "x={:.0} y={:.0} w={:.0} h={:.0}",
                            b.x, b.y, b.width, b.height
                        ));
                    }
                } else {
                    for c in children {
                        walk(c, out);
                    }
                }
            }
            let mut leaves = Vec::new();
            walk(layout::Layout::new(&node), &mut leaves);
            let _ = std::fs::write(dir.join(format!("{name}.layout.txt")), leaves.join("\n"));
        }

        let mut renderer = renderer;
        let viewport = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width,
            height,
        };
        let style = iced::advanced::renderer::Style {
            text_color: iced::Color::WHITE,
        };
        element.as_widget().draw(
            &tree,
            &mut renderer,
            &iced::Theme::Dark,
            &style,
            layout::Layout::new(&node),
            iced::mouse::Cursor::Unavailable,
            &viewport,
        );

        let iced::Renderer::Secondary(mut tiny) = renderer else {
            panic!("renderer was not the CPU backend");
        };

        let mut pixmap =
            tiny_skia::Pixmap::new(width as u32, height as u32).expect("create pixmap");
        let mut mask = tiny_skia::Mask::new(width as u32, height as u32).expect("create mask");
        let vp = iced::advanced::graphics::Viewport::with_physical_size(
            iced::Size::new(width as u32, height as u32),
            1.0,
        );
        let damage = [iced::Rectangle::with_size(iced::Size::new(width, height))];
        let mut pixels = pixmap.as_mut();
        // The window background comes from the active palette; the real app
        // gets the same colour from iced's window clear, driven by the Theme.
        let background = crate::theme::palette(app.mode).bg;
        tiny.draw(
            &mut pixels,
            &mut mask,
            &vp,
            &damage,
            background,
            &[] as &[&str],
        );

        for px in pixmap.data_mut().chunks_exact_mut(4) {
            px.swap(0, 2);
        }

        let path = dir.join(format!("{name}.png"));
        pixmap.save_png(&path).expect("save png");
        println!("wrote {}", path.display());
    }

    /// Render every screen in both languages and both themes, plus the
    /// confirmation modal, to PNG files for a human to look at. Ignored by
    /// default because it writes files; run with
    /// `MWRI_PREVIEW_DIR=<dir> cargo test -p mwri_drop_app --bin mwri-drop-app -- --ignored render_preview --nocapture`.
    #[test]
    #[ignore]
    fn render_preview() {
        let dir = std::env::var_os("MWRI_PREVIEW_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::env::temp_dir().join("mwri-drop-preview"));
        let _ = std::fs::create_dir_all(&dir);

        {
            use std::borrow::Cow;
            let mut fonts = iced_graphics::text::font_system()
                .write()
                .expect("font system");
            fonts.load_font(Cow::Borrowed(
                include_bytes!("../fonts/Vazirmatn-Regular.ttf").as_slice(),
            ));
            fonts.load_font(Cow::Borrowed(
                include_bytes!("../fonts/Vazirmatn-Bold.ttf").as_slice(),
            ));
        }

        let tmp = TempDir::new("preview");
        let out = tmp.path.join("out");
        let settings = settings_in(&out);

        for (lang, lang_tag) in [(Lang::Fa, "fa"), (Lang::En, "en")] {
            for (mode, mode_tag) in [(Mode::Dark, "dark"), (Mode::Light, "light")] {
                // The receive screen, then the confirmation modal over it.
                let (mut app, _) = App::new(settings.clone(), lang, mode);
                let _ = app.update(Message::StartReceive);
                let _ = app.update(Message::Tick);
                render_to_png(&app, &dir, &format!("receive-{lang_tag}-{mode_tag}"));

                if app.snap.mode == engine::Mode::Receiving {
                    app.snap.awaiting_confirm = true;
                    app.snap.confirm_files = vec![
                        engine::FileRow {
                            rel_path: "Videos/lecture-2026.mkv".into(),
                            size: 734_003_200,
                            state: engine::RowState::Pending,
                        },
                        engine::FileRow {
                            rel_path: "notes.txt".into(),
                            size: 2_421,
                            state: engine::RowState::Pending,
                        },
                    ];
                    app.snap.confirm_total = 734_005_621;
                    render_to_png(&app, &dir, &format!("confirm-{lang_tag}-{mode_tag}"));
                }
                let _ = app.update(Message::StopReceive);

                // Send, activity and settings with something to show in them.
                let (mut app, _) = App::new(settings.clone(), lang, mode);
                app.tab = Tab::Send;
                app.picked = vec![
                    "/home/moohm/Videos/holiday.mkv".into(),
                    "/home/moohm/Documents".into(),
                ];
                app.code_input = "123456".into();
                app.addr_input = "192.168.1.42:47820".into();
                render_to_png(&app, &dir, &format!("send-{lang_tag}-{mode_tag}"));
                app.tab = Tab::Activity;
                render_to_png(&app, &dir, &format!("activity-{lang_tag}-{mode_tag}"));
                app.tab = Tab::Settings;
                render_to_png(&app, &dir, &format!("settings-{lang_tag}-{mode_tag}"));
            }
        }
    }

    #[test]
    fn clearing_the_error_hides_it_immediately() {
        let tmp = TempDir::new("clearerr");
        let mut settings = settings_in(&tmp.path);
        let holder = std::net::TcpListener::bind(("0.0.0.0", 0)).expect("hold");
        settings.port = holder.local_addr().unwrap().port();
        let (mut app, _) = App::new(settings, Lang::En, Mode::Dark);
        let _ = app.update(Message::StartReceive);
        assert!(app.snap.error.is_some());
        let _ = app.update(Message::ClearError);
        assert!(
            app.snap.error.is_none(),
            "dismissing the error left the banner up until the next tick"
        );
        drop(holder);
    }
}
