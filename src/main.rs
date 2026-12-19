//! NORN — Claude・Codex・Muse Code の使用量を Windows のタスクバーに表示する常駐アプリ。
//!
//! 引数なし（または `--run`）で常駐し、タスクバーに使用量を表示する。取得の状態などは設定フォルダの `norn.log` に書く。
//! サービスを指定すると、そのサービスの使用量を1回ずつ取得して表示する。
//! コンソールのウィンドウは出さない。コンソールから起動したときは、そのコンソールに書く。

// テストはコンソールのアプリのままにする（テストの実行ファイルの出力を読むため）。
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod args;
mod autostart;
mod bar;
mod canvas;
mod claude;
mod clipboard;
mod codex;
mod config;
mod display;
#[cfg(test)]
mod gui_lock;
mod host;
mod http;
mod idle;
mod instance;
mod lang;
mod layout;
mod log;
mod menu;
mod menu_draw;
mod mock;
mod muse;
mod placement;
mod poller;
mod popup;
#[cfg(test)]
mod preview;
mod process;
mod render;
mod report;
mod rpc;
mod settings;
mod state;
mod taskbar;
#[cfg(test)]
mod test_dir;
mod text;
mod time;
mod tray_area;
mod update;
mod usage;
mod view;

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use args::{Mode, RunOptions};
use poller::{Environment, Poller, ServiceId, Source, Sources};

/// 取得を待つ上限（Claude Code の更新・Codex と Muse Code の起動を含む）。
const WAIT_LIMIT: Duration = Duration::from_secs(180);

/// 常駐で取得する順。
const ALL_SERVICES: [ServiceId; 3] = [ServiceId::Claude, ServiceId::Codex, ServiceId::Muse];

/// 実際に問い合わせる取得元。
fn system_source(service: ServiceId) -> Result<Box<dyn Source>, String> {
    Ok(match service {
        ServiceId::Claude => Box::new(claude::ClaudeSource::system().ok_or("USERPROFILE is not set")?),
        ServiceId::Codex => Box::new(codex::CodexSource::system()),
        ServiceId::Muse => Box::new(muse::MuseSource::system()),
    })
}

fn sources(services: &[ServiceId], mock: bool) -> Result<Sources, String> {
    services
        .iter()
        .map(|&service| {
            let source: Box<dyn Source> =
                if mock { Box::new(mock::MockSource::new(service)) } else { system_source(service)? };
            Ok((service, source))
        })
        .collect()
}

/// 選んだサービスを1回ずつ取得して表示する。
fn fetch_once(services: &[ServiceId]) -> Result<(), String> {
    let sources = sources(services, false)?;
    let expected = sources.len();
    let (changes, changed) = mpsc::channel();
    let poller = Poller::start(
        sources,
        Environment {
            clock: Box::new(time::now_unix),
            // 1回の取得では間隔を使わないので、ロック中かは見ない。
            activity: Box::new(|| idle::current_activity(false)),
            on_change: Box::new(move || {
                let _ = changes.send(());
            }),
            tick: poller::TICK,
            fixed_interval_secs: None,
        },
    );
    for _ in 0..expected {
        if changed.recv_timeout(WAIT_LIMIT).is_err() {
            eprintln!("timed out");
            break;
        }
    }
    println!("idle: {} s", idle::idle_secs());
    println!("{}", report::describe_all(&poller.snapshot(), time::now_unix()));
    Ok(())
}

/// 設定フォルダ `dir` の設定ファイルを読み、読んだ場所・読めなかったところ・使う言語をログに書く。
/// 設定フォルダが決まらなければ（`None`）、既定値を使う。
/// ログは設定フォルダに書く。
fn load_config(dir: Option<PathBuf>) -> (config::Config, Option<PathBuf>, lang::Language) {
    let Some(dir) = dir else {
        log::line("config: APPDATA is not set; using the defaults (no log file)");
        let config = config::Config::default();
        let language = config.language.resolve(lang::ui_language());
        return (config, None, language);
    };
    log::start(Some(&dir));
    let path = dir.join(config::FILE_NAME);
    let (config, warnings) = config::load(&path);
    log::line(&format!("NORN {} started; config: {}", env!("CARGO_PKG_VERSION"), path.display()));
    for warning in warnings {
        log::line(&format!("config: {warning}"));
    }
    let language = config.language.resolve(lang::ui_language());
    log::line(&format!("language: {language:?} ({})", config.language.as_str()));
    (config, Some(path), language)
}

