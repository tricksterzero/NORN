//! Muse Code の使用量の取得（`muse serve` の `usage/read`、値が無ければ `usage/refresh`）。
//! ログイン情報は Muse Code が扱い、NORN は読まない。取得のたびに起動し、終えたら閉じる。

pub mod api;

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{Value, json};

use crate::poller::Source;
use crate::process::{CREATE_NO_WINDOW, spawn_line_reader, wait_or_kill};
use crate::rpc::{RpcError, Session};
use crate::state::{Failure, FailureKind, Outcome};
use api::UsageAnswer;

/// 1つの要求の応答を待つ時間。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
/// stdin を閉じてから終わるまでを待つ時間。
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
/// `usage/refresh` の間隔の制限（ホストあたり60秒に1回）に当たったときのエラー。
const REFRESH_RATE_LIMITED: i64 = -32080;
/// `usage/refresh` が使えない（Meta アカウントでログインしていない）ときのエラー。
const REFRESH_UNAVAILABLE: i64 = -32081;
/// 間隔の制限に当たったときに待つ秒数。
const REFRESH_INTERVAL_SECS: u64 = 60;

/// `muse serve` とのやり取りを始める。muse serve は `jsonrpc` の無いメッセージを -32600 で断るので付ける
/// （1.5.1 で確認）。
pub fn new_session<W: Write>(writer: W, lines: std::sync::mpsc::Receiver<String>, timeout: Duration) -> Session<W> {
    Session::new(writer, lines, timeout).with_jsonrpc_version()
}

/// 初期化・使用量の読み取りの順にやり取りし、使用量を返す。
/// `usage/read` はホストが最後に観測した値で、起動したばかりでは無いことがあるので、そのときは `usage/refresh` で読み直す。
pub fn read_usage<W: Write>(session: &mut Session<W>) -> Outcome {
    let initialize = json!({
        "clientInfo": { "name": "norn", "title": "NORN", "version": env!("CARGO_PKG_VERSION") },
        // usage/refresh は実験的なメソッドなので、使うには experimentalApi が要る。
        "capabilities": { "experimentalApi": true },
    });
    let read = session
        .request("initialize", initialize)
        .and_then(|_| session.notify("initialized"))
        .and_then(|_| session.request("usage/read", Value::Null));
    let read = match read {
        Ok(result) => api::parse_answer(&result),
        Err(error) => return Outcome::Failed(error.into()),
    };
    if !matches!(read, UsageAnswer::Absent { .. }) {
        return answer_outcome(read);
    }
    match session.request("usage/refresh", Value::Null) {
        Ok(result) => answer_outcome(api::parse_answer(&result)),
        Err(RpcError::Remote { code: Some(REFRESH_UNAVAILABLE), .. }) => Outcome::NeedsLogin,
        Err(RpcError::Remote { code: Some(REFRESH_RATE_LIMITED), .. }) => {
            Outcome::RateLimited { retry_after: Some(REFRESH_INTERVAL_SECS) }
        }
        Err(error) => Outcome::Failed(error.into()),
    }
}

/// 解釈した結果を取得の結果にする。使用量が無く、サブスクリプションがあると明示されていなければ、プランなしとする。
fn answer_outcome(answer: UsageAnswer) -> Outcome {
    match answer {
        UsageAnswer::Usage(usage) => Outcome::Fetched(usage),
        UsageAnswer::Absent { subscription_active: Some(true) } => {
            Outcome::Failed(Failure::new(FailureKind::Server, "the subscription is active but has no usage data"))
        }
        UsageAnswer::Absent { .. } => Outcome::NoPlan,
        UsageAnswer::Malformed => {
            Outcome::Failed(Failure::new(FailureKind::Protocol, "the usage response is not readable"))
        }
    }
}

/// PATH のフォルダから `muse.exe` を探す。
pub fn locate_system() -> Option<PathBuf> {
    let path_dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    locate(&path_dirs)
}

/// `path_dirs` を順に見て、最初にある `muse.exe` を返す。
pub fn locate(path_dirs: &[PathBuf]) -> Option<PathBuf> {
    path_dirs.iter().map(|dir| dir.join("muse.exe")).find(|exe| exe.is_file())
}

pub struct MuseSource {
    /// 本体を探す処理（テストで差し替える）。
    locate: fn() -> Option<PathBuf>,
}

impl MuseSource {
    pub fn system() -> Self {
        Self { locate: locate_system }
    }
}

impl Source for MuseSource {
    fn fetch(&mut self, _now: i64) -> Outcome {
        let Some(exe) = (self.locate)() else {
            return Outcome::Failed(Failure::new(FailureKind::NotInstalled, "muse.exe was not found"));
        };
        fetch_with(&exe)
    }
}

