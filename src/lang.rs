//! 表示の言語と、画面の文言の表。
//!
//! 文言は言語ごとの関数（`ja`・`en`）にまとめる。どちらも全てのキーを網羅する `match` なので、
//! キーを足すと、両方の言語に書くまでコンパイルが通らない。
//! サービスのラベル（CLD など）と使用率の数字は言語で変えないので、ここには置かない。

use windows::Win32::Globalization::GetUserDefaultUILanguage;

use crate::time::LocalTime;

/// 表示の言語。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    Ja,
    En,
}

/// 設定の言語。`Auto` は Windows の表示言語に合わせる。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageSetting {
    Auto,
    Ja,
    En,
}

/// LANGID の主言語の部分（下位 10 ビット）の、日本語の値（`LANG_JAPANESE`）。
const PRIMARY_JAPANESE: u16 = 0x11;

impl LanguageSetting {
    /// 設定ファイルでの書き方（`auto`・`ja`・`en`）から作る。
    pub fn parse(text: &str) -> Option<LanguageSetting> {
        match text {
            "auto" => Some(LanguageSetting::Auto),
            "ja" => Some(LanguageSetting::Ja),
            "en" => Some(LanguageSetting::En),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            LanguageSetting::Auto => "auto",
            LanguageSetting::Ja => "ja",
            LanguageSetting::En => "en",
        }
    }

    /// 使う言語。`Auto` は、Windows の表示言語（`ui_language`、LANGID）が日本語なら日本語、それ以外は英語。
    pub fn resolve(self, ui_language: u16) -> Language {
        match self {
            LanguageSetting::Ja => Language::Ja,
            LanguageSetting::En => Language::En,
            LanguageSetting::Auto if ui_language & 0x3ff == PRIMARY_JAPANESE => Language::Ja,
            LanguageSetting::Auto => Language::En,
        }
    }
}

/// Windows の表示言語（LANGID）。
pub fn ui_language() -> u16 {
    unsafe { GetUserDefaultUILanguage() }
}

/// 画面の文言のキー。`{}` を含む文言は、`fill` で値を1つ埋めて使う。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Text {
    /// メニュー: 今すぐ取得し直す。
    Refresh,
    /// メニュー: 設定のダイアログを開く。
    Settings,
    /// メニュー: 終わる。
    Exit,
    /// 状態: ログインが要る。
    NeedsSignIn,
    /// 状態: 使用量の枠のあるプランが無い。
    NoPlan,
    /// 今日の時刻（`{}`）にリセットする。
    ResetsAtTime,
    /// 今日でない日時（`{}`）にリセットする。
    ResetsOnDate,
    /// 前に取れた値の、取得した日時（`{}`）。
    AsOf,
    /// 設定のダイアログ: 題名。
    SettingsTitle,
    /// 設定: 表示するバーの枠の見出し。
    BarsGroup,
    /// 設定: 5時間枠のバー。
    FiveHour,
    /// 設定: 週間枠のバー。
    Weekly,
    /// 設定: 表示するタスクバーの見出し。
    TaskbarLabel,
    /// 設定: メインのタスクバーだけ。
    TaskbarMain,
    /// 設定: 全てのタスクバー。
    TaskbarAll,
    /// 設定: このモニター（`{}` に説明と名前）のタスクバー。
    TaskbarMonitor,
    /// 設定: つながっていないモニター（`{}` に識別子）。
    TaskbarDisconnected,
    /// 設定: 表示の言語の見出し。
    LanguageLabel,
    /// 設定: Windows の表示言語に合わせる。
    LanguageAuto,
    /// 設定: Windows の起動時に起動する。
    Autostart,
    /// 設定: 新しいバージョンを確かめる。
    CheckUpdates,
    /// 設定: OK のボタン。
    Ok,
    /// 設定: キャンセルのボタン。
    Cancel,
    /// 設定: 保存に失敗した（`{}` に理由）。
    SaveFailed,
    /// 設定: 設定の置き場所が決まらない。
    NoConfigFolder,
    /// リセットまでの残り時間（`{}`）。リセットの日時に続けて出す。
    ResetsIn,
    /// 値を取得した日時（`{}`）。
    FetchedAt,
    /// モデル（`{}`）の週間枠。
    ModelWeekly,
    /// 状態: まだ1回も取得していない。
    Fetching,
    /// 状態: 問い合わせの回数の制限中。
    RateLimited,
    /// 状態: ログインの期限が切れ、更新を待っている。
    RenewingSignIn,
    /// 状態: CLI が見つからない。
    NotInstalled,
    /// 状態: 接続できない。
    NetworkError,
    /// 状態: サーバー・相手のプロセスがエラーを返した。
    ServerError,
    /// 状態: 応答の形が読めない。
    ProtocolError,
    /// メニュー: 新しいバージョン（`{}`）がある。選ぶと更新の案内を出す。
    UpdateAvailable,
    /// ポップアップ: 新しいバージョン（`{}`）がある。
    UpdateNotice,
    /// 更新の案内の見出し。
    UpdateTitle,
    /// winget で入れたときの更新の案内（`{}` はコマンド）。
    WingetGuide,
    /// 設定: 自動起動を変えられなかった（`{}` は理由）。
    AutostartFailed,
    /// 同じ設定フォルダの NORN が既に動いている（2つ目を起動したとき）。
    AlreadyRunning,
}

