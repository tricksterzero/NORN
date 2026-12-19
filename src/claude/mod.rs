//! Claude の使用量の取得（`GET /api/oauth/usage` の読み取りだけ）。

pub mod api;
pub mod credentials;
pub mod renew;

use std::path::PathBuf;

use credentials::{Credentials, ReadResult};
use renew::RenewGate;

use crate::http;
use crate::poller::Source;
use crate::state::{Failure, FailureKind, Outcome};

/// 送る User-Agent。
pub fn default_user_agent() -> String {
    format!("NORN/{}", env!("CARGO_PKG_VERSION"))
}

/// Claude Code に更新させる処理。成功の応答を受けたら `Ok(true)`。
pub type Renewer = Box<dyn FnMut() -> Result<bool, String> + Send>;

pub struct ClaudeSource {
    credentials_path: PathBuf,
    url: String,
    user_agent: String,
    renewer: Renewer,
    gate: RenewGate,
}

impl ClaudeSource {
    pub fn new(credentials_path: PathBuf, url: String, user_agent: String, renewer: Renewer) -> Self {
        Self { credentials_path, url, user_agent, renewer, gate: RenewGate::default() }
    }

    /// 既定の資格情報のファイル・URL・User-Agent と、PATH の `claude` での更新。
    /// `USERPROFILE` が無ければ `None`。
    pub fn system() -> Option<Self> {
        let command = renew::RenewCommand::claude();
        Some(Self::new(
            credentials::default_path()?,
            api::USAGE_URL.into(),
            default_user_agent(),
            Box::new(move || renew::run(&command)),
        ))
    }

    fn read_credentials(&self) -> ReadResult {
        credentials::read(&self.credentials_path)
    }

    /// 更新を試みてよければ Claude Code に更新させ、更新された資格情報を返す。
    /// `old` は今のトークン（更新されたかを、トークンが変わったかでも見分ける）。
    fn try_renew(&mut self, now: i64, old: Option<&Credentials>) -> Option<Credentials> {
        let stamp_before = credentials::stamp(&self.credentials_path);
        if !self.gate.may_attempt(now, stamp_before) {
            return None;
        }
        let answered = (self.renewer)();
        let renewed = match (&answered, self.read_credentials()) {
            (Ok(true), ReadResult::Found(new)) if !new.is_expired(now) && Some(&new.token) != old.map(|o| &o.token) => {
                Some(new)
            }
            _ => None,
        };
        let stamp_after = credentials::stamp(&self.credentials_path);
        self.gate = self.gate.record(now, stamp_before, renewed.is_some(), stamp_after);
        let gave_up = self.gate.gave_up(stamp_after);
        crate::log::line(&renew::message(&answered, renewed.is_some(), gave_up));
        renewed
    }

    /// 更新できなかったときの結果（上限に達していれば要ログイン、まだ試せるなら期限切れ）。
    fn not_renewed(&self) -> Outcome {
        if self.gate.gave_up(credentials::stamp(&self.credentials_path)) {
            Outcome::NeedsLogin
        } else {
            Outcome::Expired
        }
    }

    fn request(&self, creds: &Credentials) -> Result<http::Response, Outcome> {
        let authorization = creds.token.bearer();
        let headers = [("Authorization", authorization.as_str()), api::BETA_HEADER];
        http::get(&self.url, &self.user_agent, &headers)
            .map_err(|e| Outcome::Failed(Failure::new(FailureKind::Network, e.0)))
    }
}

/// 401 以外の応答を結果にする。
fn outcome_of(response: &http::Response) -> Outcome {
    match response.status {
        200 => match api::parse_usage(&response.body) {
            Some(usage) => Outcome::Fetched(usage),
            None => Outcome::Failed(Failure::new(FailureKind::Protocol, "the usage response is not a JSON object")),
        },
        429 => Outcome::RateLimited { retry_after: api::parse_retry_after(response.retry_after.as_deref()) },
        status => Outcome::Failed(Failure::new(FailureKind::Server, format!("HTTP {status}"))),
    }
}

