//! 新しいバージョンの確認。GitHub の最新リリース（先行リリースと下書きを除く）のタグを、今のバージョンと比べる。
//!
//! 確認は別のスレッドで行い、起動時と、その後は前回の確認から24時間ごと（接続できないときとサーバーのエラーの
//! ときは1時間後）に繰り返す。結果は呼び出し側の関数に渡す（UI のスレッドでは待たない）。
//! 更新そのものはしない。案内（リリースのページ、winget のコマンド）だけを出す。

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use serde_json::Value;

use crate::http::{self, HttpError, Response};

/// リリースを置くリポジトリ。
pub const REPOSITORY: &str = "tricksterzero/NORN";
/// 最新リリースの API。
const LATEST_URL: &str = "https://api.github.com/repos/tricksterzero/NORN/releases/latest";
/// winget のパッケージの ID。
pub const WINGET_ID: &str = "tricksterzero.NORN";
/// 今のバージョン。
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// 確かめられた（新しいバージョンの有無が分かった・情報が無かった）後、次に確かめるまで。
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
/// 接続できない・サーバーのエラーの後、次に確かめるまで。
const RETRY_INTERVAL: Duration = Duration::from_secs(60 * 60);

/// タグ（例: `v1.2.0`、`1.2`）を数の並びにする。先頭の `v` は1つまで省ける。点で区切った各部分が数字だけでないもの
/// （`1.0.0-beta`、空の部分、空のタグなど）は読めない（`None`）。
pub fn parse_version(tag: &str) -> Option<Vec<u64>> {
    let digits = tag.strip_prefix('v').unwrap_or(tag);
    digits
        .split('.')
        .map(|part| if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) { part.parse().ok() } else { None })
        .collect()
}

/// `tag` が `current` より新しいか。足りない桁は 0 とみなす（`1.2` と `1.2.0` は同じ）。どちらかが読めなければ false。
pub fn is_newer(tag: &str, current: &str) -> bool {
    let (Some(latest), Some(current)) = (parse_version(tag), parse_version(current)) else {
        return false;
    };
    let length = latest.len().max(current.len());
    let digit = |version: &[u64], index: usize| version.get(index).copied().unwrap_or(0);
    (0..length).map(|index| digit(&latest, index).cmp(&digit(&current, index))).find(|order| order.is_ne())
        == Some(std::cmp::Ordering::Greater)
}

/// 新しいリリース。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// タグ（`parse_version` で読めるもの。URL に入れてよい文字だけ）。
    pub tag: String,
}

impl Release {
    /// `tag` が読めるバージョンなら作る。
    pub fn new(tag: &str) -> Option<Release> {
        parse_version(tag).map(|_| Release { tag: tag.to_string() })
    }

    /// リリースのページ。
    pub fn page_url(&self) -> String {
        format!("https://github.com/{REPOSITORY}/releases/tag/{}", self.tag)
    }
}

/// 1回の確認の結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// 新しいバージョンがある。
    Newer(Release),
    /// 今のバージョンが最新（または今のほうが新しい）。
    Current,
    /// 分からなかったが、すぐには確かめ直さない（リリースが無い・非公開・回数の制限・読めない応答）。理由を添える。
    NoInfo(String),
    /// 接続できない・サーバーのエラー。理由を添える。
    Failed(String),
}

/// 応答を結果にする。
pub fn classify(response: Result<Response, HttpError>, current: &str) -> Check {
    let response = match response {
        Ok(response) => response,
        Err(HttpError(message)) => return Check::Failed(message),
    };
    match response.status {
        200 => {
            let tag = serde_json::from_slice::<Value>(&response.body)
                .ok()
                .and_then(|value| value.get("tag_name").and_then(Value::as_str).map(str::to_string));
            match tag.as_deref().and_then(Release::new) {
                Some(release) if is_newer(&release.tag, current) => Check::Newer(release),
                Some(_) => Check::Current,
                None => Check::NoInfo(format!("unreadable tag: {tag:?}")),
            }
        }
        500..=599 => Check::Failed(format!("HTTP {}", response.status)),
        status => Check::NoInfo(format!("HTTP {status}")),
    }
}

/// 次に確かめるまでの時間。
pub fn next_delay(check: &Check) -> Duration {
    match check {
        Check::Failed(_) => RETRY_INTERVAL,
        _ => CHECK_INTERVAL,
    }
}

