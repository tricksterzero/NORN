//! Windows の起動時に起動する設定。`HKEY_CURRENT_USER` の `Run` のキーに、値 `NORN` として `"<exe のパス>"` を書く。
//!
//! 設定ファイルには持たず、登録そのものを見る。登録があり、そのパスが今の exe と同じときだけ「起動する」とみなす
//! （ほかの場所の NORN の登録は、こちらからは変えない）。

use std::path::Path;

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

/// 自動起動を登録するキー（`HKEY_CURRENT_USER` の下）。
pub const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// 登録する値の名前。
pub const VALUE_NAME: &str = "NORN";

/// 登録する値（exe のパスを `"` で囲む。Windows のパスに `"` は入らない）。
pub fn command_of(exe: &Path) -> String {
    format!("\"{}\"", exe.display())
}

/// 登録された値の中の exe のパス。`"` で始まれば次の `"` まで、そうでなければ最初の空白まで。空なら `None`。
pub fn exe_in(command: &str) -> Option<&str> {
    let command = command.trim_start();
    let exe = match command.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or(""),
        None => command.split_whitespace().next().unwrap_or(""),
    }
    .trim();
    (!exe.is_empty()).then_some(exe)
}

/// 登録された値が `exe` を起動するか（大文字と小文字、`\` と `/` を区別しない）。
pub fn launches(command: &str, exe: &Path) -> bool {
    let normalize = |path: &str| path.to_lowercase().replace('/', "\\");
    exe_in(command).is_some_and(|found| normalize(found) == normalize(&exe.to_string_lossy()))
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn error_text(what: &str, code: WIN32_ERROR) -> String {
    format!("{what}: {}", windows::core::Error::from_hresult(code.to_hresult()))
}

/// `HKEY_CURRENT_USER\<key>` の `NORN` の値。無ければ `Ok(None)`。
pub fn read(key: &str) -> Result<Option<String>, String> {
    let (key, name) = (wide(key), wide(VALUE_NAME));
    let mut bytes = 0u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut bytes),
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if code != ERROR_SUCCESS {
        return Err(error_text("RegGetValueW", code));
    }
    let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
    let mut bytes = (buffer.len() * 2) as u32;
    let code = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if code == ERROR_FILE_NOT_FOUND {
        return Ok(None);
    }
    if code != ERROR_SUCCESS {
        return Err(error_text("RegGetValueW", code));
    }
    // 終端の 0 を除く。
    let chars = (bytes as usize / 2).min(buffer.len());
    let end = buffer[..chars].iter().position(|&c| c == 0).unwrap_or(chars);
    Ok(Some(String::from_utf16_lossy(&buffer[..end])))
}

/// `exe` が `HKEY_CURRENT_USER\<key>` に登録されているか（読めなければ false）。
pub fn is_registered(key: &str, exe: &Path) -> bool {
    matches!(read(key), Ok(Some(command)) if launches(&command, exe))
}

/// `on` なら `exe` を登録し（前の値は置き換える）、そうでなければ `NORN` の値を消す（無ければ何もしない）。
pub fn set(key: &str, exe: &Path, on: bool) -> Result<(), String> {
    let (key, name) = (wide(key), wide(VALUE_NAME));
    if on {
        let data = wide(&command_of(exe));
        let code = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                PCWSTR(key.as_ptr()),
                PCWSTR(name.as_ptr()),
                REG_SZ.0,
                Some(data.as_ptr().cast()),
                (data.len() * 2) as u32,
            )
        };
        if code != ERROR_SUCCESS {
            return Err(error_text("RegSetKeyValueW", code));
        }
    } else {
        let code = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
        if code != ERROR_SUCCESS && code != ERROR_FILE_NOT_FOUND {
            return Err(error_text("RegDeleteKeyValueW", code));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows::Win32::System::Registry::RegDeleteTreeW;

    const EXE: &str = r"C:\Users\a b\AppData\Local\NORN\NORN.exe";

    #[test]
    fn command_round_trip() {
        let command = command_of(Path::new(EXE));
        assert_eq!(command, format!("\"{EXE}\""));
        assert_eq!(exe_in(&command), Some(EXE));
        assert!(launches(&command, Path::new(EXE)));
    }

    #[test]
    fn reads_other_forms() {
        assert_eq!(exe_in(r#""C:\x y\NORN.exe" --run"#), Some(r"C:\x y\NORN.exe"));
        assert_eq!(exe_in(r"C:\x\NORN.exe --run"), Some(r"C:\x\NORN.exe"));
        assert_eq!(exe_in(r#"  "C:\x\NORN.exe"#), Some(r"C:\x\NORN.exe"), "a missing closing quote");
        for empty in ["", "   ", "\"\"", "\" "] {
            assert_eq!(exe_in(empty), None, "{empty:?}");
        }
        assert!(launches(r#""c:/users/A B/appdata/local/norn/norn.EXE""#, Path::new(EXE)));
        assert!(!launches(r#""C:\Other\NORN.exe""#, Path::new(EXE)));
        assert!(!launches(r"C:\Users\a b\AppData\Local\NORN\NORN.exe", Path::new(EXE)), "unquoted, cut at the space");
        assert!(!launches("", Path::new(EXE)));
    }

    /// テスト用の使い捨てのキー（`HKEY_CURRENT_USER\Software\NORN-test-<プロセス>-<番号>`）。破棄で消す。
    struct TestKey(String);

    impl TestKey {
        fn new() -> TestKey {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
            TestKey(format!(r"Software\NORN-test-{}-{unique}", std::process::id()))
        }
    }

    impl Drop for TestKey {
        fn drop(&mut self) {
            let key = wide(&self.0);
            let _ = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
            let _ = unsafe { windows::Win32::System::Registry::RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr())) };
        }
    }

    #[test]
    fn registers_and_removes_in_a_test_key() {
        let key = TestKey::new();
        let exe = Path::new(EXE);
        assert_eq!(read(&key.0), Ok(None));
        assert!(!is_registered(&key.0, exe));
        // 無い値を消しても失敗しない。
        set(&key.0, exe, false).unwrap();
        set(&key.0, exe, true).unwrap();
        assert_eq!(read(&key.0), Ok(Some(format!("\"{EXE}\""))));
        assert!(is_registered(&key.0, exe));
        assert!(!is_registered(&key.0, Path::new(r"C:\Other\NORN.exe")));
        // 置き換える。
        let other = Path::new(r"C:\Other\NORN.exe");
        set(&key.0, other, true).unwrap();
        assert!(is_registered(&key.0, other));
        assert!(!is_registered(&key.0, exe));
        set(&key.0, exe, false).unwrap();
        assert_eq!(read(&key.0), Ok(None));
    }
}
