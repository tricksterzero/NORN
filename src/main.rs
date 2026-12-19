//! NORN — Claude・Codex・Muse Code の使用量を Windows のタスクバーに表示する常駐アプリ。
//!
//! 今は取得の部分だけで、指定したサービスの使用量を取得のスレッドで1回ずつ取得して表示する。

mod claude;
mod codex;
mod http;
mod idle;
mod muse;
mod poller;
mod process;
mod rpc;
mod state;
#[cfg(test)]
mod test_dir;
mod time;
mod usage;

use std::sync::mpsc;
use std::time::Duration;

use poller::{Environment, Poller, ServiceId, Source};
use state::{ServiceState, Status};
use usage::Window;

/// 取得を待つ上限（Claude Code の更新・Codex と Muse Code の起動を含む）。
const WAIT_LIMIT: Duration = Duration::from_secs(180);

fn describe_window(name: &str, window: &Window, now: i64) -> String {
    let reset = match window.resets_at {
        Some(at) => format!("resets in {} min", (at - now).max(0) / 60),
        None => "no reset time".to_string(),
    };
    format!("  {name}: {:.1}% ({reset})", window.percent)
}

fn describe(state: &ServiceState, now: i64) -> String {
    let mut lines = vec![match &state.status {
        Status::Failed(failure) => format!("  status: {:?}: {}", failure.kind, failure.detail),
        other => format!("  status: {other:?}"),
    }];
    if let Some(reading) = &state.last {
        let usage = &reading.usage;
        if let Some(window) = &usage.five_hour {
            lines.push(describe_window("5-hour", window, now));
        }
        if let Some(window) = &usage.weekly {
            lines.push(describe_window("weekly", window, now));
        }
        for model in &usage.models {
            lines.push(describe_window(&format!("weekly ({})", model.model), &model.window, now));
        }
    }
    lines.join("\n")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut sources: Vec<(ServiceId, Box<dyn Source>)> = Vec::new();
    if args.iter().any(|a| a == "--claude") {
        let Some(source) = claude::ClaudeSource::system() else {
            eprintln!("USERPROFILE is not set");
            std::process::exit(1);
        };
        sources.push((ServiceId::Claude, Box::new(source)));
    }
    if args.iter().any(|a| a == "--codex") {
        sources.push((ServiceId::Codex, Box::new(codex::CodexSource::system())));
    }
    if args.iter().any(|a| a == "--muse") {
        sources.push((ServiceId::Muse, Box::new(muse::MuseSource::system())));
    }
    if sources.is_empty() {
        eprintln!("usage: NORN [--claude] [--codex] [--muse]   (fetches each selected service once)");
        std::process::exit(2);
    }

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
        },
    );
    for _ in 0..expected {
        if changed.recv_timeout(WAIT_LIMIT).is_err() {
            eprintln!("timed out");
            break;
        }
    }
    let now = time::now_unix();
    println!("idle: {} s", idle::idle_secs());
    for (id, state) in poller.snapshot() {
        println!("{id:?}:\n{}", describe(&state, now));
    }
}
