//! A view-level smoke matrix for the native UI.
//!
//! The UI is a pure function of state, so every screen can be built without a
//! window, a GPU or a running iced runtime: constructing widgets only allocates
//! a boxed widget tree. That is exactly what this file exploits — it builds the
//! real view functions, with states constructed directly instead of by driving
//! transfers, across every interesting state, both languages and both themes.
//! Any panic in the drawing code (an indexing bug on a short string, an
//! `unwrap()` on optional state, a division by zero) shows up here without a
//! display.
//!
//! # Why `#[path]`
//!
//! `mwri_drop_app` is a binary crate (`src/main.rs`, no `[lib]`), so an
//! integration test cannot `use mwri_drop_app::…` — everything in it is private
//! to that binary. The source files are therefore pulled in as modules of this
//! test crate, the same way `tests/engine_e2e.rs` already does it. `crate::` in
//! the app's own `use` statements then resolves against the module tree built
//! here, which is why this file must also provide the handful of items the
//! views import from the crate root (`Message`, `Tab`, `split_device`). Those
//! three are duplicated from `src/main.rs`; the shell itself is *not* covered
//! here, and `App::view` cannot be called from a test at all (see the
//! "what this does not cover" note at the bottom).
//!
//! `dead_code` is allowed crate-wide for the same reason as in `engine_e2e.rs`:
//! the app exposes more entry points than a test harness calls.

#![allow(dead_code)] // a harness never calls every UI and engine entry point

#[path = "../src/engine.rs"]
mod engine;
#[path = "../src/i18n.rs"]
mod i18n;
#[path = "../src/theme.rs"]
mod theme;
#[path = "../src/ui/mod.rs"]
mod ui;

use iced::widget::image::Handle as ImgHandle;

use engine::{FileRow, Level, LogLine, Mode, RowState, Settings, Snapshot};
use i18n::Lang;
// `engine` imports this privately, so it is named by the crate that defines it.
use mwri_drop_core::transfer::ProgressSnapshot;
use theme::Mode as ThemeMode;
use ui::Ctx;

// --------------------------------------------------------- the shell's surface
//
// Mirrors of the three items `src/ui/**` imports from the crate root. Kept
// deliberately minimal: only what the view functions construct. If a variant is
// renamed in `main.rs`, this file stops compiling — which is the point.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Receive,
    Send,
    Activity,
    Settings,
}

#[derive(Debug, Clone)]
pub enum Message {
    Nav(Tab),
    ClearError,
    ClearLog,

    ChooseOutDir,
    StartReceive,
    StopReceive,
    CopyCode,
    ConfirmAccept,
    ConfirmDecline,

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

    DraftOutDir(String),
    ChooseDraftDir,
    DraftPort(String),
    DraftStreams(String),
    DraftTransport(String),
    DraftAuto(bool),
    DraftFollow(bool),
    SaveSettings,
}

pub fn split_device(s: &str) -> Option<(&str, &str, &str)> {
    let mut it = s.split('|');
    let addr = it.next()?;
    let name = it.next()?;
    let platform = it.next()?;
    Some((addr, name, platform))
}

// --------------------------------------------------------------------- states

/// One interesting application state, as the UI would see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Nothing running, no error: the screen the app opens on.
    IdleClean,
    /// Nothing running, but the engine has something to report.
    IdleWithError,
    /// Listening, code and address allocated, nothing transferring yet.
    ReceivingNoProgress,
    ReceivingAt0,
    ReceivingAt50,
    ReceivingAt100,
    /// 200 rows plus one path long enough to wrap several times.
    ReceivingLongList,
    /// The confirmation dialog over a one-file transfer.
    ConfirmOneFile,
    /// The dialog over a transfer large enough that the list must scroll.
    ConfirmFiveHundred,
    /// A zero-byte file: the row that shows no size at all.
    ConfirmZeroByte,
    SendingAt0,
    SendingAt50,
    SendingAt100,
    /// Discovery ran and found nobody.
    NoDevices,
    OneDevice,
    /// More receivers than fit on one line.
    EightDevices,
    /// Discovery in flight: the button says "searching" and is disabled.
    Discovering,
    EmptyLog,
    LogFiveHundred,
    /// One line of each level, so every text role is drawn.
    LogAllLevels,
}