impl Source for ClaudeSource {
    fn fetch(&mut self, now: i64) -> Outcome {
        let mut creds = match self.read_credentials() {
            ReadResult::Found(creds) => creds,
            ReadResult::Missing => return Outcome::NeedsLogin,
            ReadResult::Invalid(detail) => return Outcome::Failed(Failure::new(FailureKind::Protocol, detail)),
        };
        // 期限を過ぎていたら問い合わせを送らない。
        if creds.is_expired(now) {
            match self.try_renew(now, Some(&creds)) {
                Some(renewed) => creds = renewed,
                None => return self.not_renewed(),
            }
        }
        let response = match self.request(&creds) {
            Ok(response) => response,
            Err(outcome) => return outcome,
        };
        if response.status != 401 {
            return outcome_of(&response);
        }
        // 期限の前でもトークンが無効になっていた。更新できたら1回だけ送り直す。
        let Some(renewed) = self.try_renew(now, Some(&creds)) else {
            return self.not_renewed();
        };
        match self.request(&renewed) {
            Ok(response) if response.status == 401 => self.not_renewed(),
            Ok(response) => outcome_of(&response),
            Err(outcome) => outcome,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::test_server::FakeServer;
    use crate::test_dir::TempDir;
    use crate::usage::Window;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    const NOW: i64 = 2_000_000_000;

    fn write_credentials(path: &Path, token: &str, expires_at: i64) {
        let json = format!(r#"{{"claudeAiOauth":{{"accessToken":"{token}","expiresAt":{}}}}}"#, expires_at * 1000);
        std::fs::write(path, json).unwrap();
    }

    /// 呼ばれた回数を数え、呼ばれたら `write` を実行する偽の更新。
    fn fake_renewer(
        calls: Arc<Mutex<u32>>,
        write: impl Fn() + Send + 'static,
        answer: Result<bool, String>,
    ) -> Renewer {
        Box::new(move || {
            *calls.lock().unwrap() += 1;
            write();
            answer.clone()
        })
    }

    fn source(dir: &TempDir, url: &str, renewer: Renewer) -> ClaudeSource {
        ClaudeSource::new(dir.path().join(".credentials.json"), url.into(), "NORN-test/1".into(), renewer)
    }

    fn no_renew() -> Renewer {
        Box::new(|| panic!("renewal must not be attempted"))
    }

    const OK_BODY: &str = "HTTP/1.1 200 OK\r\nContent-Length: 49\r\nConnection: close\r\n\r\n{\"five_hour\":{\"utilization\":12,\"resets_at\":null}}";

    #[test]
    fn fetches_with_headers() {
        let dir = TempDir::new("claude-ok");
        write_credentials(&dir.path().join(".credentials.json"), "tok-a", NOW + 3600);
        let server = FakeServer::start("/api/oauth/usage", OK_BODY);
        let mut src = source(&dir, &server.url, no_renew());
        assert_eq!(
            src.fetch(NOW),
            Outcome::Fetched(crate::usage::Usage {
                five_hour: Some(Window { percent: 12.0, resets_at: None }),
                ..Default::default()
            })
        );
        let head = server.request_head();
        assert!(head.contains("Authorization: Bearer tok-a\r\n"), "{head}");
        assert!(head.contains("anthropic-beta: oauth-2025-04-20\r\n"), "{head}");
        assert!(head.contains("User-Agent: NORN-test/1\r\n"), "{head}");
    }

    #[test]
    fn missing_credentials_need_login_without_request() {
        let dir = TempDir::new("claude-missing");
        // 送る先は使われない（接続すれば失敗する）。
        let mut src = source(&dir, "http://127.0.0.1:1/", no_renew());
        assert_eq!(src.fetch(NOW), Outcome::NeedsLogin);
    }

    #[test]
    fn expired_token_is_not_sent_and_renewal_is_rate_limited() {
        let dir = TempDir::new("claude-expired");
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, "tok-old", NOW - 1);
        let calls = Arc::new(Mutex::new(0));
        // 更新は応答するが、ファイルは変わらない（更新に失敗した）。
        let mut src = source(&dir, "http://127.0.0.1:1/", fake_renewer(calls.clone(), || {}, Ok(true)));
        assert_eq!(src.fetch(NOW), Outcome::Expired);
        assert_eq!(*calls.lock().unwrap(), 1);
        // 10分たつまでは試みない。
        assert_eq!(src.fetch(NOW + 60), Outcome::Expired);
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(src.fetch(NOW + renew::ATTEMPT_INTERVAL_SECS), Outcome::Expired);
        assert_eq!(src.fetch(NOW + 2 * renew::ATTEMPT_INTERVAL_SECS), Outcome::NeedsLogin);
        assert_eq!(*calls.lock().unwrap(), 3);
        // 上限に達したら、それ以上試みない。
        assert_eq!(src.fetch(NOW + 10 * renew::ATTEMPT_INTERVAL_SECS), Outcome::NeedsLogin);
        assert_eq!(*calls.lock().unwrap(), 3);
    }

    #[test]
    fn rewritten_file_without_new_token_still_gives_up() {
        let dir = TempDir::new("claude-rewritten");
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, "tok-old", NOW - 1);
        let calls = Arc::new(Mutex::new(0));
        // 更新に失敗するたびに、同じトークンのままファイルが書き直される（大きさも変わる）。
        let write_path = path.clone();
        let rewrites = Mutex::new(0usize);
        let rewrite = move || {
            let mut count = rewrites.lock().unwrap();
            *count += 1;
            let json = format!(
                r#"{{"claudeAiOauth":{{"accessToken":"tok-old","expiresAt":{}}},"pad":"{}"}}"#,
                (NOW - 1) * 1000,
                "x".repeat(*count)
            );
            std::fs::write(&write_path, json).unwrap();
        };
        let mut src = source(&dir, "http://127.0.0.1:1/", fake_renewer(calls.clone(), rewrite, Ok(true)));
        assert_eq!(src.fetch(NOW), Outcome::Expired);
        assert_eq!(src.fetch(NOW + renew::ATTEMPT_INTERVAL_SECS), Outcome::Expired);
        assert_eq!(src.fetch(NOW + 2 * renew::ATTEMPT_INTERVAL_SECS), Outcome::NeedsLogin);
        assert_eq!(src.fetch(NOW + 10 * renew::ATTEMPT_INTERVAL_SECS), Outcome::NeedsLogin);
        assert_eq!(*calls.lock().unwrap(), 3);
    }

    #[test]
    fn renewed_token_is_used() {
        let dir = TempDir::new("claude-renewed");
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, "tok-old", NOW - 1);
        let server = FakeServer::start("/", OK_BODY);
        let calls = Arc::new(Mutex::new(0));
        let write_path = path.clone();
        let renewer =
            fake_renewer(calls.clone(), move || write_credentials(&write_path, "tok-new", NOW + 8 * 3600), Ok(true));
        let mut src = source(&dir, &server.url, renewer);
        assert!(matches!(src.fetch(NOW), Outcome::Fetched(_)));
        assert_eq!(*calls.lock().unwrap(), 1);
        assert!(server.request_head().contains("Authorization: Bearer tok-new\r\n"));
    }

