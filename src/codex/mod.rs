//! Codex の使用量の取得（`codex app-server --stdio` の `account/rateLimits/read`）。
//! ログイン情報は Codex が扱い、NORN は読まない。取得のたびに起動し、終えたら閉じる。

pub mod api;
pub mod locate;
pub mod rpc;

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::json;

use crate::poller::Source;
use crate::process::{CREATE_NO_WINDOW, spawn_line_reader, wait_or_kill};
use crate::state::{Failure, FailureKind, Outcome};
use locate::Located;
use rpc::{RpcError, Session};

/// 1つの要求の応答を待つ時間。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// stdin を閉じてから終わるまでを待つ時間。
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);

/// 初期化・使用量の読み取りの順にやり取りし、使用量を返す。
pub fn read_usage<W: Write>(session: &mut Session<W>) -> Outcome {
    let initialize = json!({
        "clientInfo": { "name": "norn", "title": "NORN", "version": env!("CARGO_PKG_VERSION") },
        "capabilities": { "experimentalApi": false },
    });
    let result = session
        .request("initialize", initialize)
        .and_then(|_| session.notify("initialized"))
        .and_then(|_| session.request("account/rateLimits/read", json!({ "excludeResetCreditDetails": true })));
    match result {
        Ok(result) => match api::parse_rate_limits(&result) {
            Some(usage) => Outcome::Fetched(usage),
            None => Outcome::Failed(Failure::new(FailureKind::Protocol, "the rate limit response is not an object")),
        },
        Err(RpcError::Timeout(detail)) => Outcome::Failed(Failure::new(FailureKind::Network, detail)),
        Err(RpcError::Closed(detail)) => Outcome::Failed(Failure::new(FailureKind::Server, detail)),
        Err(RpcError::Remote { code, message }) => {
            Outcome::Failed(Failure::new(FailureKind::Server, format!("{message} (code {code:?})")))
        }
    }
}

pub struct CodexSource {
    /// 本体を探す処理（テストで差し替える）。
    locate: fn() -> Option<Located>,
}

impl CodexSource {
    pub fn system() -> Self {
        Self { locate: locate::locate_system }
    }
}

impl Source for CodexSource {
    fn fetch(&mut self, _now: i64) -> Outcome {
        let Some(located) = (self.locate)() else {
            return Outcome::Failed(Failure::new(FailureKind::NotInstalled, "codex.exe was not found"));
        };
        let spawned = Command::new(&located.exe)
            .args(["app-server", "--stdio"])
            .envs(located.env.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(e) => {
                return Outcome::Failed(Failure::new(
                    FailureKind::NotInstalled,
                    format!("cannot start {}: {e}", located.exe.display()),
                ));
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            wait_or_kill(&mut child, Duration::ZERO);
            return Outcome::Failed(Failure::new(FailureKind::Server, "codex pipes are unavailable"));
        };
        let mut session = Session::new(stdin, spawn_line_reader(stdout), REQUEST_TIMEOUT);
        let outcome = read_usage(&mut session);
        // stdin を閉じると app-server は終わる。終わらなければ止める。
        drop(session.into_writer());
        wait_or_kill(&mut child, EXIT_TIMEOUT);
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn run(lines: &[&str]) -> (Outcome, Vec<serde_json::Value>) {
        let (sender, receiver) = mpsc::channel();
        for line in lines {
            sender.send(line.to_string()).unwrap();
        }
        drop(sender);
        let mut session = Session::new(Vec::new(), receiver, Duration::from_secs(5));
        let outcome = read_usage(&mut session);
        let sent = String::from_utf8(session.into_writer())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (outcome, sent)
    }

    #[test]
    fn handshake_order_and_usage() {
        let (outcome, sent) = run(&[
            r#"{"id":1,"result":{"userAgent":"x"}}"#,
            r#"{"method":"account/rateLimits/updated","params":{}}"#,
            r#"{"id":2,"result":{"rateLimits":{"primary":{"usedPercent":30,"windowDurationMins":300,"resetsAt":10}}}}"#,
        ]);
        let methods: Vec<&str> = sent.iter().map(|m| m["method"].as_str().unwrap()).collect();
        assert_eq!(methods, ["initialize", "initialized", "account/rateLimits/read"]);
        assert_eq!(sent[0]["params"]["clientInfo"]["name"], "norn");
        assert_eq!(sent[2]["params"]["excludeResetCreditDetails"], true);
        let Outcome::Fetched(usage) = outcome else { panic!("{outcome:?}") };
        assert_eq!(usage.five_hour.unwrap().percent, 30.0);
    }

    #[test]
    fn errors_become_failures() {
        let (outcome, _) = run(&[r#"{"id":1,"error":{"code":-32603,"message":"not signed in"}}"#]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Server, .. })), "{outcome:?}");
        let (outcome, sent) = run(&[r#"{"id":1,"result":{}}"#]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Server, .. })), "{outcome:?}");
        assert_eq!(sent.len(), 3);
        let (outcome, _) = run(&[r#"{"id":1,"result":{}}"#, r#"{"id":2,"result":"text"}"#]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Protocol, .. })), "{outcome:?}");
    }

    #[test]
    fn missing_binary_is_not_installed() {
        let mut source = CodexSource { locate: || None };
        assert!(matches!(source.fetch(0), Outcome::Failed(Failure { kind: FailureKind::NotInstalled, .. })));
        let mut source =
            CodexSource { locate: || Some(Located { exe: "C:\\norn-no-such-dir\\codex.exe".into(), env: vec![] }) };
        assert!(matches!(source.fetch(0), Outcome::Failed(Failure { kind: FailureKind::NotInstalled, .. })));
    }
}
