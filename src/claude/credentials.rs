//! Claude Code の資格情報のファイル（`~/.claude/.credentials.json`）の読み取り。書き込みはしない。

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// アクセストークン。表示・ログに出さないよう、`Debug` では伏せる。
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    /// `Authorization` ヘッダーに入れる値。
    pub fn bearer(&self) -> String {
        format!("Bearer {}", self.0)
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Credentials {
    pub token: AccessToken,
    /// トークンの期限（UNIX 時間のミリ秒）。
    pub expires_at_ms: i64,
}

impl Credentials {
    /// `now`（UNIX 時間の秒）の時点で期限を過ぎている。
    pub fn is_expired(&self, now: i64) -> bool {
        now.saturating_mul(1000) >= self.expires_at_ms
    }
}

/// 読み取りの結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadResult {
    Found(Credentials),
    /// ファイルが無い（Claude Code にログインしていない）。
    Missing,
    /// ファイルはあるが読めない・形が違う。
    Invalid(String),
}

/// ファイルが書き換わったかを見分けるための値（更新日時と大きさ）。中身は含まない。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub modified: Option<SystemTime>,
    pub len: u64,
}

/// 既定のファイルの場所。`USERPROFILE` が無ければ `None`。
pub fn default_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")?;
    Some(PathBuf::from(home).join(".claude").join(".credentials.json"))
}

pub fn read(path: &Path) -> ReadResult {
    match std::fs::read(path) {
        Ok(bytes) => parse(&bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => ReadResult::Missing,
        Err(e) => ReadResult::Invalid(format!("cannot read the credentials file: {}", e.kind())),
    }
}

pub fn stamp(path: &Path) -> Option<FileStamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(FileStamp { modified: metadata.modified().ok(), len: metadata.len() })
}

/// ファイルの中身を読む。エラーの文言にファイルの中身を入れない。
pub fn parse(bytes: &[u8]) -> ReadResult {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return ReadResult::Invalid("the credentials file is not JSON".into());
    };
    let Some(oauth) = value.get("claudeAiOauth") else {
        return ReadResult::Missing;
    };
    let token = oauth.get("accessToken").and_then(|v| v.as_str()).filter(|t| !t.is_empty());
    let expires_at_ms = oauth.get("expiresAt").and_then(|v| v.as_i64());
    match (token, expires_at_ms) {
        (Some(token), Some(expires_at_ms)) => {
            ReadResult::Found(Credentials { token: AccessToken(token.to_string()), expires_at_ms })
        }
        _ => ReadResult::Invalid("claudeAiOauth.accessToken or expiresAt is missing".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_token_and_expiry() {
        let json = br#"{"claudeAiOauth":{"accessToken":"tok-example","refreshToken":"r","expiresAt":1700000000000,"scopes":[]},"other":{}}"#;
        let ReadResult::Found(creds) = parse(json) else { panic!("not found") };
        assert_eq!(creds.token.bearer(), "Bearer tok-example");
        assert_eq!(creds.expires_at_ms, 1_700_000_000_000);
    }

    #[test]
    fn debug_hides_token() {
        let json = br#"{"claudeAiOauth":{"accessToken":"tok-secret-value","expiresAt":1}}"#;
        let result = parse(json);
        let shown = format!("{result:?}");
        assert!(!shown.contains("tok-secret-value"), "{shown}");
    }

    #[test]
    fn expiry_boundary() {
        let creds = Credentials { token: AccessToken("t".into()), expires_at_ms: 1_000_500 };
        assert!(!creds.is_expired(1000));
        assert!(creds.is_expired(1001));
        let exact = Credentials { token: AccessToken("t".into()), expires_at_ms: 1_000_000 };
        assert!(exact.is_expired(1000));
    }

    #[test]
    fn missing_and_invalid() {
        assert_eq!(parse(br#"{"mcpOAuth":{}}"#), ReadResult::Missing);
        assert!(matches!(parse(b"not json"), ReadResult::Invalid(_)));
        assert!(matches!(parse(br#"{"claudeAiOauth":{"accessToken":"","expiresAt":1}}"#), ReadResult::Invalid(_)));
        assert!(matches!(parse(br#"{"claudeAiOauth":{"accessToken":"t"}}"#), ReadResult::Invalid(_)));
        assert!(matches!(parse(br#"{"claudeAiOauth":{"accessToken":"t","expiresAt":"1"}}"#), ReadResult::Invalid(_)));
    }

    #[test]
    fn read_missing_file() {
        let path = std::env::temp_dir().join("norn-test-no-such-credentials.json");
        assert_eq!(read(&path), ReadResult::Missing);
    }
}
