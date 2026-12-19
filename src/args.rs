//! 起動の引数の解釈。

use std::path::PathBuf;

use crate::config::TaskbarChoice;
use crate::poller::ServiceId;

/// 起動のしかた。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// 選んだサービスを1回ずつ取得して表示し、終わる（1つ以上。重複なし、指定の順）。
    Once(Vec<ServiceId>),
    /// 常駐する（引数なし、または `--run`）。
    Run(RunOptions),
    /// タスクバーと、そのモニターの識別子を一覧して終わる。
    ListTaskbars,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// 実際の問い合わせを送らず、模擬の値を使う。
    pub mock: bool,
    /// この秒数（1以上）がたったら終わる（確かめるための起動向け）。
    pub exit_after_secs: Option<u32>,
    /// 模擬の取得の間隔（秒。`MOCK_INTERVAL_SECS` の範囲）。操作の様子によらず、この間隔で取得する。`mock` のときだけ。
    pub mock_interval_secs: Option<u32>,
    /// 表示するタスクバー（モニターは `--list-taskbars` が出す識別子）。指定すれば設定より優先する（設定は書き換えない）。
    pub taskbar: Option<TaskbarChoice>,
    /// 設定フォルダ（空でない）。`None` なら既定のフォルダ。
    pub config_dir: Option<PathBuf>,
    /// 模擬の最新リリースのタグ（空でない）。`mock` のときだけ。`None` なら今のバージョンが最新とみなす。
    pub mock_latest: Option<String>,
    /// 自動起動を登録するキー（`HKEY_CURRENT_USER` の下。空でなく `\` で始まらない）。`mock` のときだけ。
    /// `None` なら Windows の `Run` のキー。
    pub autostart_key: Option<String>,
}

/// `--mock-interval` に渡せる秒数。
pub const MOCK_INTERVAL_SECS: std::ops::RangeInclusive<u32> = 5..=3600;

pub const USAGE: &str = "usage:\n  NORN [--run] [--mock [--mock-interval <seconds>] [--mock-latest <tag>] [--mock-autostart-key <key>]] [--exit-after <seconds>] [--taskbar main|all|<monitor id>] [--config-dir <folder>]   (stays resident)\n  NORN --list-taskbars                                                                                                                (lists taskbars and monitor ids)\n  NORN [--claude] [--codex] [--muse]                                                                                                  (fetches each selected service once)";

