//! 期限切れのトークンを Claude Code 自身に更新させる。
//!
//! Claude Code をウィンドウを出さずに起動し、stream-json の初期化だけを行って終える。プロンプトは送らない。
//! 資格情報のファイルの更新は Claude Code が行い、NORN は書き込まない。

use std::io::Write;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use super::credentials::FileStamp;
use crate::process::{CREATE_NO_WINDOW, spawn_line_reader, wait_or_kill};

/// 更新を試みる間隔の下限（秒）。
pub const ATTEMPT_INTERVAL_SECS: i64 = 10 * 60;
/// 続けて失敗したら更新を止める回数。
pub const MAX_FAILURES: u32 = 3;

/// 更新を試みてよいかの判定。値を変える操作は新しい値を返す。
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RenewGate {
    last_attempt: Option<i64>,
    failures: u32,
    /// 最後に試みたときの資格情報のファイル。これと違えば（ログインし直したなど）数え直す。
    stamp: Option<FileStamp>,
}

impl RenewGate {
    /// ファイルが `stamp` のとき、失敗の数え方に使う状態を返す（ファイルが変わっていれば数え直す）。
    fn with_stamp(&self, stamp: Option<FileStamp>) -> RenewGate {
        if self.stamp == stamp {
            self.clone()
        } else {
            RenewGate { last_attempt: self.last_attempt, failures: 0, stamp }
        }
    }

    /// 続けて失敗した回数が上限に達し、更新を止めている。
    pub fn gave_up(&self, stamp: Option<FileStamp>) -> bool {
        self.with_stamp(stamp).failures >= MAX_FAILURES
    }

    /// `now` に更新を試みてよいか。
    pub fn may_attempt(&self, now: i64, stamp: Option<FileStamp>) -> bool {
        let gate = self.with_stamp(stamp);
        if gate.failures >= MAX_FAILURES {
            return false;
        }
        match gate.last_attempt {
            Some(last) => now.saturating_sub(last) >= ATTEMPT_INTERVAL_SECS,
            None => true,
        }
    }

    /// `now` に試みた結果を記録した状態を返す。`stamp_after` は試みた後のファイル。
    pub fn record(
        &self,
        now: i64,
        stamp_before: Option<FileStamp>,
        renewed: bool,
        stamp_after: Option<FileStamp>,
    ) -> RenewGate {
        let gate = self.with_stamp(stamp_before);
        if renewed {
            RenewGate { last_attempt: Some(now), failures: 0, stamp: stamp_after }
        } else {
            // 失敗のときも試みた後のファイルを基準にする（Claude Code が中身を変えずに書き直しても、次の試みで数え直さない）。
            RenewGate { last_attempt: Some(now), failures: gate.failures + 1, stamp: stamp_after }
        }
    }
}

/// 更新を試みた結果のログの1行。`answered` は Claude Code の応答、`renewed` は新しいトークンを読めたか、
/// `gave_up` は続けて失敗した回数が上限に達したか（`renewed` のときは見ない）。
pub fn message(answered: &Result<bool, String>, renewed: bool, gave_up: bool) -> String {
    let result = match (answered, renewed) {
        (_, true) => return "claude: renewal by Claude Code: the token was renewed".to_string(),
        (Ok(true), false) => "Claude Code answered, but the token was not renewed".to_string(),
        (Ok(false), false) => "Claude Code answered with an error".to_string(),
        (Err(error), false) => error.clone(),
    };
    let next = if gave_up {
        format!("gave up after {MAX_FAILURES} failures until the credentials file changes")
    } else {
        format!("will try again in {} minutes at the earliest", ATTEMPT_INTERVAL_SECS / 60)
    };
    format!("claude: renewal by Claude Code failed: {result}; {next}")
}

/// 起動から初期化の応答までの時間切れ。
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// stdin を閉じてから終わるまでを待つ時間。
const EXIT_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_ID: &str = "norn-renew";