/// 同じ設定フォルダの常駐が既に動いていることを、メッセージボックスで知らせる。
/// ログは動いている方が書いているので、ここでは書かない。
fn tell_already_running(dir: Option<&std::path::Path>) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MessageBoxW};
    let config = dir.map(|dir| config::load(&dir.join(config::FILE_NAME)).0).unwrap_or_default();
    let language = config.language.resolve(lang::ui_language());
    let wide = |text: &str| text.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (body, title) = (wide(lang::text(language, lang::Text::AlreadyRunning)), wide("NORN"));
    unsafe {
        MessageBoxW(
            None,
            windows::core::PCWSTR(body.as_ptr()),
            windows::core::PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        )
    };
}

fn run(options: &RunOptions) -> Result<(), String> {
    let config_dir = options.config_dir.clone().or_else(config::default_dir);
    // 同じ設定フォルダの常駐が動いていれば、知らせて終わる。`_instance` は常駐の間持つ。
    let _instance = match instance::claim(&instance::mutex_name(config_dir.as_deref()))? {
        instance::Claim::First(instance) => instance,
        instance::Claim::AlreadyRunning => {
            tell_already_running(config_dir.as_deref());
            return Ok(());
        }
    };
    let (config, config_path, language) = load_config(config_dir);
    // 模擬の起動では GitHub に問い合わせず、ブラウザーも開かない。
    let latest: update::NewSource = if options.mock {
        let tag = options.mock_latest.clone().unwrap_or_else(|| update::CURRENT.to_string());
        Box::new(move || Box::new(update::MockLatest { tag: tag.clone() }))
    } else {
        Box::new(|| Box::new(update::GitHub))
    };
    let open_url: host::OpenUrl = if options.mock {
        Box::new(|url| {
            log::line(&format!("mock: would open {url}"));
            Ok(())
        })
    } else {
        Box::new(clipboard::open_in_browser)
    };
    let result = sources(&ALL_SERVICES, options.mock).and_then(|sources| {
        host::run(
            sources,
            host::Options {
                exit_after_secs: options.exit_after_secs,
                fixed_interval_secs: options.mock_interval_secs,
                config,
                config_path,
                // 起動の引数で選んだタスクバーは、設定より優先する（設定ファイルは書き換えない）。
                taskbar_override: options.taskbar.clone(),
                language,
                latest,
                autostart_key: options.autostart_key.clone().unwrap_or_else(|| autostart::RUN_KEY.to_string()),
                open_url,
            },
        )
    });
    if let Err(message) = &result {
        // コンソールの無い起動でも残るように、ログに書く。
        log::line(&format!("error: {message}"));
    }
    result
}

/// タスクバーと、`--taskbar` に渡すモニターの識別子を一覧する。
fn list_taskbars() {
    for taskbar in taskbar::all_taskbars() {
        let kind = if taskbar.is_main { "main" } else { "secondary" };
        match &taskbar.monitor {
            Some(monitor) => println!("{kind}\t{}\t{}\t{}", monitor.name, monitor.description, monitor.id),
            None => println!("{kind}\t(monitor unknown)"),
        }
    }
}

/// 出力の先が無ければ（コンソールから起動し、出力を振り向けていない）、親のコンソールにつなぐ。
/// 出力をファイルやパイプへ振り向けたときは、そのまま使う。
fn attach_parent_console() {
    use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
    let has_output =
        unsafe { GetStdHandle(STD_OUTPUT_HANDLE) }.is_ok_and(|handle| !handle.is_invalid() && !handle.0.is_null());
    if !has_output {
        // 親にコンソールが無ければ失敗するだけ（そのときは出力を捨てる）。
        let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
}

fn main() {
    attach_parent_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = match args::parse(&args) {
        Ok(mode) => mode,
        Err(message) => {
            eprintln!("{message}\n{}", args::USAGE);
            std::process::exit(2);
        }
    };
    let result = match &mode {
        Mode::Once(services) => fetch_once(services),
        Mode::Run(options) => run(options),
        Mode::ListTaskbars => {
            list_taskbars();
            Ok(())
        }
    };
    if let Err(message) = result {
        eprintln!("{message}");
        std::process::exit(1);
    }
}