/// 引数（プログラム名を除く）を解釈する。知らない引数・重複・組み合わせの誤りはエラーにする。
pub fn parse(args: &[String]) -> Result<Mode, String> {
    let mut services = Vec::new();
    let mut run = false;
    let mut mock = false;
    let mut exit_after_secs = None;
    let mut mock_interval_secs = None;
    let mut taskbar = None;
    let mut config_dir = None;
    let mut mock_latest = None;
    let mut autostart_key = None;
    let mut list_taskbars = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let service = match arg.as_str() {
            "--claude" => Some(ServiceId::Claude),
            "--codex" => Some(ServiceId::Codex),
            "--muse" => Some(ServiceId::Muse),
            _ => None,
        };
        if let Some(service) = service {
            if services.contains(&service) {
                return Err(format!("{arg} is given twice"));
            }
            services.push(service);
            continue;
        }
        match arg.as_str() {
            "--run" if !run => run = true,
            "--mock" if !mock => mock = true,
            "--exit-after" if exit_after_secs.is_none() => {
                let value = iter.next().ok_or("--exit-after needs a number of seconds")?;
                match value.parse::<u32>() {
                    Ok(secs) if secs >= 1 => exit_after_secs = Some(secs),
                    _ => return Err(format!("--exit-after needs a whole number of seconds from 1: {value}")),
                }
            }
            "--mock-interval" if mock_interval_secs.is_none() => {
                let value = iter.next().ok_or("--mock-interval needs a number of seconds")?;
                match value.parse::<u32>() {
                    Ok(secs) if MOCK_INTERVAL_SECS.contains(&secs) => mock_interval_secs = Some(secs),
                    _ => {
                        return Err(format!(
                            "--mock-interval needs a whole number of seconds from {} to {}: {value}",
                            MOCK_INTERVAL_SECS.start(),
                            MOCK_INTERVAL_SECS.end()
                        ));
                    }
                }
            }
            "--taskbar" if taskbar.is_none() => {
                let value = iter.next().ok_or("--taskbar needs main, all or a monitor id")?;
                taskbar = Some(TaskbarChoice::parse(value).ok_or("--taskbar needs main, all or a monitor id")?);
            }
            "--config-dir" if config_dir.is_none() => match iter.next() {
                Some(value) if !value.is_empty() => config_dir = Some(PathBuf::from(value)),
                _ => return Err("--config-dir needs a folder".to_string()),
            },
            "--mock-latest" if mock_latest.is_none() => match iter.next() {
                Some(value) if !value.is_empty() => mock_latest = Some(value.clone()),
                _ => return Err("--mock-latest needs a tag".to_string()),
            },
            "--mock-autostart-key" if autostart_key.is_none() => match iter.next() {
                Some(value) if !value.is_empty() && !value.starts_with('\\') => autostart_key = Some(value.clone()),
                _ => return Err("--mock-autostart-key needs a key under HKEY_CURRENT_USER".to_string()),
            },
            "--list-taskbars" if !list_taskbars => list_taskbars = true,
            "--run"
            | "--mock"
            | "--exit-after"
            | "--mock-interval"
            | "--taskbar"
            | "--config-dir"
            | "--mock-latest"
            | "--mock-autostart-key"
            | "--list-taskbars" => {
                return Err(format!("{arg} is given twice"));
            }
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    let resident_options = mock
        || exit_after_secs.is_some()
        || mock_interval_secs.is_some()
        || taskbar.is_some()
        || config_dir.is_some()
        || mock_latest.is_some()
        || autostart_key.is_some();
    if list_taskbars {
        if run || resident_options || !services.is_empty() {
            return Err("--list-taskbars takes no other arguments".to_string());
        }
        return Ok(Mode::ListTaskbars);
    }
    if !services.is_empty() {
        if run {
            return Err("--run watches every service; do not name services with it".to_string());
        }
        if resident_options {
            return Err(
                "only --run takes --mock, --exit-after, --taskbar, --config-dir and the --mock-* options".to_string()
            );
        }
        return Ok(Mode::Once(services));
    }
    // 引数なしも常駐（自動起動とエクスプローラーからの起動）。
    if !mock && (mock_interval_secs.is_some() || mock_latest.is_some() || autostart_key.is_some()) {
        return Err("--mock-interval, --mock-latest and --mock-autostart-key are only for --mock".to_string());
    }
    Ok(Mode::Run(RunOptions {
        mock,
        exit_after_secs,
        mock_interval_secs,
        taskbar,
        config_dir,
        mock_latest,
        autostart_key,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_str(args: &[&str]) -> Result<Mode, String> {
        parse(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn once_keeps_order() {
        assert_eq!(parse_str(&["--muse", "--claude"]), Ok(Mode::Once(vec![ServiceId::Muse, ServiceId::Claude])));
    }

    const PLAIN_RUN: RunOptions = RunOptions {
        mock: false,
        exit_after_secs: None,
        mock_interval_secs: None,
        taskbar: None,
        config_dir: None,
        mock_latest: None,
        autostart_key: None,
    };

    #[test]
    fn run_options() {
        assert_eq!(parse_str(&[]), Ok(Mode::Run(PLAIN_RUN)));
        assert_eq!(parse_str(&["--run"]), Ok(Mode::Run(PLAIN_RUN)));
        assert_eq!(
            parse_str(&["--mock", "--run", "--exit-after", "1"]),
            Ok(Mode::Run(RunOptions { mock: true, exit_after_secs: Some(1), ..PLAIN_RUN }))
        );
        assert_eq!(
            parse_str(&["--run", "--exit-after", "4294967295"]),
            Ok(Mode::Run(RunOptions { exit_after_secs: Some(u32::MAX), ..PLAIN_RUN }))
        );
        assert_eq!(
            parse_str(&["--run", "--config-dir", r"C:\tmp\norn test"]),
            Ok(Mode::Run(RunOptions { config_dir: Some(PathBuf::from(r"C:\tmp\norn test")), ..PLAIN_RUN }))
        );
        // `--run` は省ける。
        assert_eq!(
            parse_str(&["--mock", "--exit-after", "1"]),
            Ok(Mode::Run(RunOptions { mock: true, exit_after_secs: Some(1), ..PLAIN_RUN }))
        );
        assert_eq!(
            parse_str(&["--mock", "--mock-latest", "v9.0.0", "--mock-autostart-key", r"Software\NORN-test"]),
            Ok(Mode::Run(RunOptions {
                mock: true,
                mock_latest: Some("v9.0.0".into()),
                autostart_key: Some(r"Software\NORN-test".into()),
                ..PLAIN_RUN
            }))
        );
    }

    #[test]
    fn mock_only_options() {
        for bad in [
            &["--mock-latest", "v9.0.0"][..],
            &["--run", "--mock-latest", "v9.0.0"],
            &["--mock-autostart-key", r"Software\x"],
            &["--mock", "--mock-latest"],
            &["--mock", "--mock-latest", ""],
            &["--mock", "--mock-latest", "a", "--mock-latest", "b"],
            &["--mock", "--mock-autostart-key", ""],
            &["--mock", "--mock-autostart-key", r"\Software\x"],
            &["--claude", "--mock", "--mock-latest", "v1"],
            &["--list-taskbars", "--mock-latest", "v1"],
        ] {
            assert!(parse_str(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn mock_interval_bounds() {
        let interval_of = |value: &str| match parse_str(&["--run", "--mock", "--mock-interval", value]) {
            Ok(Mode::Run(options)) => Ok(options.mock_interval_secs),
            other => Err(format!("{other:?}")),
        };
        assert_eq!(interval_of("5"), Ok(Some(5)));
        assert_eq!(interval_of("3600"), Ok(Some(3600)));
        for bad in ["4", "3601", "0", "-5", "x", ""] {
            assert!(interval_of(bad).is_err(), "{bad:?}");
        }
        assert!(parse_str(&["--run", "--mock", "--mock-interval"]).is_err());
        assert!(parse_str(&["--run", "--mock", "--mock-interval", "10", "--mock-interval", "10"]).is_err());
        // 実際の取得では受け付けない（問い合わせの回数を増やさないため）。
        assert!(parse_str(&["--run", "--mock-interval", "10"]).is_err());
        assert!(parse_str(&["--codex", "--mock-interval", "10"]).is_err());
        assert!(parse_str(&["--list-taskbars", "--mock-interval", "10"]).is_err());
    }

    #[test]
    fn taskbar_choices() {
        let taskbar_of = |value: &str| match parse_str(&["--run", "--taskbar", value]) {
            Ok(Mode::Run(options)) => Ok(options.taskbar),
            other => Err(format!("{other:?}")),
        };
        assert_eq!(taskbar_of("main"), Ok(Some(TaskbarChoice::Main)));
        assert_eq!(taskbar_of("all"), Ok(Some(TaskbarChoice::All)));
        assert_eq!(taskbar_of(r"\\?\DISPLAY#X#1"), Ok(Some(TaskbarChoice::Monitor(r"\\?\DISPLAY#X#1".to_string()))));
        assert_eq!(parse_str(&["--list-taskbars"]), Ok(Mode::ListTaskbars));
    }

    #[test]
    fn exit_after_bounds() {
        for bad in [
            &["--run", "--exit-after", "0"][..],
            &["--run", "--exit-after", "-1"],
            &["--run", "--exit-after", "4294967296"],
            &["--run", "--exit-after", "x"],
            &["--run", "--exit-after"],
        ] {
            assert!(parse_str(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rejects_mistakes() {
        for bad in [
            &["--claude", "--claude"][..],
            &["--run", "--run"],
            &["--run", "--mock", "--mock"],
            &["--run", "--exit-after", "5", "--exit-after", "5"],
            &["--run", "--codex"],
            &["--claude", "--mock"],
            &["--claude", "--exit-after", "5"],
            &["--run", "--taskbar"],
            &["--run", "--taskbar", ""],
            &["--run", "--taskbar", "all", "--taskbar", "main"],
            &["--claude", "--taskbar", "all"],
            &["--list-taskbars", "--run"],
            &["--list-taskbars", "--config-dir", "x"],
            &["--run", "--config-dir"],
            &["--run", "--config-dir", ""],
            &["--run", "--config-dir", "a", "--config-dir", "b"],
            &["--claude", "--config-dir", "x"],
            &["--list-taskbars", "--list-taskbars"],
            &["--claude", "--list-taskbars"],
            &["--help"],
        ] {
            assert!(parse_str(bad).is_err(), "{bad:?}");
        }
    }
}