    #[test]
    fn unauthorized_renews_and_retries_once() {
        let dir = TempDir::new("claude-401");
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, "tok-old", NOW + 3600);
        let server = FakeServer::start_sequence(
            "/",
            vec!["HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", OK_BODY],
        );
        let calls = Arc::new(Mutex::new(0));
        let write_path = path.clone();
        let renewer =
            fake_renewer(calls.clone(), move || write_credentials(&write_path, "tok-new", NOW + 8 * 3600), Ok(true));
        let mut src = source(&dir, &server.url, renewer);
        assert!(matches!(src.fetch(NOW), Outcome::Fetched(_)));
        let heads = server.request_heads();
        assert!(heads[0].contains("Bearer tok-old\r\n"));
        assert!(heads[1].contains("Bearer tok-new\r\n"));
    }

    #[test]
    fn unauthorized_without_new_token_is_expired() {
        let dir = TempDir::new("claude-401-same");
        let path = dir.path().join(".credentials.json");
        write_credentials(&path, "tok-old", NOW + 3600);
        let server =
            FakeServer::start("/", "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let calls = Arc::new(Mutex::new(0));
        let mut src = source(&dir, &server.url, fake_renewer(calls.clone(), || {}, Ok(true)));
        assert_eq!(src.fetch(NOW), Outcome::Expired);
        assert_eq!(*calls.lock().unwrap(), 1);
        server.request_heads();
    }

    #[test]
    fn rate_limited_and_server_errors() {
        let dir = TempDir::new("claude-429");
        write_credentials(&dir.path().join(".credentials.json"), "tok-a", NOW + 3600);
        let server = FakeServer::start_sequence(
            "/",
            vec![
                "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 900\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\n<html>",
            ],
        );
        let mut src = source(&dir, &server.url, no_renew());
        assert_eq!(src.fetch(NOW), Outcome::RateLimited { retry_after: Some(900) });
        assert_eq!(src.fetch(NOW), Outcome::RateLimited { retry_after: None });
        assert!(matches!(src.fetch(NOW), Outcome::Failed(Failure { kind: FailureKind::Server, .. })));
        assert!(matches!(src.fetch(NOW), Outcome::Failed(Failure { kind: FailureKind::Protocol, .. })));
        server.request_heads();
    }

    #[test]
    fn connection_failure_is_network_error() {
        let dir = TempDir::new("claude-net");
        write_credentials(&dir.path().join(".credentials.json"), "tok-a", NOW + 3600);
        // 待ち受けていないポートへ送る。
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        drop(listener);
        let mut src = source(&dir, &url, no_renew());
        assert!(matches!(src.fetch(NOW), Outcome::Failed(Failure { kind: FailureKind::Network, .. })));
    }
}
