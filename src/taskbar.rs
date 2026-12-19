//! エクスプローラーのタスクバーを探し、置き場所の計算に要るもの（大きさ・避ける矩形・DPI・明暗）を読む。

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::MapWindowPoints;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetClientRect, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{PCWSTR, w};

use crate::layout::Rect;
use crate::placement::Surroundings;

/// メインのタスクバー（`Shell_TrayWnd`）。
pub fn main_taskbar() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()
}

fn process_id(hwnd: HWND) -> u32 {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    pid
}

fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd) }.as_bool()
}

/// `child` の矩形を、タスクバーのクライアント座標で。
fn child_rect(taskbar: HWND, child: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(child, &mut rect) }.ok()?;
    let mut points = [POINT { x: rect.left, y: rect.top }, POINT { x: rect.right, y: rect.bottom }];
    unsafe { MapWindowPoints(None, Some(taskbar), &mut points) };
    Some(Rect { x: points[0].x, y: points[0].y, w: points[1].x - points[0].x, h: points[1].y - points[0].y })
}

/// タスクバーのクライアント領域、末尾側の基準（通知領域の始まり）、避ける矩形を読む。
/// 避けるのは、通知領域と、タスクバーの直下の子ウィンドウのうちエクスプローラーと NORN 以外のプロセスの、見えているもの。
pub fn surroundings(taskbar: HWND) -> Option<Surroundings> {
    let mut client = RECT::default();
    unsafe { GetClientRect(taskbar, &mut client) }.ok()?;
    let (width, height) = (client.right - client.left, client.bottom - client.top);
    let vertical = height > width;
    let mut anchor = None;
    let mut avoid = Vec::new();
    let notify = unsafe { FindWindowExW(Some(taskbar), None, w!("TrayNotifyWnd"), PCWSTR::null()) }.ok();
    if let Some(rect) = notify.filter(|&n| is_visible(n)).and_then(|n| child_rect(taskbar, n)) {
        anchor = Some(if vertical { rect.y } else { rect.x });
        avoid.push(rect);
    }
    let explorer = process_id(taskbar);
    let own = unsafe { GetCurrentProcessId() };
    // 孫を含めないように、直下の子だけを順にたどる。
    let mut previous = None;
    while let Ok(child) = unsafe { FindWindowExW(Some(taskbar), previous, PCWSTR::null(), PCWSTR::null()) } {
        previous = Some(child);
        let pid = process_id(child);
        if pid == explorer || pid == own || !is_visible(child) {
            continue;
        }
        if let Some(rect) = child_rect(taskbar, child) {
            avoid.push(rect);
        }
    }
    Some(Surroundings { width, height, anchor, avoid })
}

/// タスクバーのあるモニターの DPI。読めなければ 96。
pub fn dpi(taskbar: HWND) -> u32 {
    match unsafe { GetDpiForWindow(taskbar) } {
        0 => 96,
        dpi => dpi,
    }
}

/// タスクバーが暗い色か（Windows の設定の「Windows モード」）。読めないときは暗い色とする。
pub fn is_dark() -> bool {
    let mut value: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut c_void),
            Some(&mut size),
        )
    };
    status != ERROR_SUCCESS || value == 0
}
