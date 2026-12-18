//! Codex の本体（`codex.exe`）を探す。`cmd.exe`・node を挟まずに直接起動するため。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 見つけた本体と、起動するときに足す環境変数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub exe: PathBuf,
    pub env: Vec<(String, String)>,
}

#[cfg(target_arch = "aarch64")]
const NPM_PLATFORM: (&str, &str) = ("codex-win32-arm64", "aarch64-pc-windows-msvc");
#[cfg(not(target_arch = "aarch64"))]
const NPM_PLATFORM: (&str, &str) = ("codex-win32-x64", "x86_64-pc-windows-msvc");

/// PATH と `%LOCALAPPDATA%` から探す。
pub fn locate_system() -> Option<Located> {
    let path_dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let local_appdata = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
    locate(&path_dirs, local_appdata.as_deref())
}

/// 探す順:
/// 1. PATH のフォルダを順に見て、`codex.exe` があればそれ、`codex.cmd`（npm で入れたもの）があればその本体
/// 2. Codex Desktop の `<LOCALAPPDATA>\OpenAI\Codex\bin\*\codex.exe`（更新日時の新しいもの）
pub fn locate(path_dirs: &[PathBuf], local_appdata: Option<&Path>) -> Option<Located> {
    for dir in path_dirs {
        let exe = dir.join("codex.exe");
        if exe.is_file() {
            return Some(Located { exe, env: Vec::new() });
        }
        if dir.join("codex.cmd").is_file()
            && let Some(found) = npm_binary(dir)
        {
            return Some(found);
        }
    }
    local_appdata.and_then(desktop_binary)
}

/// npm の `codex.cmd` のあるフォルダから、`codex.js` が起動する本体を探す。
/// `codex.js` の `findCodexExecutable` と同じく、プラットフォーム別のパッケージの `vendor`、
/// 無ければ `@openai/codex` の `vendor` を見る。起動するときは `codex.js` と同じ環境変数を足す。
fn npm_binary(npm_dir: &Path) -> Option<Located> {
    let (platform_package, triple) = NPM_PLATFORM;
    let package_root = npm_dir.join("node_modules").join("@openai").join("codex");
    let vendor_exe = |vendor: PathBuf| vendor.join(triple).join("bin").join("codex.exe");
    let candidates = [
        vendor_exe(package_root.join("node_modules").join("@openai").join(platform_package).join("vendor")),
        vendor_exe(npm_dir.join("node_modules").join("@openai").join(platform_package).join("vendor")),
        vendor_exe(package_root.join("vendor")),
    ];
    let exe = candidates.into_iter().find(|exe| exe.is_file())?;
    Some(Located {
        exe,
        env: vec![
            ("CODEX_MANAGED_BY_NPM".into(), "1".into()),
            ("CODEX_MANAGED_PACKAGE_ROOT".into(), package_root.to_string_lossy().into_owned()),
        ],
    })
}

fn desktop_binary(local_appdata: &Path) -> Option<Located> {
    let bin = local_appdata.join("OpenAI").join("Codex").join("bin");
    let entries = std::fs::read_dir(bin).ok()?;
    entries
        .filter_map(|entry| {
            let exe = entry.ok()?.path().join("codex.exe");
            let modified =
                std::fs::metadata(&exe).ok().filter(|m| m.is_file())?.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            Some((modified, exe))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, exe)| Located { exe, env: Vec::new() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir::TempDir;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    fn npm_exe(npm: &Path) -> PathBuf {
        let (platform_package, triple) = NPM_PLATFORM;
        npm.join("node_modules/@openai/codex/node_modules/@openai")
            .join(platform_package)
            .join("vendor")
            .join(triple)
            .join("bin/codex.exe")
    }

    #[test]
    fn first_path_dir_wins() {
        let root = TempDir::new("locate-order");
        let npm = root.path().join("npm");
        let plain = root.path().join("plain");
        touch(&npm.join("codex.cmd"));
        touch(&npm_exe(&npm));
        touch(&plain.join("codex.exe"));

        let found = locate(&[npm.clone(), plain.clone()], None).unwrap();
        assert_eq!(found.exe, npm_exe(&npm));
        assert_eq!(found.env[0], ("CODEX_MANAGED_BY_NPM".into(), "1".into()));
        assert_eq!(found.env[1].1, npm.join("node_modules").join("@openai").join("codex").to_string_lossy());

        let found = locate(&[plain.clone(), npm], None).unwrap();
        assert_eq!(found, Located { exe: plain.join("codex.exe"), env: vec![] });
    }

    #[test]
    fn npm_fallback_locations() {
        let (platform_package, triple) = NPM_PLATFORM;
        let root = TempDir::new("locate-hoisted");
        let npm = root.path().join("npm");
        touch(&npm.join("codex.cmd"));
        let hoisted =
            npm.join("node_modules/@openai").join(platform_package).join("vendor").join(triple).join("bin/codex.exe");
        touch(&hoisted);
        assert_eq!(locate(std::slice::from_ref(&npm), None).unwrap().exe, hoisted);

        let root = TempDir::new("locate-vendor");
        let npm = root.path().join("npm");
        touch(&npm.join("codex.cmd"));
        let bundled = npm.join("node_modules/@openai/codex/vendor").join(triple).join("bin/codex.exe");
        touch(&bundled);
        assert_eq!(locate(&[npm], None).unwrap().exe, bundled);
    }

    #[test]
    fn cmd_without_binary_continues_search() {
        let root = TempDir::new("locate-broken-npm");
        let npm = root.path().join("npm");
        let later = root.path().join("later");
        touch(&npm.join("codex.cmd"));
        touch(&later.join("codex.exe"));
        assert_eq!(locate(&[npm, later.clone()], None).unwrap().exe, later.join("codex.exe"));
    }

    #[test]
    fn desktop_newest_binary() {
        let root = TempDir::new("locate-desktop");
        let bin = root.path().join("OpenAI/Codex/bin");
        let old = bin.join("aaa/codex.exe");
        let new = bin.join("bbb/codex.exe");
        touch(&old);
        touch(&new);
        let past = SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&old).unwrap().set_modified(past).unwrap();
        assert_eq!(locate(&[], Some(root.path())).unwrap().exe, new);
    }

    #[test]
    fn nothing_found() {
        let root = TempDir::new("locate-none");
        assert_eq!(locate(&[root.path().to_path_buf()], Some(root.path())), None);
    }
}