/// 全てのキー（テストで使う）。
#[cfg(test)]
const ALL_TEXTS: [Text; 41] = [
    Text::Refresh,
    Text::Settings,
    Text::Exit,
    Text::NeedsSignIn,
    Text::NoPlan,
    Text::ResetsAtTime,
    Text::ResetsOnDate,
    Text::AsOf,
    Text::SettingsTitle,
    Text::BarsGroup,
    Text::FiveHour,
    Text::Weekly,
    Text::TaskbarLabel,
    Text::TaskbarMain,
    Text::TaskbarAll,
    Text::TaskbarMonitor,
    Text::TaskbarDisconnected,
    Text::LanguageLabel,
    Text::LanguageAuto,
    Text::Autostart,
    Text::CheckUpdates,
    Text::Ok,
    Text::Cancel,
    Text::SaveFailed,
    Text::NoConfigFolder,
    Text::ResetsIn,
    Text::FetchedAt,
    Text::ModelWeekly,
    Text::Fetching,
    Text::RateLimited,
    Text::RenewingSignIn,
    Text::NotInstalled,
    Text::NetworkError,
    Text::ServerError,
    Text::ProtocolError,
    Text::UpdateAvailable,
    Text::UpdateNotice,
    Text::UpdateTitle,
    Text::WingetGuide,
    Text::AutostartFailed,
    Text::AlreadyRunning,
];

fn ja(key: Text) -> &'static str {
    match key {
        Text::Refresh => "今すぐ更新",
        Text::Settings => "設定...",
        Text::Exit => "終了",
        Text::NeedsSignIn => "要ログイン",
        Text::NoPlan => "プランなし",
        Text::ResetsAtTime => "{} にリセット",
        Text::ResetsOnDate => "{} にリセット",
        Text::AsOf => "{} 時点",
        Text::SettingsTitle => "NORN の設定",
        Text::BarsGroup => "表示するバー",
        Text::FiveHour => "5時間枠",
        Text::Weekly => "週間枠",
        Text::TaskbarLabel => "表示するタスクバー(&T)",
        Text::TaskbarMain => "メインのタスクバーだけ",
        Text::TaskbarAll => "全てのタスクバー",
        Text::TaskbarMonitor => "モニター: {}",
        Text::TaskbarDisconnected => "未接続のモニター: {}",
        Text::LanguageLabel => "表示の言語(&L)",
        Text::LanguageAuto => "自動（Windows に合わせる）",
        Text::Autostart => "Windows の起動時に起動する(&S)",
        Text::CheckUpdates => "新しいバージョンを確認する(&U)",
        Text::Ok => "OK",
        Text::Cancel => "キャンセル",
        Text::SaveFailed => "設定を保存できませんでした: {}",
        Text::NoConfigFolder => "設定を保存できませんでした: 環境変数 APPDATA がありません",
        Text::ResetsIn => "（あと {}）",
        Text::FetchedAt => "{} に取得",
        Text::ModelWeekly => "週間枠（{}）",
        Text::Fetching => "取得中",
        Text::RateLimited => "問い合わせ制限中",
        Text::RenewingSignIn => "ログインを更新中",
        Text::NotInstalled => "CLI が見つかりません",
        Text::NetworkError => "接続できません",
        Text::ServerError => "サーバーのエラー",
        Text::ProtocolError => "応答を読めません",
        Text::UpdateAvailable => "新しいバージョン {} があります...",
        Text::UpdateNotice => "新しいバージョン {} があります（右クリックのメニューで案内します）",
        Text::UpdateTitle => "NORN の更新",
        Text::WingetGuide => {
            "winget で入れた NORN は、次のコマンドで更新できます。コマンドはクリップボードにコピーしました。\n\n{}"
        }
        Text::AutostartFailed => "Windows の起動時に起動する設定を変えられませんでした: {}",
        Text::AlreadyRunning => "NORN は既に起動しています。",
    }
}

