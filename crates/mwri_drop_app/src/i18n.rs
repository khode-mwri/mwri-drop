//! Every string the interface shows, in Persian and English.
//!
//! Persian is the default because that is who asked for this, and because a
//! bilingual interface that only works for one audience is not bilingual. The
//! language is a runtime switch, not a build feature: the same binary serves
//! both, and the choice is remembered.
//!
//! Adding a string means adding one variant here and one arm in each `match`;
//! the compiler refuses to build if either language is missing a line, which is
//! the whole point of doing it this way rather than with a lookup table.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    Fa,
    En,
}

impl Lang {
    pub fn other(self) -> Self {
        match self {
            Lang::Fa => Lang::En,
            Lang::En => Lang::Fa,
        }
    }

    /// Right-to-left text needs mirrored layout, not just a different string.
    pub fn is_rtl(self) -> bool {
        matches!(self, Lang::Fa)
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Fa => "fa",
            Lang::En => "en",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "en" => Lang::En,
            _ => Lang::Fa,
        }
    }

    /// The language's own name, always written in that language.
    pub fn label(self) -> &'static str {
        match self {
            Lang::Fa => "فارسی",
            Lang::En => "English",
        }
    }
}

/// One message key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)] // the full vocabulary is defined up front so screens can use it as they land
pub enum K {
    AppName,
    Tagline,

    // navigation
    NavReceive,
    NavSend,
    NavActivity,
    NavSettings,

    // shared
    Start,
    Stop,
    Cancel,
    Close,
    Copy,
    Copied,
    Save,
    Saved,
    Back,
    Continue,
    Choose,
    Remove,
    Clear,
    Idle,
    Listening,
    Sending,
    Waiting,
    Files,
    Settings,
    About,
    Language,
    Theme,
    Light,
    Dark,

    // receive
    ReceiveTitle,
    ReceiveSubtitle,
    ReceiveStart,
    ReceiveStop,
    SaveTo,
    PairingCode,
    Address,
    CodeHint,
    WaitingForSender,
    ScanningHint,
    NotOnWifi,
    NotOnWifiHint,
    QrUnavailable,

    // confirm
    IncomingTitle,
    IncomingBody,
    Accept,
    Decline,
    TotalSize,

    // progress
    Percent,
    Speed,
    TimeLeft,
    Transferred,
    Complete,

    // send
    SendTitle,
    SendSubtitle,
    WhatToSend,
    AddFiles,
    AddFolder,
    NothingSelected,
    Selected,
    Receiver,
    ReceiverAddress,
    AutoFind,
    FindReceivers,
    Searching,
    NoReceiverFound,
    PairingCodeEnter,
    Streams,
    Transport,
    SendAction,
    CancelSend,
    CodeInvalid,
    NothingToSend,
    SendBlockedByReceive,
    ReceiveBlockedBySend,

    // activity
    ActivityTitle,
    ActivitySubtitle,
    ClearLog,
    EmptyLog,

    // settings
    SettingsTitle,
    SettingsSubtitle,
    DefaultSaveFolder,
    ListenPort,
    ParallelStreams,
    TransportTcp,
    TransportQuic,
    AutoAccept,
    AutoAcceptNo,
    AutoAcceptYes,
    Symlinks,
    SymlinksSkip,
    SymlinksFollow,
    SaveSettings,
    AboutBody,

    // errors / misc
    ErrorPrefix,
    PairingRejected,
    PeerUnreachable,
    DiskProblem,
    TransferFailed,
    TransferDone,
    ReceivedFiles,
    SentFiles,
    Renamed,
    Version,
    Native,
}

