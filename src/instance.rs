//! 常駐の二重起動を防ぐ。設定フォルダごとに名前付きの Mutex を1つ持つ。
//!
//! 名前は設定フォルダから作るので、別の設定フォルダを使う常駐（`--config-dir`）とは並べて動かせる。
//! `Local\` の名前なので、サインインしているユーザーごとに別になる。

use std::path::Path;

use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::core::PCWSTR;

/// 設定フォルダ `dir` の常駐を表す Mutex の名前（`None` は設定フォルダが決まらないとき）。
/// 同じフォルダなら、大文字小文字・相対か絶対か・末尾の区切りによらず同じ名前になる。
/// ハッシュは Rust のバージョンで変わらない FNV-1a にする（違うバージョンの NORN どうしでも同じ名前にするため）。
pub fn mutex_name(dir: Option<&Path>) -> String {
    let key = match dir {
        Some(dir) => {
            let absolute = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
            absolute.to_string_lossy().to_lowercase().trim_end_matches(['\\', '/']).to_string()
        }
        None => String::new(),
    };
    format!("Local\\NORN-{:016x}", fnv1a(key.as_bytes()))
}

/// 64 ビットの FNV-1a。
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &byte| (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// 持っている間、同じ名前の常駐が動いていることを表す。`Drop` で Mutex のハンドルを閉じる。
pub struct Instance(HANDLE);

impl Drop for Instance {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// `claim` の結果。
pub enum Claim {
    /// この起動が最初。返した `Instance` を常駐の間持つ。
    First(Instance),
    /// 同じ名前の常駐が既に動いている。
    AlreadyRunning,
}

/// 名前 `name` の Mutex を作り、同じ名前の常駐が既に動いているかを返す。
pub fn claim(name: &str) -> Result<Claim, String> {
    let wide: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    let handle = unsafe { CreateMutexW(None, false, PCWSTR(wide.as_ptr())) }
        .map_err(|error| format!("cannot create the mutex {name}: {error}"))?;
    // 既にあった Mutex でもハンドルは返る（閉じるのは `Instance` の `Drop`）。
    let existed = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let instance = Instance(handle);
    Ok(if existed { Claim::AlreadyRunning } else { Claim::First(instance) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn same_folder_gives_the_same_name() {
        let folder = PathBuf::from(r"C:\Users\Someone\AppData\Roaming\NORN");
        let name = mutex_name(Some(&folder));
        assert!(name.starts_with("Local\\NORN-"), "{name}");
        assert_eq!(name.len(), "Local\\NORN-".len() + 16, "{name}");
        assert_eq!(mutex_name(Some(Path::new(r"c:\users\someone\appdata\roaming\norn"))), name);
        assert_eq!(mutex_name(Some(Path::new(r"C:\Users\Someone\AppData\Roaming\NORN\"))), name);
        assert_eq!(mutex_name(Some(Path::new(r"C:\Users\Someone\AppData\Roaming\NORN\.\"))), name);
        // 相対のパスは、今のフォルダからの絶対のパスと同じ名前になる。
        let current = std::env::current_dir().unwrap();
        assert_eq!(mutex_name(Some(Path::new("norn-check"))), mutex_name(Some(&current.join("norn-check"))));
    }

    #[test]
    fn different_folders_give_different_names() {
        let main = mutex_name(Some(Path::new(r"C:\Users\Someone\AppData\Roaming\NORN")));
        let check = mutex_name(Some(Path::new(r"C:\tmp\norn-check")));
        let none = mutex_name(None);
        assert_ne!(main, check);
        assert_ne!(main, none);
        assert_ne!(check, none);
        assert_eq!(none, mutex_name(None));
    }

    #[test]
    fn fnv1a_known_values() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn second_claim_sees_the_first() {
        let name = format!("Local\\NORN-test-{}", std::process::id());
        let Claim::First(first) = claim(&name).unwrap() else { panic!("the first claim should be first") };
        assert!(matches!(claim(&name).unwrap(), Claim::AlreadyRunning));
        drop(first);
        // 持っていた方が閉じたら、また最初の起動になる。
        assert!(matches!(claim(&name).unwrap(), Claim::First(_)));
    }
}
