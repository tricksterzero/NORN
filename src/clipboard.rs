//! クリップボードへの書き込みと、ブラウザーでページを開くこと（更新の案内に使う）。

use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// クリップボードを `text` だけにする（`owner` はクリップボードを開くウィンドウ）。
pub fn copy_text(owner: HWND, text: &str) -> Result<(), String> {
    let text = wide(text);
    unsafe { OpenClipboard(Some(owner)) }.map_err(|e| format!("OpenClipboard: {e}"))?;
    let result = put_text(&text);
    let _ = unsafe { CloseClipboard() };
    result
}

/// 開いたクリップボードに、終端の 0 を含む `text` を置く。置けたら、メモリはクリップボードのものになる。
fn put_text(text: &[u16]) -> Result<(), String> {
    unsafe { EmptyClipboard() }.map_err(|e| format!("EmptyClipboard: {e}"))?;
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of_val(text)) }.map_err(|e| format!("GlobalAlloc: {e}"))?;
    let pointer = unsafe { GlobalLock(memory) }.cast::<u16>();
    if pointer.is_null() {
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err("GlobalLock failed".to_string());
    }
    unsafe { std::ptr::copy_nonoverlapping(text.as_ptr(), pointer, text.len()) };
    // ロックが外れると「失敗」を返す（最後のエラーは 0）ので、結果は見ない。
    let _ = unsafe { GlobalUnlock(memory) };
    if let Err(e) = unsafe { SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(memory.0))) } {
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(format!("SetClipboardData: {e}"));
    }
    Ok(())
}

/// `url` を既定のブラウザーで開く。
pub fn open_in_browser(url: &str) -> Result<(), String> {
    let url = wide(url);
    let result = unsafe { ShellExecuteW(None, w!("open"), PCWSTR(url.as_ptr()), None, None, SW_SHOWNORMAL) };
    // 32 以下はエラーの番号。
    if result.0 as usize > 32 { Ok(()) } else { Err(format!("ShellExecuteW: {}", result.0 as usize)) }
}