fn en(key: Text) -> &'static str {
    match key {
        Text::Refresh => "Refresh now",
        Text::Settings => "Settings...",
        Text::Exit => "Exit",
        Text::NeedsSignIn => "Sign-in needed",
        Text::NoPlan => "No plan",
        Text::ResetsAtTime => "Resets at {}",
        Text::ResetsOnDate => "Resets {}",
        Text::AsOf => "As of {}",
        Text::SettingsTitle => "NORN Settings",
        Text::BarsGroup => "Bars to show",
        Text::FiveHour => "5-hour",
        Text::Weekly => "Weekly",
        Text::TaskbarLabel => "&Taskbar",
        Text::TaskbarMain => "Main taskbar only",
        Text::TaskbarAll => "All taskbars",
        Text::TaskbarMonitor => "Monitor: {}",
        Text::TaskbarDisconnected => "Disconnected monitor: {}",
        Text::LanguageLabel => "&Language",
        Text::LanguageAuto => "Automatic (same as Windows)",
        Text::Autostart => "&Start with Windows",
        Text::CheckUpdates => "Check for &updates",
        Text::Ok => "OK",
        Text::Cancel => "Cancel",
        Text::SaveFailed => "Could not save the settings: {}",
        Text::NoConfigFolder => "Could not save the settings: the APPDATA environment variable is not set",
        Text::ResetsIn => " (in {})",
        Text::FetchedAt => "Updated {}",
        Text::ModelWeekly => "Weekly ({})",
        Text::Fetching => "Fetching",
        Text::RateLimited => "Rate limited",
        Text::RenewingSignIn => "Renewing sign-in",
        Text::NotInstalled => "CLI not found",
        Text::NetworkError => "Cannot connect",
        Text::ServerError => "Server error",
        Text::ProtocolError => "Unreadable response",
        Text::UpdateAvailable => "New version {} available...",
        Text::UpdateNotice => "New version {} available (see the right-click menu)",
        Text::UpdateTitle => "Update NORN",
        Text::WingetGuide => {
            "NORN was installed with winget. Update it with this command, which has been copied to the clipboard:\n\n{}"
        }
        Text::AutostartFailed => "Could not change Start with Windows: {}",
        Text::AlreadyRunning => "NORN is already running.",
    }
}

/// キーの文言。
pub fn text(language: Language, key: Text) -> &'static str {
    match language {
        Language::Ja => ja(key),
        Language::En => en(key),
    }
}

/// 文言の `{}` を `value` で埋める。
pub fn fill(template: &str, value: &str) -> String {
    template.replacen("{}", value, 1)
}

const JA_WEEKDAYS: [&str; 7] = ["日", "月", "火", "水", "木", "金", "土"];
const EN_WEEKDAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const EN_MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// 日時の書き方。`today` と同じ日なら時刻だけ（`14:40`）、違う日なら日付と曜日も付ける
/// （`12/21(日) 14:40`、`Sun, Dec 21, 14:40`）。
fn when(language: Language, at: LocalTime, today: LocalTime) -> String {
    let clock = format!("{:02}:{:02}", at.hour(), at.minute());
    if at.same_day(today) {
        return clock;
    }
    let weekday = usize::from(at.weekday());
    match language {
        Language::Ja => format!("{}/{}({}) {clock}", at.month(), at.day(), JA_WEEKDAYS[weekday]),
        Language::En => {
            format!("{}, {} {}, {clock}", EN_WEEKDAYS[weekday], EN_MONTHS[usize::from(at.month() - 1)], at.day())
        }
    }
}

/// リセットの日時（例: `14:40 にリセット`、`Resets at 14:40`、`12/21(日) 14:40 にリセット`）。
pub fn resets(language: Language, at: LocalTime, today: LocalTime) -> String {
    let key = if at.same_day(today) { Text::ResetsAtTime } else { Text::ResetsOnDate };
    fill(text(language, key), &when(language, at, today))
}

/// 前に取れた値の取得の日時（例: `14:40 時点`、`As of 14:40`）。
pub fn as_of(language: Language, at: LocalTime, today: LocalTime) -> String {
    fill(text(language, Text::AsOf), &when(language, at, today))
}

/// 値を取得した日時（例: `14:40 に取得`、`Updated 14:40`）。
pub fn fetched_at(language: Language, at: LocalTime, today: LocalTime) -> String {
    fill(text(language, Text::FetchedAt), &when(language, at, today))
}

/// リセットまでの残り時間（秒）を、リセットの日時に続ける形（例: `（あと 1時間56分）`、` (in 1 h 56 min)`）。
pub fn resets_in(language: Language, secs: u64) -> String {
    fill(text(language, Text::ResetsIn), &duration(language, secs))
}

