//! 設定ファイル（`config.toml`）の型と読み書き。
//!
//! 読むときは、知らないキーを無視し、読めない値はその項目だけ既定値にして、理由を警告として返す。
//! ファイルが無ければ既定値を使い、書くのは設定を保存するときだけ。

use std::io;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::lang::LanguageSetting;
use crate::poller::ServiceId;
use crate::view::Toggles;

/// 設定フォルダの中の設定ファイルの名前。
pub const FILE_NAME: &str = "config.toml";

/// 表示するタスクバー。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TaskbarChoice {
    /// メインのタスクバーだけ。
    Main,
    /// 全てのタスクバー。
    All,
    /// このモニターの識別子（空でない）のタスクバー。
    Monitor(String),
}

impl TaskbarChoice {
    /// 設定と起動の引数での書き方（`main`・`all`・モニターの識別子）から作る。空の文字列は `None`。
    pub fn parse(text: &str) -> Option<TaskbarChoice> {
        match text {
            "" => None,
            "main" => Some(TaskbarChoice::Main),
            "all" => Some(TaskbarChoice::All),
            id => Some(TaskbarChoice::Monitor(id.to_string())),
        }
    }

    /// `parse` で読める書き方。
    pub fn as_str(&self) -> &str {
        match self {
            TaskbarChoice::Main => "main",
            TaskbarChoice::All => "all",
            TaskbarChoice::Monitor(id) => id,
        }
    }
}

/// サービスごとの、表示するバー。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarToggles {
    pub claude: Toggles,
    pub codex: Toggles,
    pub muse: Toggles,
}

impl BarToggles {
    pub const ALL: BarToggles = BarToggles { claude: Toggles::ALL, codex: Toggles::ALL, muse: Toggles::ALL };

    pub fn of(&self, service: ServiceId) -> Toggles {
        match service {
            ServiceId::Claude => self.claude,
            ServiceId::Codex => self.codex,
            ServiceId::Muse => self.muse,
        }
    }

    fn of_mut(&mut self, service: ServiceId) -> &mut Toggles {
        match service {
            ServiceId::Claude => &mut self.claude,
            ServiceId::Codex => &mut self.codex,
            ServiceId::Muse => &mut self.muse,
        }
    }
}

/// サービスの、設定ファイルでのキー（表示の順）。
const SERVICE_KEYS: [(ServiceId, &str); 3] =
    [(ServiceId::Claude, "claude"), (ServiceId::Codex, "codex"), (ServiceId::Muse, "muse")];

/// 設定。自動起動は Windows の登録そのものを見るので、ここには持たない。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub bars: BarToggles,
    pub taskbar: TaskbarChoice,
    pub language: LanguageSetting,
    /// 新しいバージョンを確かめる。
    pub check_updates: bool,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            bars: BarToggles::ALL,
            taskbar: TaskbarChoice::Main,
            language: LanguageSetting::Auto,
            check_updates: true,
        }
    }
}

/// 真偽値のキーを読む。無ければ `default`、型が違えば警告を足して `default`。
fn read_bool(table: &Table, key: &str, path: &str, default: bool, warnings: &mut Vec<String>) -> bool {
    match table.get(key) {
        None => default,
        Some(Value::Boolean(value)) => *value,
        Some(other) => {
            warnings.push(format!("{path}: expected true or false, found {}", other.type_str()));
            default
        }
    }
}

/// 文字列のキーを `read` で読む。無ければ `default`、読めなければ警告を足して `default`。
fn read_str<T>(
    table: &Table,
    key: &str,
    expected: &str,
    read: impl Fn(&str) -> Option<T>,
    default: T,
    warnings: &mut Vec<String>,
) -> T {
    match table.get(key) {
        None => default,
        Some(Value::String(text)) => read(text).unwrap_or_else(|| {
            warnings.push(format!("{key}: expected {expected}, found {text:?}"));
            default
        }),
        Some(other) => {
            warnings.push(format!("{key}: expected {expected}, found {}", other.type_str()));
            default
        }
    }
}