/// 更新のために起動するコマンド。
#[derive(Debug, Clone)]
pub struct RenewCommand {
    pub program: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl RenewCommand {
    /// PATH の `claude` を、フックと MCP のサーバーを動かさない形で起動する。
    pub fn claude() -> Self {
        Self {
            program: "claude".into(),
            args: [
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--strict-mcp-config",
                "--settings",
                r#"{"disableAllHooks":true}"#,
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            env: vec![
                ("CLAUDE_CODE_SAFE_MODE".into(), "1".into()),
                ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC".into(), "1".into()),
            ],
        }
    }
}

/// 初期化の要求の1行。
pub fn initialize_line() -> String {
    format!(r#"{{"type":"control_request","request_id":"{REQUEST_ID}","request":{{"subtype":"initialize"}}}}"#) + "\n"
}

/// 出力の1行が、初期化の要求への応答か。`Some(true)` は成功、`Some(false)` は失敗の応答、`None` は関係のない行。
pub fn initialize_answer(line: &str) -> Option<bool> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    if value.get("type")?.as_str()? != "control_response" {
        return None;
    }
    let response = value.get("response")?;
    if response.get("request_id")?.as_str()? != REQUEST_ID {
        return None;
    }
    Some(response.get("subtype").and_then(|v| v.as_str()) == Some("success"))
}

/// Claude Code を起動して初期化だけを行う。初期化の成功の応答を受けたら `Ok(true)`。
/// トークンが更新されたかは、呼び出し側が資格情報のファイルを読み直して判断する。
pub fn run(command: &RenewCommand) -> Result<bool, String> {
    let mut child = Command::new(&command.program)
        .args(&command.args)
        .envs(command.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("cannot start {}: {e}", command.program))?;

    let result = handshake(&mut child);
    // stdin を閉じると Claude Code は終わる。終わらなければ止める。
    drop(child.stdin.take());
    wait_or_kill(&mut child, EXIT_TIMEOUT);
    result
}

fn handshake(child: &mut Child) -> Result<bool, String> {
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let lines = spawn_line_reader(stdout);

    let stdin = child.stdin.as_mut().ok_or("no stdin")?;
    stdin.write_all(initialize_line().as_bytes()).map_err(|e| format!("cannot write to claude: {e}"))?;
    stdin.flush().map_err(|e| format!("cannot write to claude: {e}"))?;

    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(remaining) {
            Ok(line) => {
                if let Some(success) = initialize_answer(&line) {
                    return Ok(success);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => return Err("claude did not answer in time".into()),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("claude exited before answering".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn stamp(len: u64) -> Option<FileStamp> {
        Some(FileStamp { modified: Some(SystemTime::UNIX_EPOCH), len })
    }

    #[test]
    fn first_attempt_allowed_then_interval() {
        let gate = RenewGate::default();
        assert!(gate.may_attempt(0, stamp(1)));
        let gate = gate.record(1000, stamp(1), false, stamp(1));
        assert!(!gate.may_attempt(1000 + ATTEMPT_INTERVAL_SECS - 1, stamp(1)));
        assert!(gate.may_attempt(1000 + ATTEMPT_INTERVAL_SECS, stamp(1)));
    }

    #[test]
    fn gives_up_after_three_failures() {
        let mut gate = RenewGate::default();
        for i in 0..MAX_FAILURES {
            assert!(!gate.gave_up(stamp(1)));
            gate = gate.record(i as i64 * ATTEMPT_INTERVAL_SECS, stamp(1), false, stamp(1));
        }
        assert!(gate.gave_up(stamp(1)));
        assert!(!gate.may_attempt(100 * ATTEMPT_INTERVAL_SECS, stamp(1)));
    }

    #[test]
    fn changed_file_resets_failures() {
        let mut gate = RenewGate::default();
        for i in 0..MAX_FAILURES {
            gate = gate.record(i as i64, stamp(1), false, stamp(1));
        }
        assert!(gate.gave_up(stamp(1)));
        // ログインし直すなどでファイルが変わった。
        assert!(!gate.gave_up(stamp(2)));
        // 数え直しても、前の試みからの間隔は守る。
        assert!(!gate.may_attempt(2, stamp(2)));
        assert!(gate.may_attempt(2 + ATTEMPT_INTERVAL_SECS, stamp(2)));
    }

    #[test]
    fn success_resets_and_tracks_new_file() {
        let gate = RenewGate::default().record(0, stamp(1), false, stamp(1));
        let gate = gate.record(ATTEMPT_INTERVAL_SECS, stamp(1), true, stamp(2));
        assert!(!gate.gave_up(stamp(2)));
        assert_eq!(gate.failures, 0);
    }

    #[test]
    fn failure_with_rewritten_file_still_counts() {
        // 試みるたびにファイルが書き直される。次の試みの前のファイルは、前の試みの後のファイル。
        let mut gate = RenewGate::default();
        for i in 0..MAX_FAILURES as u64 {
            assert!(gate.may_attempt(i as i64 * ATTEMPT_INTERVAL_SECS, stamp(i + 1)));
            gate = gate.record(i as i64 * ATTEMPT_INTERVAL_SECS, stamp(i + 1), false, stamp(i + 2));
        }
        let last = stamp(MAX_FAILURES as u64 + 1);
        assert!(gate.gave_up(last));
        assert!(!gate.may_attempt(100 * ATTEMPT_INTERVAL_SECS, last));
    }

    #[test]
    fn messages() {
        let renewed = "claude: renewal by Claude Code: the token was renewed";
        assert_eq!(message(&Ok(true), true, false), renewed);
        assert_eq!(message(&Ok(true), true, true), renewed);
        assert_eq!(
            message(&Ok(true), false, false),
            "claude: renewal by Claude Code failed: Claude Code answered, but the token was not renewed; \
             will try again in 10 minutes at the earliest"
        );
        assert_eq!(
            message(&Ok(false), false, true),
            "claude: renewal by Claude Code failed: Claude Code answered with an error; \
             gave up after 3 failures until the credentials file changes"
        );
        assert_eq!(
            message(&Err("cannot start claude: not found".into()), false, false),
            "claude: renewal by Claude Code failed: cannot start claude: not found; \
             will try again in 10 minutes at the earliest"
        );
    }

    #[test]
    fn answer_detection() {
        let ok =
            r#"{"type":"control_response","response":{"subtype":"success","request_id":"norn-renew","response":{}}}"#;
        let err = r#"{"type":"control_response","response":{"subtype":"error","request_id":"norn-renew","error":"x"}}"#;
        let other = r#"{"type":"control_response","response":{"subtype":"success","request_id":"someone-else"}}"#;
        assert_eq!(initialize_answer(ok), Some(true));
        assert_eq!(initialize_answer(err), Some(false));
        assert_eq!(initialize_answer(other), None);
        assert_eq!(initialize_answer(r#"{"type":"system","subtype":"init"}"#), None);
        assert_eq!(initialize_answer("not json"), None);
    }

    #[test]
    fn initialize_line_is_one_json_line() {
        let line = initialize_line();
        assert!(line.ends_with('\n') && !line[..line.len() - 1].contains('\n'));
        let value: serde_json::Value = serde_json::from_str(line.trim_end()).unwrap();
        assert_eq!(value["request"]["subtype"], "initialize");
        assert_eq!(value["request_id"], REQUEST_ID);
    }

    #[test]
    fn missing_program_is_error() {
        let command = RenewCommand { program: "norn-no-such-program-xyz".into(), args: vec![], env: vec![] };
        assert!(run(&command).is_err());
    }
}