/// 残り時間（秒）の書き方。1日以上は時間まで、1日未満は分まで出し、その下は切り捨てる（例: `1時間56分`、`1 h 56 min`、`6日10時間`、`6 d 10 h`）。
pub fn duration(language: Language, secs: u64) -> String {
    let minutes = secs / 60;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match language {
        Language::Ja if days > 0 => format!("{days}日{hours}時間"),
        Language::Ja if hours > 0 => format!("{hours}時間{minutes}分"),
        Language::Ja if minutes > 0 => format!("{minutes}分"),
        Language::Ja => "1分未満".to_string(),
        Language::En if days > 0 => format!("{days} d {hours} h"),
        Language::En if hours > 0 => format!("{hours} h {minutes} min"),
        Language::En if minutes > 0 => format!("{minutes} min"),
        Language::En => "< 1 min".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local(month: u16, day: u16, weekday: u16, hour: u16, minute: u16) -> LocalTime {
        LocalTime::new(2026, month, day, weekday, hour, minute).unwrap()
    }

    #[test]
    fn every_text_is_written_in_both_languages() {
        for key in ALL_TEXTS {
            for language in [Language::Ja, Language::En] {
                let written = text(language, key);
                assert!(!written.trim().is_empty(), "{language:?} {key:?}");
            }
            // `{}` の数は、両方の言語で同じで、多くても1つ。
            let holes = |language| text(language, key).matches("{}").count();
            assert_eq!(holes(Language::Ja), holes(Language::En), "{key:?}");
            assert!(holes(Language::Ja) <= 1, "{key:?}");
        }
    }

    #[test]
    fn auto_follows_the_windows_display_language() {
        // 0x0411 は日本語（日本）、0x0409 は英語（米国）、0x0804 は中国語（簡体字）。
        assert_eq!(LanguageSetting::Auto.resolve(0x0411), Language::Ja);
        assert_eq!(LanguageSetting::Auto.resolve(0x0409), Language::En);
        assert_eq!(LanguageSetting::Auto.resolve(0x0804), Language::En);
        assert_eq!(LanguageSetting::Auto.resolve(0), Language::En);
        assert_eq!(LanguageSetting::Ja.resolve(0x0409), Language::Ja);
        assert_eq!(LanguageSetting::En.resolve(0x0411), Language::En);
    }

    #[test]
    fn setting_text() {
        for setting in [LanguageSetting::Auto, LanguageSetting::Ja, LanguageSetting::En] {
            assert_eq!(LanguageSetting::parse(setting.as_str()), Some(setting));
        }
        assert_eq!(LanguageSetting::parse("JA"), None);
        assert_eq!(LanguageSetting::parse(""), None);
    }

    #[test]
    fn reset_and_as_of_times() {
        let today = local(12, 19, 6, 9, 5);
        assert_eq!(resets(Language::Ja, local(12, 19, 6, 14, 40), today), "14:40 にリセット");
        assert_eq!(resets(Language::En, local(12, 19, 6, 14, 40), today), "Resets at 14:40");
        assert_eq!(resets(Language::Ja, local(12, 21, 1, 4, 5), today), "12/21(月) 04:05 にリセット");
        assert_eq!(resets(Language::En, local(12, 21, 1, 4, 5), today), "Resets Mon, Dec 21, 04:05");
        assert_eq!(resets(Language::En, local(1, 2, 5, 0, 0), today), "Resets Fri, Jan 2, 00:00");
        assert_eq!(as_of(Language::Ja, local(12, 19, 6, 8, 59), today), "08:59 時点");
        assert_eq!(as_of(Language::En, local(12, 18, 5, 23, 59), today), "As of Fri, Dec 18, 23:59");
        assert_eq!(fetched_at(Language::Ja, local(12, 19, 6, 9, 0), today), "09:00 に取得");
        assert_eq!(fetched_at(Language::En, local(12, 18, 5, 23, 59), today), "Updated Fri, Dec 18, 23:59");
        assert_eq!(resets_in(Language::Ja, 116 * 60), "（あと 1時間56分）");
        assert_eq!(resets_in(Language::En, 30), " (in < 1 min)");
    }

    #[test]
    fn durations() {
        let cases = [
            (0, "1分未満", "< 1 min"),
            (59, "1分未満", "< 1 min"),
            (60, "1分", "1 min"),
            (3599, "59分", "59 min"),
            (3600, "1時間0分", "1 h 0 min"),
            (116 * 60 + 59, "1時間56分", "1 h 56 min"),
            (86_399, "23時間59分", "23 h 59 min"),
            (86_400, "1日0時間", "1 d 0 h"),
            (9254 * 60, "6日10時間", "6 d 10 h"),
        ];
        for (secs, ja, en) in cases {
            assert_eq!(duration(Language::Ja, secs), ja, "{secs}");
            assert_eq!(duration(Language::En, secs), en, "{secs}");
        }
    }
}