const STATES: [State; 20] = [
    State::IdleClean,
    State::IdleWithError,
    State::ReceivingNoProgress,
    State::ReceivingAt0,
    State::ReceivingAt50,
    State::ReceivingAt100,
    State::ReceivingLongList,
    State::ConfirmOneFile,
    State::ConfirmFiveHundred,
    State::ConfirmZeroByte,
    State::SendingAt0,
    State::SendingAt50,
    State::SendingAt100,
    State::NoDevices,
    State::OneDevice,
    State::EightDevices,
    State::Discovering,
    State::EmptyLog,
    State::LogFiveHundred,
    State::LogAllLevels,
];

// ------------------------------------------------------------------- fixtures

/// Everything the view functions take, for one state.
struct Fixture {
    snap: Snapshot,
    out_dir: String,
    picked: Vec<String>,
    addr: String,
    code: String,
    qr: Option<ImgHandle>,
}

/// A snapshot with every field at its quiet default, to spread over.
fn idle_snapshot() -> Snapshot {
    Snapshot {
        mode: Mode::Idle,
        code: None,
        address: None,
        qr: None,
        awaiting_confirm: false,
        confirm_files: Vec::new(),
        confirm_total: 0,
        progress: None,
        rows: Vec::new(),
        log: Vec::new(),
        devices: Vec::new(),
        error: None,
        busy_discovering: false,
        started: None,
    }
}

fn progress(done: u64, total: u64, files_done: u64, files_total: u64) -> ProgressSnapshot {
    ProgressSnapshot {
        bytes_done: done,
        bytes_total: total,
        files_done,
        files_total,
    }
}

/// `n` rows of plausible-looking relative paths.
fn file_rows(n: usize, state: RowState) -> Vec<FileRow> {
    (0..n)
        .map(|i| FileRow {
            rel_path: format!("photos/2024/album-{i:03}/IMG_{i:04}.jpg"),
            size: 1024 * (i as u64 + 1),
            state,
        })
        .collect()
}

/// One path long enough that any fixed-width layout must wrap or clip it.
///
/// Persian segments, spaces, an emoji and a full stop are all in here on
/// purpose: this is the row most likely to break a naive `&s[0..n]`.
fn very_long_path() -> String {
    let mut p = String::from("src/");
    for i in 0..6 {
        p.push_str("پوشهٔ آزمایشی/segment with spaces & symbols ");
        p.push_str(&i.to_string());
        p.push('/');
    }
    p.push_str("گزارش نهایی — نسخهٔ چهارم 📄 (final).tar.gz");
    p
}

fn long_path_rows() -> Vec<FileRow> {
    let mut rows = file_rows(200, RowState::Pending);
    rows[0] = FileRow {
        rel_path: very_long_path(),
        size: 7 * 1024 * 1024 * 1024,
        state: RowState::Pending,
    };
    // A row with no extension, a row that is a bare name, and an empty path:
    // the display code must not assume any of them.
    rows[1] = FileRow {
        rel_path: "Makefile".into(),
        size: 0,
        state: RowState::Done,
    };
    rows[2] = FileRow {
        rel_path: String::new(),
        size: 0,
        state: RowState::Failed,
    };
    rows
}

fn log_line(level: Level, text: &str, at_secs: u64) -> LogLine {
    LogLine {
        at: std::time::UNIX_EPOCH + std::time::Duration::from_secs(at_secs),
        level,
        text: text.to_string(),
    }
}

fn all_levels_log() -> Vec<LogLine> {
    vec![
        log_line(Level::Info, "mwri-drop 0.1.0-beta.3 ready", 0),
        log_line(Level::Ok, "received 3 file(s), 12.4 MiB", 1),
        log_line(Level::Warn, "declined by the user", 2),
        log_line(Level::Error, "transfer failed: connection reset", 3),
    ]
}

fn qr_handle() -> Option<ImgHandle> {
    // The real producer, so the handle geometry is the one the app ships.
    let qr = engine::qr_pixels(
        &mwri_drop_core::discovery::qr_payload(
            "192.168.1.42:47820".parse().expect("address"),
            "123456",
        ),
        4,
    )?;
    Some(ImgHandle::from_rgba(qr.width, qr.height, qr.pixels))
}