/// `[bars]` の表を読む。
fn read_bars(root: &Table, warnings: &mut Vec<String>) -> BarToggles {
    let mut bars = BarToggles::ALL;
    let table = match root.get("bars") {
        None => return bars,
        Some(Value::Table(table)) => table,
        Some(other) => {
            warnings.push(format!("bars: expected a table, found {}", other.type_str()));
            return bars;
        }
    };
    for (service, key) in SERVICE_KEYS {
        let path = format!("bars.{key}");
        let service_table = match table.get(key) {
            None => continue,
            Some(Value::Table(service_table)) => service_table,
            Some(other) => {
                warnings.push(format!("{path}: expected a table, found {}", other.type_str()));
                continue;
            }
        };
        let toggles = bars.of_mut(service);
        toggles.five_hour =
            read_bool(service_table, "five_hour", &format!("{path}.five_hour"), toggles.five_hour, warnings);
        toggles.weekly = read_bool(service_table, "weekly", &format!("{path}.weekly"), toggles.weekly, warnings);
    }
    bars
}

/// 設定ファイルの中身を読む。読めないところの警告（1件1行）を添える。
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let root: Table = match text.parse() {
        Ok(root) => root,
        Err(error) => {
            let message = error.to_string().trim_end().replace('\n', " | ");
            return (Config::default(), vec![format!("not a valid TOML file; using the defaults: {message}")]);
        }
    };
    let default = Config::default();
    let mut warnings = Vec::new();
    let config = Config {
        bars: read_bars(&root, &mut warnings),
        taskbar: read_str(
            &root,
            "taskbar",
            "\"main\", \"all\" or a monitor id",
            TaskbarChoice::parse,
            default.taskbar,
            &mut warnings,
        ),
        language: read_str(
            &root,
            "language",
            "\"auto\", \"ja\" or \"en\"",
            LanguageSetting::parse,
            default.language,
            &mut warnings,
        ),
        check_updates: read_bool(&root, "check_updates", "check_updates", default.check_updates, &mut warnings),
    };
    (config, warnings)
}

/// 設定ファイルの中身にする。
pub fn to_toml(config: &Config) -> String {
    let mut root = Table::new();
    root.insert("language".into(), Value::String(config.language.as_str().into()));
    root.insert("taskbar".into(), Value::String(config.taskbar.as_str().into()));
    root.insert("check_updates".into(), Value::Boolean(config.check_updates));
    let mut bars = Table::new();
    for (service, key) in SERVICE_KEYS {
        let toggles = config.bars.of(service);
        let mut service_table = Table::new();
        service_table.insert("five_hour".into(), Value::Boolean(toggles.five_hour));
        service_table.insert("weekly".into(), Value::Boolean(toggles.weekly));
        bars.insert(key.into(), Value::Table(service_table));
    }
    root.insert("bars".into(), Value::Table(bars));
    root.to_string()
}

/// 既定の設定フォルダ（`%APPDATA%\NORN`）。`APPDATA` が無ければ `None`。
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join("NORN"))
}

/// 設定ファイルを読む。無ければ既定値（警告なし）。読めなければ既定値と警告。
pub fn load(path: &Path) -> (Config, Vec<String>) {
    match std::fs::read_to_string(path) {
        Ok(text) => parse(&text),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (Config::default(), Vec::new()),
        Err(error) => (Config::default(), vec![format!("cannot read {}; using the defaults: {error}", path.display())]),
    }
}

