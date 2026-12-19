//! 常駐の記録。行の頭に日付と時刻を付けて、標準出力と設定フォルダの `norn.log` に書く。
//!
//! `norn.log` に足すと上限を超えるときは、先に `norn.log.old` へ名前を変える（前の `.old` は消える）。
//! ログに書けなくても常駐は続ける（書けなかったことは、標準出力にだけ書く）。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::time;

/// 設定フォルダの中のログの名前。
pub const FILE_NAME: &str = "norn.log";
/// ログの大きさの上限（バイト）。
pub const LIMIT_BYTES: u64 = 1024 * 1024;

/// 書き込み先のログ（`start` の前と、設定フォルダが決まらないときは `None`）。
static FILE: Mutex<Option<LogFile>> = Mutex::new(None);

/// 大きさが `size` のログに `adding` バイトを足す前に、名前を変えて新しいログにするか。
/// 空のログには、上限を超える1行でも足す（名前を変えても空のログが `.old` になるだけなので）。
pub fn needs_rotation(size: u64, adding: u64, limit: u64) -> bool {
    size > 0 && size.saturating_add(adding) > limit
}

/// 1つのログのファイル。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFile {
    path: PathBuf,
    limit: u64,
}

impl LogFile {
    /// `dir` の `norn.log` に、上限 `limit` バイト（1 以上）で書く。
    pub fn new(dir: &Path, limit: u64) -> LogFile {
        assert!(limit > 0, "the log limit must be positive");
        LogFile { path: dir.join(FILE_NAME), limit }
    }

    fn old_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_os_string();
        name.push(".old");
        PathBuf::from(name)
    }

    /// `line`（改行なし）を1行足す。フォルダが無ければ作る。
    pub fn append(&self, line: &str) -> io::Result<()> {
        let record = format!("{line}\n");
        let size = match fs::metadata(&self.path) {
            Ok(metadata) => metadata.len(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => 0,
            Err(error) => return Err(error),
        };
        if needs_rotation(size, record.len() as u64, self.limit) {
            fs::rename(&self.path, self.old_path())?;
        }
        if let Some(dir) = self.path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            fs::create_dir_all(dir)?;
        }
        OpenOptions::new().create(true).append(true).open(&self.path)?.write_all(record.as_bytes())
    }
}

/// これからの行を `dir` の `norn.log` にも書く。`None` なら標準出力にだけ書く。
pub fn start(dir: Option<&Path>) {
    *lock() = dir.map(|dir| LogFile::new(dir, LIMIT_BYTES));
}

fn lock() -> std::sync::MutexGuard<'static, Option<LogFile>> {
    FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// `text` に日付と時刻を付けて書く（複数行なら、日付と時刻は1行目にだけ付く）。トークンなどの秘密は渡さない。
pub fn line(text: &str) {
    let stamped = format!("{} {text}", time::local_timestamp());
    println!("{stamped}");
    if let Some(file) = lock().as_ref()
        && let Err(error) = file.append(&stamped)
    {
        println!("{} log: cannot write {}: {error}", time::local_timestamp(), file.path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    #[test]
    fn rotation_boundaries() {
        assert!(!needs_rotation(0, 5000, 100), "an empty log takes any line");
        assert!(!needs_rotation(90, 10, 100), "reaching the limit exactly is fine");
        assert!(needs_rotation(90, 11, 100));
        assert!(needs_rotation(100, 1, 100));
        assert!(needs_rotation(u64::MAX, 1, 100));
    }

    #[test]
    #[should_panic(expected = "positive")]
    fn zero_limit_is_rejected() {
        LogFile::new(Path::new("x"), 0);
    }

    #[test]
    fn appends_rotates_and_keeps_one_old_file() {
        let dir = TempDir::new("log");
        let log = LogFile::new(&dir.path().join("sub"), 20);
        let read = |name: &str| fs::read_to_string(dir.path().join("sub").join(name)).unwrap_or_default();
        log.append("first line").unwrap(); // 11 バイト
        log.append("second").unwrap(); // 18 バイト
        assert_eq!(read(FILE_NAME), "first line\nsecond\n");
        log.append("third").unwrap(); // 18 + 6 > 20
        assert_eq!(read(FILE_NAME), "third\n");
        assert_eq!(read("norn.log.old"), "first line\nsecond\n");
        log.append("a much longer fourth line").unwrap();
        assert_eq!(read(FILE_NAME), "a much longer fourth line\n");
        assert_eq!(read("norn.log.old"), "third\n");
        let mut names: Vec<_> = fs::read_dir(dir.path().join("sub")).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, vec![std::ffi::OsString::from(FILE_NAME), std::ffi::OsString::from("norn.log.old")]);
    }
}
