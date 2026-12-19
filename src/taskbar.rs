//! エクスプローラーのタスクバーを探し、置き場所の計算に要るもの（大きさ・避ける矩形・DPI・明暗）を読む。

use std::ffi::c_void;

use windows::Win32::Foundation::{ERROR_SUCCESS, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    DISPLAY_DEVICE_ACTIVE, DISPLAY_DEVICEW, EnumDisplayDevicesW, GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO,
    MONITORINFOEXW, MapWindowPoints, MonitorFromWindow,
};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    EDD_GET_DEVICE_INTERFACE_NAME, FindWindowExW, FindWindowW, GetClientRect, GetWindowRect, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows::core::{PCWSTR, w};

use crate::layout::Rect;
use crate::placement::Surroundings;

/// メインのタスクバー（`Shell_TrayWnd`）。
fn main_taskbar() -> Option<HWND> {
    unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }.ok()
}

/// タスクバーのあるモニター。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Monitor {
    /// デバイスの識別子（`\\?\DISPLAY#...`）。Windows の画面番号や並べ替えでは変わらない。
    pub id: String,
    /// Windows の画面の名前（`\\.\DISPLAY1` など）。並べ替えなどで変わりうる。
    pub name: String,
    /// モニターの説明（ドライバーの表示名）。
    pub description: String,
}

/// 見つけたタスクバー。
#[derive(Debug, Clone)]
pub struct Taskbar {
    pub hwnd: HWND,
    pub is_main: bool,
    pub monitor: Option<Monitor>,
}

fn wide_to_string(value: &[u16]) -> String {
    String::from_utf16_lossy(&value[..value.iter().position(|&c| c == 0).unwrap_or(value.len())])
}

/// `hwnd` のあるモニター。読めなければ `None`。
pub fn monitor_of(hwnd: HWND) -> Option<Monitor> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !unsafe { GetMonitorInfoW(monitor, &mut info as *mut MONITORINFOEXW as *mut MONITORINFO) }.as_bool() {
        return None;
    }
    let name = wide_to_string(&info.szDevice);
    // 同じ画面に、外したモニターが先に並ぶことがあるので、使われているものを選ぶ。
    for index in 0.. {
        let mut device = DISPLAY_DEVICEW { cb: size_of::<DISPLAY_DEVICEW>() as u32, ..Default::default() };
        let found = unsafe {
            EnumDisplayDevicesW(PCWSTR(info.szDevice.as_ptr()), index, &mut device, EDD_GET_DEVICE_INTERFACE_NAME)
        };
        if !found.as_bool() {
            break;
        }
        if device.StateFlags.contains(DISPLAY_DEVICE_ACTIVE) {
            let id = wide_to_string(&device.DeviceID);
            if id.is_empty() {
                return None;
            }
            return Some(Monitor { id, name, description: wide_to_string(&device.DeviceString) });
        }
    }
    None
}

/// 全てのタスクバーの HWND と、メインか（メインが先、続いてサブ）。モニターは読まない。
pub fn taskbar_windows() -> Vec<(HWND, bool)> {
    let mut found: Vec<(HWND, bool)> = main_taskbar().into_iter().map(|hwnd| (hwnd, true)).collect();
    let mut previous = None;
    while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, w!("Shell_SecondaryTrayWnd"), PCWSTR::null()) } {
        previous = Some(hwnd);
        found.push((hwnd, false));
    }
    found
}

/// 全てのタスクバーと、そのモニター。
pub fn all_taskbars() -> Vec<Taskbar> {
    taskbar_windows().into_iter().map(|(hwnd, is_main)| Taskbar { hwnd, is_main, monitor: monitor_of(hwnd) }).collect()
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
    Some(screen_to_client(taskbar, window_rect(child)?))
}

/// タスクバーのウィンドウの矩形（スクリーン座標）。
pub fn window_rect(taskbar: HWND) -> Option<Rect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(taskbar, &mut rect) }.ok()?;
    Some(Rect { x: rect.left, y: rect.top, w: rect.right - rect.left, h: rect.bottom - rect.top })
}

/// スクリーン座標の矩形を、タスクバーのクライアント座標に直す。
pub fn screen_to_client(taskbar: HWND, rect: Rect) -> Rect {
    let mut points = [POINT { x: rect.x, y: rect.y }, POINT { x: rect.right(), y: rect.bottom() }];
    unsafe { MapWindowPoints(None, Some(taskbar), &mut points) };
    Rect { x: points[0].x, y: points[0].y, w: points[1].x - points[0].x, h: points[1].y - points[0].y }
}

/// タスクバーのクライアント領域、末尾側の基準（通知領域の始まり）、避ける矩形を読む。
/// 通知領域の HWND が無いタスクバー（サブ）では、基準は `None` になる。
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