/// 設定ファイルに書く。フォルダが無ければ作る。別名のファイルに書いてから置き換えるので、
/// 途中で失敗しても前の設定ファイルは壊れない。
#[cfg_attr(not(test), allow(dead_code))] // 設定のダイアログから使う
pub fn save(path: &Path, config: &Config) -> io::Result<()> {
    let Some(name) = path.file_name() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("not a file path: {}", path.display())));
    };
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut temporary_name = name.to_os_string();
    temporary_name.push(".new");
    let temporary = path.with_file_name(temporary_name);
    std::fs::write(&temporary, to_toml(config))?;
    std::fs::rename(&temporary, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    const MONITOR: &str = r"\\?\DISPLAY#DELF016#5&4208295&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

    fn changed() -> Config {
        Config {
            bars: BarToggles {
                claude: Toggles { five_hour: false, weekly: true },
                codex: Toggles::ALL,
                muse: Toggles { five_hour: false, weekly: false },
            },
            taskbar: TaskbarChoice::Monitor(MONITOR.to_string()),
            language: LanguageSetting::En,
            check_updates: false,
        }
    }

    #[test]
    fn defaults() {
        let config = Config::default();
        assert_eq!(config.bars, BarToggles::ALL);
        assert_eq!(config.taskbar, TaskbarChoice::Main);
        assert_eq!(config.language, LanguageSetting::Auto);
        assert!(config.check_updates);
        assert_eq!(parse(""), (Config::default(), Vec::new()));
    }

    #[test]
    fn round_trip_keeps_every_value() {
        for config in [Config::default(), changed()] {
            assert_eq!(parse(&to_toml(&config)), (config.clone(), Vec::new()));
        }
        let all = Config { taskbar: TaskbarChoice::All, language: LanguageSetting::Ja, ..Config::default() };
        assert_eq!(parse(&to_toml(&all)), (all, Vec::new()));
    }

    #[test]
    fn written_file_is_readable_by_hand() {
        let text = to_toml(&changed());
        assert!(text.contains("language = \"en\"\n"), "{text}");
        assert!(text.contains("[bars.claude]\nfive_hour = false\nweekly = true\n"), "{text}");
        // モニターの識別子の `\` は、そのまま読める形（リテラル文字列）で書かれる。
        assert!(text.contains(&format!("taskbar = '{MONITOR}'\n")), "{text}");
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let text = "future = 1\nlanguage = \"ja\"\n[bars.claude]\nweekly = false\nother = \"x\"\n[bars.gemini]\nweekly = true\n";
        let (config, warnings) = parse(text);
        assert_eq!(warnings, Vec::<String>::new());
        assert_eq!(config.language, LanguageSetting::Ja);
        assert_eq!(config.bars.claude, Toggles { five_hour: true, weekly: false });
    }

    #[test]
    fn unreadable_values_fall_back_one_by_one() {
        let text = "language = \"fr\"\ntaskbar = \"\"\ncheck_updates = \"no\"\n\
                    [bars]\ncodex = false\n[bars.claude]\nfive_hour = 0\nweekly = false\n";
        let (config, warnings) = parse(text);
        assert_eq!(
            config,
            Config {
                bars: BarToggles { claude: Toggles { five_hour: true, weekly: false }, ..BarToggles::ALL },
                ..Config::default()
            }
        );
        assert_eq!(
            warnings,
            vec![
                "bars.claude.five_hour: expected true or false, found integer",
                "bars.codex: expected a table, found boolean",
                "taskbar: expected \"main\", \"all\" or a monitor id, found \"\"",
                "language: expected \"auto\", \"ja\" or \"en\", found \"fr\"",
                "check_updates: expected true or false, found string",
            ]
        );
        let (config, warnings) = parse("bars = 1\ntaskbar = 2\n");
        assert_eq!(config, Config::default());
        assert_eq!(
            warnings,
            vec![
                "bars: expected a table, found integer",
                "taskbar: expected \"main\", \"all\" or a monitor id, found integer"
            ]
        );
    }

    #[test]
    fn broken_file_uses_defaults_with_one_warning() {
        let (config, warnings) = parse("language = \"ja\"\nlanguage = \"en\"\n");
        assert_eq!(config, Config::default());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("not a valid TOML file"), "{warnings:?}");
        assert!(!warnings[0].contains('\n'));
    }

    #[test]
    fn load_and_save() {
        let dir = TempDir::new("config");
        let path = dir.path().join("sub").join(FILE_NAME);
        assert_eq!(load(&path), (Config::default(), Vec::new()));
        save(&path, &changed()).unwrap();
        assert_eq!(load(&path), (changed(), Vec::new()));
        // 上書きしても別名のファイルは残らない。
        save(&path, &Config::default()).unwrap();
        assert_eq!(load(&path), (Config::default(), Vec::new()));
        let names: Vec<_> =
            std::fs::read_dir(path.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(names, vec![std::ffi::OsString::from(FILE_NAME)]);
        assert!(save(Path::new(""), &Config::default()).is_err());
    }

    #[test]
    fn unreadable_file_uses_defaults_with_a_warning() {
        let dir = TempDir::new("config-unreadable");
        let path = dir.path().join(FILE_NAME);
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        let (config, warnings) = load(&path);
        assert_eq!(config, Config::default());
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("cannot read"), "{warnings:?}");
    }

    #[test]
    fn taskbar_choice_text() {
        assert_eq!(TaskbarChoice::parse(""), None);
        for choice in [TaskbarChoice::Main, TaskbarChoice::All, TaskbarChoice::Monitor(MONITOR.to_string())] {
            assert_eq!(TaskbarChoice::parse(choice.as_str()), Some(choice.clone()));
        }
    }
}