fn fixture(state: State) -> Fixture {
    let mut base = Fixture {
        snap: idle_snapshot(),
        out_dir: String::from("/home/mwri/Downloads"),
        picked: Vec::new(),
        addr: String::new(),
        code: String::new(),
        qr: None,
    };

    match state {
        State::IdleClean => {}
        State::IdleWithError => {
            base.snap.error = Some(String::from(
                "cannot listen on 47820: only one usage of each socket address is normally permitted",
            ));
        }
        State::ReceivingNoProgress => {
            base.snap.mode = Mode::Receiving;
            base.snap.code = Some(String::from("123456"));
            base.snap.address = Some(String::from("192.168.1.42:47820"));
            base.qr = qr_handle();
        }
        State::ReceivingAt0 => {
            base.snap.mode = Mode::Receiving;
            base.snap.code = Some(String::from("123456"));
            base.snap.address = Some(String::from("192.168.1.42:47820"));
            base.qr = qr_handle();
            base.snap.progress = Some(progress(0, 5 * 1024 * 1024, 0, 3));
            base.snap.rows = file_rows(3, RowState::Pending);
        }
        State::ReceivingAt50 => {
            let mut f = fixture(State::ReceivingAt0);
            f.snap.progress = Some(progress(5 * 1024 * 1024 / 2, 5 * 1024 * 1024, 1, 3));
            return f;
        }
        State::ReceivingAt100 => {
            let mut f = fixture(State::ReceivingAt0);
            f.snap.progress = Some(progress(5 * 1024 * 1024, 5 * 1024 * 1024, 3, 3));
            f.snap.rows = file_rows(3, RowState::Done);
            f.snap.log = all_levels_log();
            return f;
        }
        State::ReceivingLongList => {
            base.snap.mode = Mode::Receiving;
            base.snap.code = Some(String::from("123456"));
            base.snap.address = Some(String::from("192.168.1.42:47820"));
            base.qr = qr_handle();
            base.snap.progress = Some(progress(1, 2, 7, 200));
            base.snap.rows = long_path_rows();
        }
        State::ConfirmOneFile => {
            let mut f = fixture(State::ReceivingNoProgress);
            f.snap.awaiting_confirm = true;
            f.snap.confirm_files = file_rows(1, RowState::Pending);
            f.snap.confirm_total = 1024;
            f.snap.rows = f.snap.confirm_files.clone();
            return f;
        }
        State::ConfirmFiveHundred => {
            let mut f = fixture(State::ReceivingNoProgress);
            f.snap.awaiting_confirm = true;
            f.snap.confirm_files = file_rows(500, RowState::Pending);
            f.snap.confirm_total = 500 * 1024 * 1024;
            f.snap.rows = f.snap.confirm_files.clone();
            return f;
        }
        State::ConfirmZeroByte => {
            let mut f = fixture(State::ReceivingNoProgress);
            f.snap.awaiting_confirm = true;
            f.snap.confirm_files = vec![FileRow {
                rel_path: very_long_path(),
                size: 0,
                state: RowState::Pending,
            }];
            f.snap.confirm_total = 0;
            f.snap.rows = f.snap.confirm_files.clone();
            return f;
        }
        State::SendingAt0 => {
            base.snap.mode = Mode::Sending;
            base.snap.progress = Some(progress(0, 64 * 1024 * 1024, 0, 4));
            base.snap.rows = file_rows(4, RowState::Pending);
            base.picked = vec![
                String::from("/home/mwri/Pictures/holiday-2024"),
                String::from("/home/mwri/Desktop/گزارش نهایی.pdf"),
            ];
            base.addr = String::from("192.168.1.42:47820");
            base.code = String::from("123456");
        }
        State::SendingAt50 => {
            let mut f = fixture(State::SendingAt0);
            f.snap.progress = Some(progress(32 * 1024 * 1024, 64 * 1024 * 1024, 2, 4));
            return f;
        }
        State::SendingAt100 => {
            let mut f = fixture(State::SendingAt0);
            f.snap.mode = Mode::Idle;
            f.snap.progress = Some(progress(64 * 1024 * 1024, 64 * 1024 * 1024, 4, 4));
            f.snap.rows = file_rows(4, RowState::Done);
            f.snap.log = all_levels_log();
            return f;
        }
        State::NoDevices => {
            base.picked = vec![String::from("/home/mwri/a.txt")];
        }
        State::OneDevice => {
            base.picked = vec![String::from("/home/mwri/a.txt")];
            base.snap.devices = vec![String::from("192.168.1.42:47820|My Desktop|windows")];
        }
        State::EightDevices => {
            base.picked = vec![String::from("/home/mwri/a.txt")];
            base.snap.devices = (0..8)
                .map(|i| {
                    format!(
                        "192.168.1.{i}:47820|لپ‌تاپ آزمایشگاه شمارهٔ {i} with a long name|windows"
                    )
                })
                .collect();
        }
        State::Discovering => {
            base.snap.busy_discovering = true;
            base.snap.devices = vec![String::from("192.168.1.7:47820|Phone|android")];
        }
        State::EmptyLog => {}
        State::LogFiveHundred => {
            base.snap.log = (0..500u64)
                .map(|i| {
                    log_line(
                        if i % 37 == 0 {
                            Level::Error
                        } else {
                            Level::Info
                        },
                        &format!("chunk {i} verified and written to disk"),
                        i,
                    )
                })
                .collect();
        }
        State::LogAllLevels => {
            base.snap.log = all_levels_log();
        }
    }

    base
}