fn fetch_with(exe: &Path) -> Outcome {
    let spawned = Command::new(exe)
        .arg("serve")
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
                format!("cannot start {}: {e}", exe.display()),
            ));
        }
    };
    let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
        wait_or_kill(&mut child, Duration::ZERO);
        return Outcome::Failed(Failure::new(FailureKind::Server, "muse pipes are unavailable"));
    };
    let mut session = new_session(stdin, spawn_line_reader(stdout), REQUEST_TIMEOUT);
    let outcome = read_usage(&mut session);
    // stdin を閉じると muse serve は終わる。終わらなければ止める。
    drop(session.into_writer());
    wait_or_kill(&mut child, EXIT_TIMEOUT);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;
    use crate::usage::Window;
    use std::sync::mpsc;

    fn run(lines: &[&str]) -> (Outcome, Vec<Value>) {
        let (sender, receiver) = mpsc::channel();
        for line in lines {
            sender.send(line.to_string()).unwrap();
        }
        drop(sender);
        let mut session = new_session(Vec::new(), receiver, Duration::from_secs(5));
        let outcome = read_usage(&mut session);
        let sent = String::from_utf8(session.into_writer())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (outcome, sent)
    }

    fn methods(sent: &[Value]) -> Vec<&str> {
        sent.iter().map(|m| m["method"].as_str().unwrap()).collect()
    }

    const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"result":{"serverInfo":{"name":"muse","version":"1.5.1"}}}"#;
    const USAGE: &str = r#"{"usage":{"observedAtMs":1,"tier":"t","window":{"usedPercent":12,"resetsAtMs":5000,"windowDurationMins":300},"weekly":{"usedPercent":34,"resetsAtMs":9000}}}"#;

    #[test]
    fn observed_usage_needs_no_refresh() {
        let read = format!(r#"{{"jsonrpc":"2.0","id":2,"result":{USAGE}}}"#);
        let (outcome, sent) = run(&[INIT, r#"{"method":"usage/changed","params":{}}"#, &read]);
        assert_eq!(methods(&sent), ["initialize", "initialized", "usage/read"]);
        assert!(sent.iter().all(|m| m["jsonrpc"] == "2.0"), "{sent:?}");
        assert_eq!(sent[0]["params"]["capabilities"]["experimentalApi"], true);
        assert_eq!(sent[0]["params"]["clientInfo"]["name"], "norn");
        assert!(sent[2].get("params").is_none());
        let Outcome::Fetched(usage) = outcome else { panic!("{outcome:?}") };
        assert_eq!(usage.five_hour, Some(Window { percent: 12.0, resets_at: Some(5) }));
        assert_eq!(usage.weekly, Some(Window { percent: 34.0, resets_at: Some(9) }));
    }

    #[test]
    fn empty_read_falls_back_to_refresh() {
        let refresh = format!(r#"{{"jsonrpc":"2.0","id":3,"result":{USAGE}}}"#);
        let (outcome, sent) = run(&[INIT, r#"{"jsonrpc":"2.0","id":2,"result":{}}"#, &refresh]);
        assert_eq!(methods(&sent), ["initialize", "initialized", "usage/read", "usage/refresh"]);
        assert!(matches!(outcome, Outcome::Fetched(_)), "{outcome:?}");
    }

    #[test]
    fn logged_out_host_needs_login() {
        // サインインしていない muse 1.5.1 が返した応答。
        let (outcome, _) = run(&[
            INIT,
            r#"{"jsonrpc":"2.0","id":2,"result":{}}"#,
            r#"{"jsonrpc":"2.0","id":3,"error":{"code":-32081,"message":"usage/refresh needs a Meta-account login on this host","data":{"kind":"usageRefreshUnavailable","retryable":false}}}"#,
        ]);
        assert_eq!(outcome, Outcome::NeedsLogin);
    }

    #[test]
    fn refresh_without_usage() {
        let empty = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
        for (refresh, expected) in [
            (r#"{"id":3,"result":{"subscriptionActive":false}}"#, Some(Outcome::NoPlan)),
            (r#"{"id":3,"result":{}}"#, Some(Outcome::NoPlan)),
            (r#"{"id":3,"result":{"subscriptionActive":true}}"#, None),
        ] {
            let (outcome, _) = run(&[INIT, empty, refresh]);
            match expected {
                Some(expected) => assert_eq!(outcome, expected),
                None => assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Server, .. }))),
            }
        }
    }

    #[test]
    fn refresh_errors() {
        let empty = r#"{"jsonrpc":"2.0","id":2,"result":{}}"#;
        let (outcome, _) = run(&[INIT, empty, r#"{"id":3,"error":{"code":-32080,"message":"too soon"}}"#]);
        assert_eq!(outcome, Outcome::RateLimited { retry_after: Some(60) });
        let (outcome, _) = run(&[INIT, empty, r#"{"id":3,"error":{"code":-32082,"message":"failed"}}"#]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Server, .. })), "{outcome:?}");
    }

    #[test]
    fn handshake_failures() {
        let (outcome, sent) = run(&[]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Server, .. })), "{outcome:?}");
        assert_eq!(methods(&sent), ["initialize"]);
        let (outcome, sent) = run(&[INIT, r#"{"id":2,"result":"text"}"#]);
        assert!(matches!(outcome, Outcome::Failed(Failure { kind: FailureKind::Protocol, .. })), "{outcome:?}");
        assert_eq!(methods(&sent), ["initialize", "initialized", "usage/read"]);
    }

    #[test]
    fn locate_takes_first_path_dir_with_muse() {
        let root = TempDir::new("muse-locate");
        let (empty, first, second) = (root.path().join("a"), root.path().join("b"), root.path().join("c"));
        for dir in [&empty, &first, &second] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(first.join("muse.exe"), b"").unwrap();
        std::fs::write(second.join("muse.exe"), b"").unwrap();
        std::fs::create_dir_all(empty.join("muse.exe")).unwrap(); // フォルダは対象外
        assert_eq!(locate(&[empty.clone(), first.clone(), second]), Some(first.join("muse.exe")));
        assert_eq!(locate(&[empty]), None);
    }

    #[test]
    fn missing_binary_is_not_installed() {
        let mut source = MuseSource { locate: || None };
        assert!(matches!(source.fetch(0), Outcome::Failed(Failure { kind: FailureKind::NotInstalled, .. })));
        let mut source = MuseSource { locate: || Some("C:\\norn-no-such-dir\\muse.exe".into()) };
        assert!(matches!(source.fetch(0), Outcome::Failed(Failure { kind: FailureKind::NotInstalled, .. })));
    }
}
