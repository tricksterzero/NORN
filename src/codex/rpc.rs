//! `codex app-server --stdio` との JSON-RPC（1行に1つの JSON）のやり取り。

use std::io::Write;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

#[derive(Debug, Clone, PartialEq)]
pub enum RpcError {
    /// 書き込めない・相手が出力を閉じた（プロセスが終わった）。
    Closed(String),
    /// 時間内に応答が無い。
    Timeout(String),
    /// 相手がエラーを返した。
    Remote { code: Option<i64>, message: String },
}

/// 1つの app-server とのやり取り。要求は1つずつ送り、応答を待ってから次を送る。
pub struct Session<W: Write> {
    writer: W,
    lines: mpsc::Receiver<String>,
    next_id: i64,
    timeout: Duration,
}

impl<W: Write> Session<W> {
    /// `writer` は相手の stdin、`lines` は相手の stdout の各行。
    pub fn new(writer: W, lines: mpsc::Receiver<String>, timeout: Duration) -> Self {
        Self { writer, lines, next_id: 1, timeout }
    }

    fn send(&mut self, message: &Value) -> Result<(), RpcError> {
        let mut line = message.to_string();
        line.push('\n');
        self.writer
            .write_all(line.as_bytes())
            .and_then(|_| self.writer.flush())
            .map_err(|e| RpcError::Closed(format!("cannot write to codex: {e}")))
    }

    /// 要求を送り、同じ ID の応答の `result` を返す。関係のない通知・要求・応答は読み飛ばす。
    pub fn request(&mut self, method: &str, params: Value) -> Result<Value, RpcError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({ "id": id, "method": method, "params": params }))?;

        let deadline = Instant::now() + self.timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let line = match self.lines.recv_timeout(remaining) {
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    return Err(RpcError::Timeout(format!("no answer to {method}")));
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err(RpcError::Closed(format!("codex exited during {method}")));
                }
            };
            let Ok(message) = serde_json::from_str::<Value>(&line) else { continue };
            // 相手からの要求（method と id がある）と通知（method だけ）は読み飛ばす。
            if message.get("method").is_some() || message.get("id").and_then(Value::as_i64) != Some(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(RpcError::Remote {
                    code: error.get("code").and_then(Value::as_i64),
                    message: error
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("codex returned an error")
                        .to_string(),
                });
            }
            return Ok(message.get("result").cloned().unwrap_or(Value::Null));
        }
    }

    /// 通知（応答の無いメッセージ）を送る。
    pub fn notify(&mut self, method: &str) -> Result<(), RpcError> {
        self.send(&json!({ "method": method }))
    }

    /// 書き込みの口を返す（閉じると相手は終わる）。
    pub fn into_writer(self) -> W {
        self.writer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(lines: &[&str]) -> Session<Vec<u8>> {
        let (sender, receiver) = mpsc::channel();
        for line in lines {
            sender.send(line.to_string()).unwrap();
        }
        // 送り手を捨てると、行を読み終えた後は相手が閉じた扱いになる。
        Session::new(Vec::new(), receiver, Duration::from_secs(5))
    }

    fn written(session: Session<Vec<u8>>) -> Vec<Value> {
        String::from_utf8(session.into_writer())
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn skips_unrelated_messages() {
        let mut s = session(&[
            "not json",
            r#"{"method":"account/updated","params":{}}"#,
            r#"{"id":99,"method":"item/fileChange/requestApproval","params":{}}"#,
            r#"{"id":7,"result":{"wrong":true}}"#,
            r#"{"id":1,"result":{"ok":true}}"#,
        ]);
        assert_eq!(s.request("initialize", json!({"x": 1})).unwrap(), json!({"ok": true}));
        let sent = written(s);
        assert_eq!(sent, vec![json!({"id": 1, "method": "initialize", "params": {"x": 1}})]);
    }

    #[test]
    fn ids_increase_and_notifications_have_no_id() {
        let mut s = session(&[r#"{"id":1,"result":{}}"#, r#"{"id":2,"result":null}"#]);
        s.request("a", json!({})).unwrap();
        s.notify("initialized").unwrap();
        assert_eq!(s.request("b", json!({})).unwrap(), Value::Null);
        let sent = written(s);
        assert_eq!(sent[1], json!({"method": "initialized"}));
        assert_eq!(sent[2]["id"], 2);
    }

    #[test]
    fn remote_error() {
        let mut s = session(&[r#"{"id":1,"error":{"code":-32600,"message":"bad"}}"#]);
        assert_eq!(s.request("a", json!({})), Err(RpcError::Remote { code: Some(-32600), message: "bad".into() }));
    }

    #[test]
    fn closed_and_timeout() {
        let mut s = session(&[]);
        assert!(matches!(s.request("a", json!({})), Err(RpcError::Closed(_))));

        let (_sender, receiver) = mpsc::channel::<String>();
        let mut s = Session::new(Vec::new(), receiver, Duration::from_millis(50));
        assert!(matches!(s.request("a", json!({})), Err(RpcError::Timeout(_))));
    }
}
