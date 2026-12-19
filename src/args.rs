//! 起動の引数の解釈。

use crate::poller::ServiceId;

/// 起動のしかた。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    /// 選んだサービスを1回ずつ取得して表示し、終わる（1つ以上。重複なし、指定の順）。
    Once(Vec<ServiceId>),
    /// 常駐する。
    Run(RunOptions),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunOptions {
    /// 実際の問い合わせを送らず、模擬の値を使う。
    pub mock: bool,
    /// この秒数（1以上）がたったら終わる（確かめるための起動向け）。
    pub exit_after_secs: Option<u32>,
}

pub const USAGE: &str = "usage:\n  NORN --run [--mock] [--exit-after <seconds>]   (stays resident)\n  NORN [--claude] [--codex] [--muse]             (fetches each selected service once)";

/// 引数（プログラム名を除く）を解釈する。知らない引数・重複・組み合わせの誤りはエラーにする。
pub fn parse(args: &[String]) -> Result<Mode, String> {
    let mut services = Vec::new();
    let mut run = false;
    let mut mock = false;
    let mut exit_after_secs = None;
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
            "--run" | "--mock" | "--exit-after" => return Err(format!("{arg} is given twice")),
            _ => return Err(format!("unknown argument: {arg}")),
        }
    }
    if run {
        if !services.is_empty() {
            return Err("--run watches every service; do not name services with it".to_string());
        }
        return Ok(Mode::Run(RunOptions { mock, exit_after_secs }));
    }
    if mock || exit_after_secs.is_some() {
        return Err("--mock and --exit-after are only for --run".to_string());
    }
    if services.is_empty() {
        return Err("nothing to do".to_string());
    }
    Ok(Mode::Once(services))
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

    #[test]
    fn run_options() {
        assert_eq!(parse_str(&["--run"]), Ok(Mode::Run(RunOptions { mock: false, exit_after_secs: None })));
        assert_eq!(
            parse_str(&["--mock", "--run", "--exit-after", "1"]),
            Ok(Mode::Run(RunOptions { mock: true, exit_after_secs: Some(1) }))
        );
        assert_eq!(
            parse_str(&["--run", "--exit-after", "4294967295"]),
            Ok(Mode::Run(RunOptions { mock: false, exit_after_secs: Some(u32::MAX) }))
        );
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
            &[][..],
            &["--claude", "--claude"],
            &["--run", "--run"],
            &["--run", "--mock", "--mock"],
            &["--run", "--exit-after", "5", "--exit-after", "5"],
            &["--run", "--codex"],
            &["--mock"],
            &["--claude", "--exit-after", "5"],
            &["--help"],
        ] {
            assert!(parse_str(bad).is_err(), "{bad:?}");
        }
    }
}
