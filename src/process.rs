//! ウィンドウを出さずに起動した子プロセスとの、1行ずつのやり取り。

use std::io::{BufRead, BufReader, Read};
use std::process::Child;
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// コンソールのウィンドウを作らずに起動する（`CreateProcess` の `CREATE_NO_WINDOW`）。
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// `output` を1行ずつ読むスレッドを始める。出力が閉じると受け取り側は切断を受ける。
/// 受け取り側を捨てた後も、出力が閉じるまで読み捨て続ける（読み手がいなくなって子プロセスの
/// 書き込みが失敗し、終わりの処理（資格情報の保存など）の途中で止まらないように）。
pub fn spawn_line_reader(output: impl Read + Send + 'static) -> mpsc::Receiver<String> {
    let (sender, lines) = mpsc::channel();
    // このスレッドは、子プロセスが終わって出力が閉じると終わる。
    std::thread::spawn(move || {
        let mut receiver_alive = true;
        for line in BufReader::new(output).lines() {
            let Ok(line) = line else { break };
            if receiver_alive && sender.send(line).is_err() {
                receiver_alive = false;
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn keeps_draining_after_receiver_is_dropped() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let lines = spawn_line_reader(reader);
        drop(lines);
        // パイプの容量より多く書く。読み捨てていなければ書き込みが止まる。
        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let line = [b'x'; 1023];
            for _ in 0..4096 {
                writer.write_all(&line).unwrap();
                writer.write_all(b"\n").unwrap();
            }
            drop(writer);
            done.send(()).unwrap();
        });
        assert!(finished.recv_timeout(Duration::from_secs(10)).is_ok());
    }

    #[test]
    fn delivers_lines_then_disconnects() {
        let (reader, mut writer) = std::io::pipe().unwrap();
        let lines = spawn_line_reader(reader);
        writer.write_all(b"one\ntwo\n").unwrap();
        drop(writer);
        assert_eq!(lines.recv_timeout(Duration::from_secs(5)).unwrap(), "one");
        assert_eq!(lines.recv_timeout(Duration::from_secs(5)).unwrap(), "two");
        assert!(matches!(lines.recv_timeout(Duration::from_secs(5)), Err(mpsc::RecvTimeoutError::Disconnected)));
    }
}