// --------------------------------------------------------------- the matrix

/// Build every screen for one fixture in one language and theme.
///
/// Returns the number of widget trees built, so the caller can prove that the
/// loop actually visited every combination instead of quietly skipping.
fn build_every_screen(f: &Fixture, lang: Lang, mode: ThemeMode) -> usize {
    let ctx = Ctx {
        lang,
        mode,
        snap: &f.snap,
    };
    let draft = Settings {
        out_dir: f.out_dir.clone(),
        ..Settings::default()
    };

    let mut built = 0;

    // The four screens the shell can show.
    let _receive = ui::receive::view(ctx, &f.out_dir, f.qr.as_ref());
    built += 1;
    let _send = ui::send::view(ctx, &f.picked, &f.addr, &f.code);
    built += 1;
    let _activity = ui::activity::view(ctx);
    built += 1;
    let _settings = ui::settings::view(ctx, &draft);
    built += 1;

    // The dialog, only when the engine is actually asking something.
    if f.snap.awaiting_confirm {
        let _modal = ui::receive::confirm_modal(ctx);
        built += 1;
    }

    // The overlay the shell draws on top of everything, in all four levels.
    for level in [Level::Info, Level::Ok, Level::Warn, Level::Error] {
        let _toast = ui::toast(ctx, ctx.t(i18n::K::Copied), level);
        let _toast_fa = ui::toast(ctx, "خطا: نشانی گیرنده پاسخ نداد", level);
        built += 2;
    }

    built
}

#[test]
fn every_state_builds_in_both_languages_and_both_themes() {
    let mut combinations = 0;
    let mut trees = 0;
    let mut expected_trees = 0;

    for state in STATES {
        let fixture = fixture(state);
        for lang in [Lang::Fa, Lang::En] {
            for mode in [ThemeMode::Dark, ThemeMode::Light] {
                trees += build_every_screen(&fixture, lang, mode);
                combinations += 1;
                // Four screens, eight toasts (two texts x four levels), and
                // the dialog only while the engine is waiting for an answer.
                expected_trees += 12 + usize::from(fixture.snap.awaiting_confirm);
            }
        }
    }

    assert_eq!(combinations, STATES.len() * 4);
    assert_eq!(
        trees, expected_trees,
        "the matrix skipped a screen somewhere"
    );
    assert!(trees >= 900, "only {trees} widget trees were built");
    println!("built {trees} widget trees across {combinations} state/language/theme combinations");
}

