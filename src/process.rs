//! 窓なしで起動した子プロセスとの、1行ずつのやり取り。

use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// コンソールの窓を作らずに起動する（`CreateProcess` の `CREATE_NO_WINDOW`）。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `output` を1行ずつ読むスレッドを始める。出力が閉じると受け取り側は切断を受ける。
pub fn spawn_line_reader(output: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (sender, lines) = mpsc::channel();
    // このスレッドは、子プロセスが終わって出力が閉じるか、受け取り側が捨てられると終わる。
    std::thread::spawn(move || {
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    lines
}

/// 子プロセスが終わるのを `timeout` まで待ち、終わらなければ止める。
pub fn wait_or_kill(child: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(_) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