/// The word list.
pub fn t(lang: Lang, key: K) -> &'static str {
    use K::*;
    match (lang, key) {
        // ---------------------------------------------------------- identity
        (_, AppName) => "mwri-drop",
        (Lang::Fa, Tagline) => "انتقال فایل روی شبکهٔ محلی",
        (Lang::En, Tagline) => "Fast transfer over your local network",

        // ------------------------------------------------------------- nav
        (Lang::Fa, NavReceive) => "دریافت",
        (Lang::En, NavReceive) => "Receive",
        (Lang::Fa, NavSend) => "ارسال",
        (Lang::En, NavSend) => "Send",
        (Lang::Fa, NavActivity) => "فعالیت",
        (Lang::En, NavActivity) => "Activity",
        (Lang::Fa, NavSettings) => "تنظیمات",
        (Lang::En, NavSettings) => "Settings",

        // ---------------------------------------------------------- shared
        (Lang::Fa, Start) => "شروع",
        (Lang::En, Start) => "Start",
        (Lang::Fa, Stop) => "توقف",
        (Lang::En, Stop) => "Stop",
        (Lang::Fa, Cancel) => "انصراف",
        (Lang::En, Cancel) => "Cancel",
        (Lang::Fa, Close) => "بستن",
        (Lang::En, Close) => "Close",
        (Lang::Fa, Copy) => "کپی",
        (Lang::En, Copy) => "Copy",
        (Lang::Fa, Copied) => "کپی شد",
        (Lang::En, Copied) => "Copied",
        (Lang::Fa, Save) => "ذخیره",
        (Lang::En, Save) => "Save",
        (Lang::Fa, Saved) => "ذخیره شد",
        (Lang::En, Saved) => "Saved",
        (Lang::Fa, Back) => "بازگشت",
        (Lang::En, Back) => "Back",
        (Lang::Fa, Continue) => "ادامه",
        (Lang::En, Continue) => "Continue",
        (Lang::Fa, Choose) => "انتخاب",
        (Lang::En, Choose) => "Choose",
        (Lang::Fa, Remove) => "حذف",
        (Lang::En, Remove) => "Remove",
        (Lang::Fa, Clear) => "پاک کردن",
        (Lang::En, Clear) => "Clear",
        (Lang::Fa, Idle) => "آماده",
        (Lang::En, Idle) => "Idle",
        (Lang::Fa, Listening) => "در حال گوش دادن",
        (Lang::En, Listening) => "Listening",
        (Lang::Fa, Sending) => "در حال ارسال",
        (Lang::En, Sending) => "Sending",
        (Lang::Fa, Waiting) => "در انتظار",
        (Lang::En, Waiting) => "Waiting",
        (Lang::Fa, Files) => "فایل‌ها",
        (Lang::En, Files) => "Files",
        (Lang::Fa, Settings) => "تنظیمات",
        (Lang::En, Settings) => "Settings",
        (Lang::Fa, About) => "درباره",
        (Lang::En, About) => "About",
        (Lang::Fa, Language) => "زبان",
        (Lang::En, Language) => "Language",
        (Lang::Fa, Theme) => "پوسته",
        (Lang::En, Theme) => "Theme",
        (Lang::Fa, Light) => "روشن",
        (Lang::En, Light) => "Light",
        (Lang::Fa, Dark) => "تیره",
        (Lang::En, Dark) => "Dark",

        // --------------------------------------------------------- receive
        (Lang::Fa, ReceiveTitle) => "دریافت فایل",
        (Lang::En, ReceiveTitle) => "Receive files",
        (Lang::Fa, ReceiveSubtitle) =>
            "کد را به فرستنده بدهید. هر تکه پیش از نوشتن با BLAKE3 بررسی می‌شود و فایل تنها پس از تطابق کامل هش نهایی، نام نهایی می‌گیرد.",
        (Lang::En, ReceiveSubtitle) =>
            "Give the code to the sender. Every chunk is verified with BLAKE3 before it is written, and a file only gets its final name once the whole-file hash matches.",
        (Lang::Fa, ReceiveStart) => "شروع دریافت",
        (Lang::En, ReceiveStart) => "Start receiving",
        (Lang::Fa, ReceiveStop) => "توقف دریافت",
        (Lang::En, ReceiveStop) => "Stop receiving",
        (Lang::Fa, SaveTo) => "ذخیره در",
        (Lang::En, SaveTo) => "Save to",
        (Lang::Fa, PairingCode) => "کد جفت‌شدن",
        (Lang::En, PairingCode) => "Pairing code",
        (Lang::Fa, Address) => "نشانی",
        (Lang::En, Address) => "Address",
        (Lang::Fa, CodeHint) => "این کد را به فرستنده بگویید",
        (Lang::En, CodeHint) => "Tell this code to the sender",
        (Lang::Fa, WaitingForSender) => "در انتظار فرستنده روی این شبکه…",
        (Lang::En, WaitingForSender) => "Waiting for a sender on this network…",
        (Lang::Fa, ScanningHint) => "یا این کد را از گوشی اسکن کنید",
        (Lang::En, ScanningHint) => "Or scan this from the phone",
        (Lang::Fa, NotOnWifi) => "به وای‌فای وصل نیستید",
        (Lang::En, NotOnWifi) => "Not connected to Wi-Fi",
        (Lang::Fa, NotOnWifiHint) =>
            "برای انتقال، هر دو دستگاه باید روی یک شبکهٔ وای‌فای باشند.",
        (Lang::En, NotOnWifiHint) =>
            "Both devices have to be on the same Wi-Fi network to transfer.",
        (Lang::Fa, QrUnavailable) => "کد QR در دسترس نیست",
        (Lang::En, QrUnavailable) => "QR unavailable",

        // --------------------------------------------------------- confirm
        (Lang::Fa, IncomingTitle) => "انتقال ورودی",
        (Lang::En, IncomingTitle) => "Incoming transfer",
        (Lang::Fa, IncomingBody) =>
            "این فایل‌ها پیش از هر نوشتن روی دیسک نشان داده می‌شوند. تنها با تأیید شما چیزی ذخیره می‌شود.",
        (Lang::En, IncomingBody) =>
            "These files are shown before anything touches the disk. Nothing is written until you accept.",
        (Lang::Fa, Accept) => "می‌پذیرم",
        (Lang::En, Accept) => "Accept",
        (Lang::Fa, Decline) => "رد می‌کنم",
        (Lang::En, Decline) => "Decline",
        (Lang::Fa, TotalSize) => "حجم کل",
        (Lang::En, TotalSize) => "Total size",

        // -------------------------------------------------------- progress
        (Lang::Fa, Percent) => "درصد",
        (Lang::En, Percent) => "Percent",
        (Lang::Fa, Speed) => "سرعت",
        (Lang::En, Speed) => "Speed",
        (Lang::Fa, TimeLeft) => "زمان باقی‌مانده",
        (Lang::En, TimeLeft) => "Time left",
        (Lang::Fa, Transferred) => "منتقل‌شده",
        (Lang::En, Transferred) => "Transferred",
        (Lang::Fa, Complete) => "کامل شد",
        (Lang::En, Complete) => "Complete",

        // ------------------------------------------------------------ send
        (Lang::Fa, SendTitle) => "ارسال فایل",
        (Lang::En, SendTitle) => "Send files",
        (Lang::Fa, SendSubtitle) =>
            "فایل یا پوشه را انتخاب کنید، نشانی گیرنده را بدهید و کدی را که نشان می‌دهد وارد کنید.",
        (Lang::En, SendSubtitle) =>
            "Pick what to send, point at the receiver, and type the six-digit code it shows.",
        (Lang::Fa, WhatToSend) => "چه چیزی بفرستم",
        (Lang::En, WhatToSend) => "What to send",
        (Lang::Fa, AddFiles) => "افزودن فایل",
        (Lang::En, AddFiles) => "Add files",
        (Lang::Fa, AddFolder) => "افزودن پوشه",
        (Lang::En, AddFolder) => "Add folder",
        (Lang::Fa, NothingSelected) => "چیزی انتخاب نشده",
        (Lang::En, NothingSelected) => "Nothing selected",
        (Lang::Fa, Selected) => "انتخاب‌شده",
        (Lang::En, Selected) => "selected",
        (Lang::Fa, Receiver) => "گیرنده",
        (Lang::En, Receiver) => "Receiver",
        (Lang::Fa, ReceiverAddress) => "نشانی گیرنده",
        (Lang::En, ReceiverAddress) => "Receiver address",
        (Lang::Fa, AutoFind) => "خالی بگذارید تا خودکار پیدا شود",
        (Lang::En, AutoFind) => "Leave blank to find automatically",
        (Lang::Fa, FindReceivers) => "جست‌وجوی گیرنده",
        (Lang::En, FindReceivers) => "Find receivers",
        (Lang::Fa, Searching) => "در حال جست‌وجو…",
        (Lang::En, Searching) => "Searching…",
        (Lang::Fa, NoReceiverFound) => "گیرنده‌ای پیدا نشد؛ نشانی را دستی وارد کنید",
        (Lang::En, NoReceiverFound) => "No receiver found; enter the address by hand",
        (Lang::Fa, PairingCodeEnter) => "کد جفت‌شدن",
        (Lang::En, PairingCodeEnter) => "Pairing code",
        (Lang::Fa, Streams) => "تعداد جریان‌ها",
        (Lang::En, Streams) => "Parallel streams",
        (Lang::Fa, Transport) => "پروتکل",
        (Lang::En, Transport) => "Transport",
        (Lang::Fa, SendAction) => "ارسال",
        (Lang::En, SendAction) => "Send",
        (Lang::Fa, CancelSend) => "انصراف از ارسال",
        (Lang::En, CancelSend) => "Cancel send",
        (Lang::Fa, CodeInvalid) => "کد باید دقیقاً شش رقم باشد",
        (Lang::En, CodeInvalid) => "The code must be exactly six digits",
        (Lang::Fa, NothingToSend) => "اول چیزی برای ارسال انتخاب کنید",
        (Lang::En, NothingToSend) => "Choose something to send first",
        (Lang::Fa, SendBlockedByReceive) =>
            "ابتدا دریافت را متوقف کنید؛ در هر لحظه فقط یکی از دو کار انجام می‌شود",
        (Lang::En, SendBlockedByReceive) =>
            "Stop receiving first; only one of the two runs at a time",
        (Lang::Fa, ReceiveBlockedBySend) =>
            "ارسال در جریان است — صبر کنید تا تمام شود یا لغو کنید",
        (Lang::En, ReceiveBlockedBySend) =>
            "A send is in progress — wait for it to finish or cancel it",

        // -------------------------------------------------------- activity
        (Lang::Fa, ActivityTitle) => "فعالیت",
        (Lang::En, ActivityTitle) => "Activity",
        (Lang::Fa, ActivitySubtitle) => "هر کاری که این نشست انجام داده است.",
        (Lang::En, ActivitySubtitle) => "Everything this session did, newest last.",
        (Lang::Fa, ClearLog) => "پاک کردن",
        (Lang::En, ClearLog) => "Clear",
        (Lang::Fa, EmptyLog) => "هنوز کاری انجام نشده است",
        (Lang::En, EmptyLog) => "Nothing has happened yet",

        // -------------------------------------------------------- settings
        (Lang::Fa, SettingsTitle) => "تنظیمات",
        (Lang::En, SettingsTitle) => "Settings",
        (Lang::Fa, SettingsSubtitle) => "بین اجراها ذخیره می‌شود. هیچ‌چیز از این دستگاه بیرون نمی‌رود.",
        (Lang::En, SettingsSubtitle) => "Kept between runs. Nothing here leaves this machine.",
        (Lang::Fa, DefaultSaveFolder) => "پوشهٔ پیش‌فرض ذخیره",
        (Lang::En, DefaultSaveFolder) => "Default save folder",
        (Lang::Fa, ListenPort) => "پورت گوش دادن",
        (Lang::En, ListenPort) => "Listen port",
        (Lang::Fa, ParallelStreams) => "جریان‌های موازی",
        (Lang::En, ParallelStreams) => "Parallel streams",
        (Lang::Fa, TransportTcp) => "TCP (پیش‌فرض)",
        (Lang::En, TransportTcp) => "TCP (default)",
        (Lang::Fa, TransportQuic) => "QUIC (رمزنگاری بار)",
        (Lang::En, TransportQuic) => "QUIC (encrypts payload)",
        (Lang::Fa, AutoAccept) => "پذیرش بدون پرسش",
        (Lang::En, AutoAccept) => "Accept without asking",
        (Lang::Fa, AutoAcceptNo) => "نه — فهرست فایل‌ها را نشان بده",
        (Lang::En, AutoAcceptNo) => "No — show me the file list",
        (Lang::Fa, AutoAcceptYes) => "بله — خودکار بپذیر",
        (Lang::En, AutoAcceptYes) => "Yes — accept automatically",
        (Lang::Fa, Symlinks) => "پیوندهای نمادین",
        (Lang::En, Symlinks) => "Symlinks",
        (Lang::Fa, SymlinksSkip) => "نادیده بگیر",
        (Lang::En, SymlinksSkip) => "Skip them",
        (Lang::Fa, SymlinksFollow) => "مقصد را بفرست",
        (Lang::En, SymlinksFollow) => "Send the target",
        (Lang::Fa, SaveSettings) => "ذخیرهٔ تنظیمات",
        (Lang::En, SaveSettings) => "Save settings",
        (Lang::Fa, AboutBody) =>
            "برنامهٔ نیتیو است، نه صفحهٔ وب و نه ترمینال. فایل‌ها فقط روی شبکهٔ محلی جابه‌جا می‌شوند: بدون ابر، بدون حساب، بدون اینترنت.",
        (Lang::En, AboutBody) =>
            "This is a native app, not a web page and not a terminal. Files move only over the local network: no cloud, no account, no internet.",

        // ----------------------------------------------------------- misc
        (Lang::Fa, ErrorPrefix) => "خطا",
        (Lang::En, ErrorPrefix) => "Error",
        (Lang::Fa, PairingRejected) => "کد جفت‌شدن پذیرفته نشد",
        (Lang::En, PairingRejected) => "The pairing code was rejected",
        (Lang::Fa, PeerUnreachable) => "دستگاه مقابل پاسخ نداد",
        (Lang::En, PeerUnreachable) => "The other device did not answer",
        (Lang::Fa, DiskProblem) => "نوشتن روی دیسک ممکن نشد",
        (Lang::En, DiskProblem) => "Could not write to disk",
        (Lang::Fa, TransferFailed) => "انتقال ناموفق بود",
        (Lang::En, TransferFailed) => "The transfer failed",
        (Lang::Fa, TransferDone) => "انتقال کامل شد",
        (Lang::En, TransferDone) => "The transfer completed",
        (Lang::Fa, ReceivedFiles) => "فایل‌های دریافتی",
        (Lang::En, ReceivedFiles) => "Received files",
        (Lang::Fa, SentFiles) => "فایل‌های ارسالی",
        (Lang::En, SentFiles) => "Sent files",
        (Lang::Fa, Renamed) => "تغییر نام‌یافته",
        (Lang::En, Renamed) => "Renamed",
        (Lang::Fa, Version) => "نسخه",
        (Lang::En, Version) => "Version",
        (Lang::Fa, Native) => "نیتیو",
        (Lang::En, Native) => "Native",
    }
}