/// ログに書く文。
pub fn describe(check: &Check) -> String {
    match check {
        Check::Newer(release) => format!("update: {} is available (now {CURRENT})", release.tag),
        Check::Current => format!("update: {CURRENT} is the latest"),
        Check::NoInfo(reason) => format!("update: no information ({reason})"),
        Check::Failed(reason) => format!("update: check failed; retrying in an hour ({reason})"),
    }
}

/// 最新リリースを確かめる先。
pub trait LatestSource: Send {
    fn check(&mut self) -> Check;
}

/// 確認の先を作る（確認を on にするたびに作る）。
pub type NewSource = Box<dyn Fn() -> Box<dyn LatestSource>>;

/// GitHub の API に問い合わせる（認証なし）。
pub struct GitHub;

impl LatestSource for GitHub {
    fn check(&mut self) -> Check {
        let agent = format!("NORN/{CURRENT}");
        classify(http::get(LATEST_URL, &agent, &[("Accept", "application/vnd.github+json")]), CURRENT)
    }
}

/// 模擬の最新リリース（問い合わせない）。
pub struct MockLatest {
    pub tag: String,
}

impl LatestSource for MockLatest {
    fn check(&mut self) -> Check {
        match Release::new(&self.tag) {
            Some(release) if is_newer(&release.tag, CURRENT) => Check::Newer(release),
            Some(_) => Check::Current,
            None => Check::NoInfo(format!("unreadable mock tag: {:?}", self.tag)),
        }
    }
}

/// 確認のスレッド。捨てると、待っている間なら止まる（確かめている途中なら、終わってから止まる）。
pub struct Checker {
    // 捨てると、スレッドの待ちが切れて止まる。
    _stop: mpsc::Sender<()>,
}

impl Checker {
    /// すぐに1回確かめ、その後は `next_delay` ごとに確かめる。結果ごとに `on_result` を（確認のスレッドで）呼ぶ。
    pub fn start(mut source: Box<dyn LatestSource>, on_result: Box<dyn Fn(Check) + Send>) -> Checker {
        let (stop, stopped) = mpsc::channel::<()>();
        thread::spawn(move || {
            loop {
                let check = source.check();
                let delay = next_delay(&check);
                on_result(check);
                match stopped.recv_timeout(delay) {
                    Err(RecvTimeoutError::Timeout) => continue,
                    _ => break,
                }
            }
        });
        Checker { _stop: stop }
    }
}

/// どこから入れた NORN か。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Install {
    /// zip を展開して使っている。
    Zip,
    /// winget で入れた（exe が `WinGet\Packages\` の下にある）。
    Winget,
}

/// exe の場所から、どこから入れたかを決める（大文字と小文字、`\` と `/` を区別しない）。
pub fn install_of(exe: &Path) -> Install {
    let path = exe.to_string_lossy().to_lowercase().replace('/', "\\");
    if path.contains("\\winget\\packages\\") { Install::Winget } else { Install::Zip }
}