#[test]
fn empty_and_hostile_strings_reach_the_views_without_panicking() {
    // Everything here is data the app can really be handed: a file whose name
    // is empty or is nothing but control characters, a path with a newline, a
    // widow's-peak-shaped Persian path, a code that is not six digits.
    let hostile = [
        String::new(),
        String::from(" "),
        String::from("\n\t\r"),
        String::from(".."),
        String::from("/"),
        String::from("🎉🎉🎉"),
        String::from("نگه‌داشتن‌های‌بسیار‌بسیار‌طولانی‌برای‌آزمایش‌نویسه‌ها"),
        "x".repeat(4096),
        String::from("file\u{202E}txt.exe"),
    ];

    for lang in [Lang::Fa, Lang::En] {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let mut snap = idle_snapshot();
            snap.mode = Mode::Receiving;
            snap.code = Some(String::from("12"));
            snap.address = Some(String::new());
            snap.rows = hostile
                .iter()
                .map(|p| FileRow {
                    rel_path: p.clone(),
                    size: 0,
                    state: RowState::Failed,
                })
                .collect();
            snap.confirm_files = snap.rows.clone();
            snap.awaiting_confirm = true;
            snap.log = hostile
                .iter()
                .map(|t| log_line(Level::Error, t, 0))
                .collect();

            let ctx = Ctx {
                lang,
                mode,
                snap: &snap,
            };
            let picked: Vec<String> = hostile.to_vec();
            let draft = Settings::default();
            let _receive = ui::receive::view(ctx, "", None);
            let _send = ui::send::view(ctx, &picked, "", "");
            let _activity = ui::activity::view(ctx);
            let _settings = ui::settings::view(ctx, &draft);
            let _modal = ui::receive::confirm_modal(ctx);
        }
    }
}

#[test]
fn the_pairing_code_is_displayed_as_six_digits_even_when_it_is_junk() {
    // The code is formatted for display in a screen the user stares at, so a
    // panic there is worse than a wrong code. Every input below must produce a
    // non-empty string, and a six-digit code must be split 3+3 without
    // touching a byte boundary.
    assert_eq!(ui::receive::format_code("123456"), "123 456");
    assert_eq!(ui::receive::format_code("012345"), "012 345");

    for junk in [
        "",
        "1",
        "۱۲۳۴۵۶",   // Persian-Indic digits: six characters, 12 bytes
        "12345",    // five digits
        "1234567",  // seven digits
        "123-456",  // separators
        "abcdef",   // no digits at all
        "٤٥٦٧٨٩",   // Arabic-Indic digits
        "12 34 56", // already spaced
        "😀😀😀",   // astral plane
    ] {
        let shown = ui::receive::format_code(junk);
        assert!(
            !shown.trim().is_empty(),
            "format_code({junk:?}) displayed nothing"
        );
    }
    // Persian digits must not be silently dropped into an empty code block:
    // they are digits, they just are not ASCII.
    assert_eq!(ui::receive::format_code("۱۲۳۴۵۶"), "۱۲۳ ۴۵۶");
}

#[test]
fn a_real_qr_handle_and_an_absent_one_both_draw() {
    let fixture = fixture(State::ReceivingNoProgress);
    assert!(fixture.qr.is_some(), "the fixture should carry a QR handle");

    for lang in [Lang::Fa, Lang::En] {
        let ctx = Ctx {
            lang,
            mode: ThemeMode::Dark,
            snap: &fixture.snap,
        };
        let _with = ui::receive::view(ctx, &fixture.out_dir, fixture.qr.as_ref());
        let _without = ui::receive::view(ctx, &fixture.out_dir, None);
    }
}