/// Shorthand used everywhere in the UI code.
pub fn tr(lang: Lang, key: K) -> &'static str {
    t(lang, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_has_both_languages_and_neither_is_empty() {
        // Exhaustive by construction: `t` is a total match, so a missing arm
        // would not compile. This checks the other failure mode - a blank line.
        let all = [
            K::AppName,
            K::Tagline,
            K::NavReceive,
            K::NavSend,
            K::NavActivity,
            K::NavSettings,
            K::Start,
            K::Stop,
            K::Cancel,
            K::Close,
            K::Copy,
            K::Copied,
            K::Save,
            K::Saved,
            K::Back,
            K::Continue,
            K::Choose,
            K::Remove,
            K::Clear,
            K::Idle,
            K::Listening,
            K::Sending,
            K::Waiting,
            K::Files,
            K::Settings,
            K::About,
            K::Language,
            K::Theme,
            K::Light,
            K::Dark,
            K::ReceiveTitle,
            K::ReceiveSubtitle,
            K::ReceiveStart,
            K::ReceiveStop,
            K::SaveTo,
            K::PairingCode,
            K::Address,
            K::CodeHint,
            K::WaitingForSender,
            K::ScanningHint,
            K::NotOnWifi,
            K::NotOnWifiHint,
            K::QrUnavailable,
            K::IncomingTitle,
            K::IncomingBody,
            K::Accept,
            K::Decline,
            K::TotalSize,
            K::Percent,
            K::Speed,
            K::TimeLeft,
            K::Transferred,
            K::Complete,
            K::SendTitle,
            K::SendSubtitle,
            K::WhatToSend,
            K::AddFiles,
            K::AddFolder,
            K::NothingSelected,
            K::Selected,
            K::Receiver,
            K::ReceiverAddress,
            K::AutoFind,
            K::FindReceivers,
            K::Searching,
            K::NoReceiverFound,
            K::PairingCodeEnter,
            K::Streams,
            K::Transport,
            K::SendAction,
            K::CancelSend,
            K::CodeInvalid,
            K::NothingToSend,
            K::ActivityTitle,
            K::ActivitySubtitle,
            K::ClearLog,
            K::EmptyLog,
            K::SettingsTitle,
            K::SettingsSubtitle,
            K::DefaultSaveFolder,
            K::ListenPort,
            K::ParallelStreams,
            K::TransportTcp,
            K::TransportQuic,
            K::AutoAccept,
            K::AutoAcceptNo,
            K::AutoAcceptYes,
            K::Symlinks,
            K::SymlinksSkip,
            K::SymlinksFollow,
            K::SaveSettings,
            K::AboutBody,
            K::ErrorPrefix,
            K::PairingRejected,
            K::PeerUnreachable,
            K::DiskProblem,
            K::TransferFailed,
            K::TransferDone,
            K::ReceivedFiles,
            K::SentFiles,
            K::Renamed,
            K::Version,
            K::Native,
        ];
        for k in all {
            for lang in [Lang::Fa, Lang::En] {
                let s = t(lang, k);
                assert!(!s.trim().is_empty(), "{k:?} is empty in {:?}", lang);
            }
        }
    }

    #[test]
    fn persian_is_rtl_and_english_is_not() {
        assert!(Lang::Fa.is_rtl());
        assert!(!Lang::En.is_rtl());
    }

    #[test]
    fn language_round_trips_through_its_code() {
        for l in [Lang::Fa, Lang::En] {
            assert_eq!(Lang::parse(l.code()), l);
        }
        assert_eq!(Lang::parse("nonsense"), Lang::Fa);
    }

    #[test]
    fn persian_strings_actually_contain_persian() {
        // A stray copy-paste that left the English text in the Fa arm is the
        // failure mode this catches.
        let s = t(Lang::Fa, K::NavReceive);
        assert!(
            s.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)),
            "fa NavReceive has no Persian characters: {s:?}"
        );
    }

    #[test]
    fn other_language_toggles() {
        assert_eq!(Lang::Fa.other(), Lang::En);
        assert_eq!(Lang::En.other(), Lang::Fa);
    }
}