/// winget で更新するコマンド。
pub fn winget_command() -> String {
    format!("winget upgrade --id {WINGET_ID}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::test_server::FakeServer;
    use std::sync::{Arc, Mutex};

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some(vec![1, 2, 3]));
        assert_eq!(parse_version("0.1.0"), Some(vec![0, 1, 0]));
        assert_eq!(parse_version("v10"), Some(vec![10]));
        for bad in ["", "v", "vv1", "1..2", "1.2.", ".1", "1.0.0-beta", "v1.2 ", "x1", "1.-2", "１.0", "+1"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        assert_eq!(parse_version("99999999999999999999"), None, "too large");
    }

    #[test]
    fn newer_comparison() {
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("0.1.1", "0.1.0"));
        assert!(is_newer("v1", "0.9.9"));
        assert!(is_newer("v0.10.0", "0.9.0"), "parts are numbers, not text");
        assert!(is_newer("0.1.0.1", "0.1.0"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("0.1", "0.1.0"), "missing parts are 0");
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("v9.0.0-beta", "0.1.0"), "an unreadable tag is not newer");
        assert!(!is_newer("v9.0.0", "garbage"));
    }

    fn ok(body: &str) -> Result<Response, HttpError> {
        Ok(Response { status: 200, retry_after: None, body: body.as_bytes().to_vec() })
    }

    fn status(code: u16) -> Result<Response, HttpError> {
        Ok(Response { status: code, retry_after: None, body: b"{\"message\":\"x\"}".to_vec() })
    }

    #[test]
    fn classifies_responses() {
        let release = Release { tag: "v0.2.0".into() };
        assert_eq!(classify(ok(r#"{"tag_name":"v0.2.0","draft":false}"#), "0.1.0"), Check::Newer(release.clone()));
        assert_eq!(classify(ok(r#"{"tag_name":"v0.1.0"}"#), "0.1.0"), Check::Current);
        assert!(matches!(classify(ok(r#"{"tag_name":"v0.2.0-rc"}"#), "0.1.0"), Check::NoInfo(_)));
        assert!(matches!(classify(ok(r#"{"tag_name":"v0.2.0/../x"}"#), "0.1.0"), Check::NoInfo(_)));
        assert!(matches!(classify(ok(r#"{"name":"v0.2.0"}"#), "0.1.0"), Check::NoInfo(_)));
        assert!(matches!(classify(ok("<html>"), "0.1.0"), Check::NoInfo(_)));
        for code in [404, 403, 429, 301] {
            assert_eq!(classify(status(code), "0.1.0"), Check::NoInfo(format!("HTTP {code}")));
        }
        assert_eq!(classify(status(502), "0.1.0"), Check::Failed("HTTP 502".into()));
        assert_eq!(classify(Err(HttpError("timeout".into())), "0.1.0"), Check::Failed("timeout".into()));
        assert_eq!(release.page_url(), "https://github.com/tricksterzero/NORN/releases/tag/v0.2.0");
    }

    #[test]
    fn delays() {
        assert_eq!(next_delay(&Check::Failed("x".into())), Duration::from_secs(3600));
        for check in [Check::Current, Check::NoInfo("x".into()), Check::Newer(Release { tag: "v9".into() })] {
            assert_eq!(next_delay(&check), Duration::from_secs(86_400));
        }
    }

    #[test]
    fn mock_latest() {
        assert_eq!(MockLatest { tag: "v99.0.0".into() }.check(), Check::Newer(Release { tag: "v99.0.0".into() }));
        assert_eq!(MockLatest { tag: CURRENT.into() }.check(), Check::Current);
        assert!(matches!(MockLatest { tag: "x".into() }.check(), Check::NoInfo(_)));
    }

    #[test]
    fn github_request_has_agent_and_accept() {
        let server = FakeServer::start(
            "/repos/x/releases/latest",
            "HTTP/1.1 200 OK\r\nContent-Length: 23\r\nConnection: close\r\n\r\n{\"tag_name\":\"v999.0.0\"}",
        );
        let response = http::get(&server.url, &format!("NORN/{CURRENT}"), &[("Accept", "application/vnd.github+json")]);
        assert_eq!(classify(response, CURRENT), Check::Newer(Release { tag: "v999.0.0".into() }));
        let head = server.request_head();
        assert!(head.contains(&format!("User-Agent: NORN/{CURRENT}\r\n")), "{head}");
        assert!(head.contains("Accept: application/vnd.github+json\r\n"), "{head}");
    }

    /// 呼ばれた回数を数える確認の先。
    struct Counting(Arc<Mutex<u32>>);

    impl LatestSource for Counting {
        fn check(&mut self) -> Check {
            *self.0.lock().unwrap() += 1;
            Check::Current
        }
    }

    #[test]
    fn checker_checks_at_once_and_stops_when_dropped() {
        let count = Arc::new(Mutex::new(0));
        let (results, received) = mpsc::channel();
        let checker = Checker::start(
            Box::new(Counting(Arc::clone(&count))),
            Box::new(move |check| {
                let _ = results.send(check);
            }),
        );
        assert_eq!(received.recv_timeout(Duration::from_secs(5)), Ok(Check::Current));
        drop(checker);
        // 止まったスレッドは結果の送り先を捨てる。
        assert_eq!(received.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected));
        assert_eq!(*count.lock().unwrap(), 1);
    }

    #[test]
    fn install_kinds() {
        let winget = r"C:\Users\a\AppData\Local\Microsoft\WinGet\Packages\tricksterzero.NORN_Microsoft.Winget.Source_8wekyb3d8bbwe\NORN.exe";
        assert_eq!(install_of(Path::new(winget)), Install::Winget);
        assert_eq!(install_of(Path::new(&winget.to_uppercase().replace('\\', "/"))), Install::Winget);
        assert_eq!(install_of(Path::new(r"C:\Tools\NORN\NORN.exe")), Install::Zip);
        assert_eq!(install_of(Path::new(r"C:\WinGet\NORN.exe")), Install::Zip);
        assert_eq!(winget_command(), "winget upgrade --id tricksterzero.NORN");
    }
}