/// The shell's layering, rebuilt here from the public widgets because
/// `App::view` lives in the binary and cannot be linked from a test.
///
/// It is a facsimile, not the real `main.rs` code: it proves that the widget
/// *shapes* the shell uses — a Fill-height stack, a scrollable body, a
/// content-sized row reversed for RTL, a modal over a scrim — build without a
/// renderer. The body deliberately does **not** fill its vertical axis; see
/// `the_scrollable_body_must_not_fill_its_scroll_axis` for why.
#[test]
fn the_shell_layering_builds_in_both_directions() {
    use iced::widget::{column, container, row, scrollable, stack, Space};
    use iced::{Alignment, Element, Length};

    let fixture = fixture(State::ReceivingAt50);
    let draft = Settings::default();

    for lang in [Lang::Fa, Lang::En] {
        for mode in [ThemeMode::Dark, ThemeMode::Light] {
            let ctx = Ctx {
                lang,
                mode,
                snap: &fixture.snap,
            };
            let page = ui::receive::view(ctx, "/tmp", None);

            // The side rail: one button per tab, labelled from the vocabulary.
            let mut nav: Vec<Element<'_, Message>> = Vec::new();
            for tab in [Tab::Receive, Tab::Send, Tab::Activity, Tab::Settings] {
                nav.push(
                    iced::widget::button(ui::body(ctx, ctx.t(ui::tab_label(tab))))
                        .padding([9, 12])
                        .width(Length::Fill)
                        .on_press(Message::Nav(tab))
                        .into(),
                );
            }
            let rail: Element<'_, Message> = container(
                column(vec![
                    ui::heading(ctx, ctx.t(i18n::K::AppName)),
                    ui::spacer(10.0),
                    column(nav).spacing(2).width(Length::Fill).into(),
                ])
                .width(Length::Fill),
            )
            .padding([16, 12])
            .width(Length::Fixed(228.0))
            .height(Length::Fill)
            .into();

            let body = container(
                container(page)
                    .width(Length::Fill)
                    .max_width(theme::PAGE_MAX),
            )
            .padding([26, 30])
            .width(Length::Fill);

            let main: Element<'_, Message> = scrollable(body)
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
            let mut children = vec![rail, main];
            if ctx.rtl() {
                children.reverse();
            }
            let base = container(row(children))
                .width(Length::Fill)
                .height(Length::Fill);

            let toast = ui::toast(ctx, "کپی شد", Level::Ok);
            let overlay: Element<'_, Message> = container(column(vec![
                Space::new(Length::Fill, Length::Fill).into(),
                row(vec![
                    Space::new(Length::Fill, Length::Fixed(0.0)).into(),
                    toast,
                ])
                .width(Length::Fill)
                .into(),
            ]))
            .padding(20)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

            let layered: Element<'_, Message> = stack(vec![base.into(), overlay]).into();
            let _modal_layered = stack(vec![layered, ui::receive::confirm_modal(ctx)]);

            // And the settings screen, which the shell also has to draw.
            let _settings = container(ui::settings::view(ctx, &draft))
                .width(Length::Fill)
                .align_x(Alignment::Center);
        }
    }
}

/// `Scrollable::new` debug-asserts that its content does not fill the axis it
/// scrolls, because a Fill-height child takes the whole viewport and then has
/// nothing left to scroll.
///
/// This is the assertion `main.rs` trips today: its page body is
/// `container(…).height(Length::Fill)`, so every `App::view` call in a debug
/// build panics with "scrollable content must not fill its vertical scrolling
/// axis". The fix is that the *scrollable* gets the Fill height and the body
/// shrinks to its content. This test pins the invariant so the shape cannot
/// drift back.
#[test]
fn the_scrollable_body_must_not_fill_its_scroll_axis() {
    use iced::widget::{column, container};
    use iced::{Element, Length};

    let snap = idle_snapshot();
    let page: Element<'_, Message> = ui::muted(
        Ctx {
            lang: Lang::Fa,
            mode: ThemeMode::Dark,
            snap: &snap,
        },
        "page",
    );

    let body: Element<'_, Message> = container(
        column(vec![container(page)
            .width(Length::Fill)
            .max_width(theme::PAGE_MAX)
            .into()])
        .width(Length::Fill)
        .align_x(iced::Alignment::Center),
    )
    .padding([26, 30])
    .width(Length::Fill)
    .into();

    let hint = body.as_widget().size_hint();
    assert!(
        !hint.height.is_fill(),
        "the page body fills its vertical axis, so iced's scrollable() debug-assert \
         will panic on the first frame (main.rs does exactly this)"
    );
}

// ------------------------------------------------------------------ notes
//
// What this file cannot cover, and why:
//
// * `App::view` / `App::new` — `App` lives in `src/main.rs`, which is the root
//   of the *binary* crate. Pulling `main.rs` in as a module cannot work: its
//   `mod engine; …` declarations would create a second, private copy of every
//   module, and `App::view` would hand that copy's `Snapshot` to `ui`'s
//   `Ctx`, which is typed against `crate::engine`. The proper fix is one line
//   outside this task's scope: add `src/lib.rs` with `pub mod engine; pub mod
//   i18n; pub mod theme; pub mod ui;` (and keep `main.rs` as the thin binary).
//
// * Empty text — iced's `Element` is an opaque `Box<dyn Widget>`; there is no
//   public way to walk a built tree and read the strings back, and measuring
//   text needs a `Renderer` (a wgpu device or a tiny-skia surface). The
//   guard that *is* reachable runs in `i18n::tests`, which asserts every key is
//   non-empty in both languages.
//
// * `Shaping` — whether Persian glyphs join is a property of the renderer, not
//   of the tree, so it can only be verified on screen. See the review notes in
//   the accompanying report: iced's `Text` defaults to `Shaping::Basic`, which
//   maps each character to its isolated glyph.
