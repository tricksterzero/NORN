//! NORN — Claude・Codex・Muse Code の使用量を Windows のタスクバーに表示する常駐アプリ。
//!
//! `--run` で常駐し、メインのタスクバーに使用量を表示する（取得の状態はコンソールにも書く）。
//! サービスを指定すると、そのサービスの使用量を1回ずつ取得して表示する。

mod args;
mod bar;
mod canvas;
mod claude;
mod codex;
mod display;
#[cfg(test)]
mod gui_lock;
mod host;
mod http;
mod idle;
mod layout;
mod mock;
mod muse;
mod placement;
mod poller;
#[cfg(test)]
mod preview;
mod process;
mod render;
mod report;
mod rpc;
mod state;
mod taskbar;
#[cfg(test)]
mod test_dir;
mod text;
mod time;
mod tray_area;
mod usage;
mod view;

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
            activity: Box::new(idle::current_activity),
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

fn run(options: &RunOptions) -> Result<(), String> {
    host::run(
        sources(&ALL_SERVICES, options.mock)?,
        options.exit_after_secs,
        options.mock_interval_secs,
        options.taskbar.clone(),
    )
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

fn main() {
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
