//! 右クリックのメニュー（今すぐ更新・設定...・新しいバージョンの案内・終了）と、メッセージボックス。
//!
//! `TrackPopupMenu` と `MessageBoxW` の間は、呼んだスレッドのウィンドウプロシージャが再入する。そのため:
//! - 同じウィンドウのモーダルを入れ子で開かない（開いている間は新しいモーダルを断る）。
//! - 開いている間に終了の要求が来たら、モーダルだけ閉じて選択は使わず、
//!   ウィンドウはモーダルから戻った後に壊す（`ModalState::request_exit`）。

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    EndMenu, EnumThreadWindows, GW_OWNER, GetClassNameW, GetWindow, MB_ICONINFORMATION, MB_OK, MessageBoxW,
    PostMessageW, SetForegroundWindow, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_CLOSE, WM_NULL,
};
use windows::core::{BOOL, PCWSTR};

use crate::lang::{Language, Text, fill, text};
use crate::menu_draw::OwnerDrawnMenu;

/// メニューで選ばれた操作。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Refresh,
    Settings,
    /// 新しいバージョンの案内。
    Update,
    Exit,
}

const ID_REFRESH: u32 = 1;
const ID_SETTINGS: u32 = 2;
const ID_EXIT: u32 = 3;
const ID_UPDATE: u32 = 4;

/// `TrackPopupMenu` が返した項目の ID の操作。0（選ばずに閉じた）は `None`。
fn command_of(id: i32) -> Option<Command> {
    match u32::try_from(id).ok()? {
        ID_REFRESH => Some(Command::Refresh),
        ID_SETTINGS => Some(Command::Settings),
        ID_UPDATE => Some(Command::Update),
        ID_EXIT => Some(Command::Exit),
        _ => None,
    }
}

/// ウィンドウのモーダル（メニュー・メッセージボックス）の状態。ウィンドウのコンテキストに置き、共有参照で使う。
#[derive(Debug, Default)]
pub struct ModalState {
    open: Cell<bool>,
    exit_pending: Cell<bool>,
    /// 開いているメッセージボックスのオーナー（HWND の値。開いていなければ 0）。
    message_owner: Cell<isize>,
}

impl ModalState {
    pub fn is_open(&self) -> bool {
        self.open.get()
    }

    /// 終了の要求が来て、モーダル（メニュー・メッセージボックス）を閉じた（またはモーダルを開かなかった）か。
    pub fn exit_pending(&self) -> bool {
        self.exit_pending.get()
    }

    /// 終了の要求。モーダルが開いていれば閉じて `true`（ウィンドウはモーダルから戻った後に壊す）、
    /// 開いていなければ `false`（すぐ壊してよい）。
    pub fn request_exit(&self) -> bool {
        if !self.open.get() {
            return false;
        }
        self.exit_pending.set(true);
        let _ = unsafe { EndMenu() };
        let owner = self.message_owner.get();
        if owner != 0 {
            close_message_boxes(HWND(owner as *mut _));
        }
        true
    }
}

/// スコープの間だけ `open` を立てる。
struct OpenGuard<'a>(&'a Cell<bool>);

impl Drop for OpenGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// このスレッドのメッセージボックス（クラス `#32770`）のうち、オーナーが `owner` のものに閉じる要求を投げる。
fn close_message_boxes(owner: HWND) {
    unsafe extern "system" fn each(window: HWND, owner: LPARAM) -> BOOL {
        let mut class = [0u16; 16];
        let length = unsafe { GetClassNameW(window, &mut class) } as usize;
        let is_dialog = String::from_utf16_lossy(&class[..length.min(class.len())]) == "#32770";
        let owned = unsafe { GetWindow(window, GW_OWNER) }.is_ok_and(|found| found.0 as isize == owner.0);
        if is_dialog && owned {
            let _ = unsafe { PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        }
        BOOL(1)
    }
    let _ = unsafe { EnumThreadWindows(GetCurrentThreadId(), Some(each), LPARAM(owner.0 as isize)) };
}

/// `owner` のメッセージボックス（OK だけ）を出し、閉じるまで待つ。モーダルを開いている間・終了の要求の後は出さない。
pub fn message(owner: HWND, state: &ModalState, title: &str, body: &str) {
    if state.open.get() || state.exit_pending.get() {
        return;
    }
    state.open.set(true);
    let _guard = OpenGuard(&state.open);
    state.message_owner.set(owner.0 as isize);
    let title: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let body: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { MessageBoxW(Some(owner), PCWSTR(body.as_ptr()), PCWSTR(title.as_ptr()), MB_OK | MB_ICONINFORMATION) };
    state.message_owner.set(0);
}

/// `owner`（表示していないトップレベルのウィンドウ）のメニューを、画面の `point` に出して選ばせる。
/// `update` は新しいバージョンのタグ（あれば「設定...」の下に案内の項目を出す）。
/// 選ばれた操作を返す。開いている間は新しく開かず `None`。終了の要求で閉じたときも `None`。
pub fn track(
    owner: HWND,
    state: &ModalState,
    language: Language,
    point: POINT,
    update: Option<&str>,
) -> Option<Command> {
    if state.open.get() || state.exit_pending.get() {
        return None;
    }
    state.open.set(true);
    let _guard = OpenGuard(&state.open);
    // 項目は自前で描く（オーナーのウィンドウが `WM_MEASUREITEM`・`WM_DRAWITEM` を `menu_draw` に渡す）。
    let mut menu = OwnerDrawnMenu::new(point).ok()?;
    menu.append(ID_REFRESH, text(language, Text::Refresh));
    menu.append(ID_SETTINGS, text(language, Text::Settings));
    // 端に置かない（上下の端の項目は、キーの1回で選ばれる）。
    if let Some(tag) = update {
        menu.append(ID_UPDATE, &fill(text(language, Text::UpdateAvailable), tag));
    }
    menu.append_separator();
    menu.append(ID_EXIT, text(language, Text::Exit));
    // メニューの外をクリックしたときに閉じるように、オーナーを前に出す（クリックした直後なので許される）。
    let _ = unsafe { SetForegroundWindow(owner) };
    let id = unsafe {
        TrackPopupMenu(
            menu.handle(),
            TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
            point.x,
            point.y,
            Some(0),
            owner,
            None,
        )
    };
    let _ = unsafe { PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0)) };
    drop(menu);
    if state.exit_pending.get() {
        return None;
    }
    command_of(id.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui_lock::lock_gui_resource_tests;
    use std::cell::RefCell;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, KillTimer, RegisterClassExW, SetTimer, WNDCLASSEXW,
        WS_EX_TOOLWINDOW, WS_POPUP,
    };
    use windows::core::w;

    #[test]
    fn ids_map_to_commands() {
        assert_eq!(command_of(0), None);
        assert_eq!(command_of(ID_REFRESH as i32), Some(Command::Refresh));
        assert_eq!(command_of(ID_EXIT as i32), Some(Command::Exit));
        assert_eq!(command_of(ID_SETTINGS as i32), Some(Command::Settings));
        assert_eq!(command_of(ID_UPDATE as i32), Some(Command::Update));
        assert_eq!(command_of(-1), None);
    }

    #[test]
    fn exit_without_menu_is_not_deferred() {
        let state = ModalState::default();
        assert!(!state.request_exit());
        assert!(!state.exit_pending());
    }

    thread_local! {
        /// タイマーから使う、テストのメニューの状態と、タイマーの中で起きたこと。
        static TEST: RefCell<Option<(&'static ModalState, HWND, Vec<String>)>> = const { RefCell::new(None) };
        /// メニューを開く前の、項目を測った回数と描いた回数。
        static COUNTS_BEFORE: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
        /// 項目が描かれるのを待つ、残りの回数。
        static DRAW_WAITS: Cell<u32> = const { Cell::new(0) };
    }

    /// 常駐のウィンドウと同じく、項目を測る・描く通知を `menu_draw` に渡す。
    unsafe extern "system" fn test_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows::Win32::Foundation::LRESULT {
        use windows::Win32::Foundation::LRESULT;
        use windows::Win32::UI::WindowsAndMessaging::{WM_DRAWITEM, WM_MEASUREITEM};
        match msg {
            WM_MEASUREITEM if unsafe { crate::menu_draw::on_measure_item(hwnd, lparam) } => LRESULT(1),
            WM_DRAWITEM if unsafe { crate::menu_draw::on_draw_item(lparam) } => LRESULT(1),
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    /// メニューを開いている間に（タイマーで）、項目が描かれたかを見て、入れ子のメニューを試し、終了を要求する。
    unsafe extern "system" fn on_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
        let _ = unsafe { KillTimer(Some(hwnd), id) };
        let before = COUNTS_BEFORE.get();
        let (measured, drawn) = crate::menu_draw::test_support::counts();
        // 描くのはメニューを表示した後なので、まだなら少し待つ（2秒まで）。
        if drawn == before.1 && DRAW_WAITS.get() > 0 {
            DRAW_WAITS.set(DRAW_WAITS.get() - 1);
            unsafe { SetTimer(Some(hwnd), id, 100, Some(on_timer)) };
            return;
        }
        TEST.with(|test| {
            let mut test = test.borrow_mut();
            let Some((state, owner, events)) = test.as_mut() else { return };
            events.push(format!("measured={}", measured > before.0));
            events.push(format!("drawn={}", drawn > before.1));
            events.push(format!("open={}", state.is_open()));
            let nested = track(*owner, state, Language::En, POINT { x: 10, y: 10 }, None);
            events.push(format!("nested={nested:?}"));
            events.push(format!("deferred={}", state.request_exit()));
        });
    }

    fn owner_window() -> HWND {
        let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap();
        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(test_wndproc),
            hInstance: instance.into(),
            lpszClassName: w!("NORN.MenuTest"),
            ..Default::default()
        };
        let _ = unsafe { RegisterClassExW(&class) };
        unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("NORN.MenuTest"),
                w!("NORN menu test"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
        }
        .unwrap()
    }

    #[test]
    fn exit_request_closes_the_open_menu() {
        let _guard = lock_gui_resource_tests();
        let state: &'static ModalState = Box::leak(Box::default());
        let owner = owner_window();
        TEST.with(|test| *test.borrow_mut() = Some((state, owner, Vec::new())));
        COUNTS_BEFORE.set(crate::menu_draw::test_support::counts());
        DRAW_WAITS.set(20);
        // メニューの間も処理されるよう、オーナーのウィンドウのタイマーにする。
        unsafe { SetTimer(Some(owner), 1, 300, Some(on_timer)) };
        let picked = track(owner, state, Language::Ja, POINT { x: 10, y: 10 }, Some("v9.9.9"));
        let events = TEST.with(|test| test.borrow_mut().take().map(|(_, _, events)| events)).unwrap();
        let _ = unsafe { DestroyWindow(owner) };
        assert_eq!(picked, None);
        assert_eq!(events, vec!["measured=true", "drawn=true", "open=true", "nested=None", "deferred=true"]);
        assert!(!state.is_open());
        assert!(state.exit_pending());
        // 終了の要求の後は、メニューを開かない。
        assert_eq!(track(owner, state, Language::Ja, POINT { x: 10, y: 10 }, None), None);
    }

    thread_local! {
        /// タイマーから使う、メッセージボックスのテストの状態と、タイマーの中で起きたこと。
        static MESSAGE_TEST: RefCell<Option<(&'static ModalState, HWND, Vec<String>)>> = const { RefCell::new(None) };
    }

    /// メッセージボックスを開いている間に（タイマーで）、入れ子のメニューを試し、終了を要求する。
    unsafe extern "system" fn on_message_timer(hwnd: HWND, _: u32, id: usize, _: u32) {
        let _ = unsafe { KillTimer(Some(hwnd), id) };
        MESSAGE_TEST.with(|test| {
            let mut test = test.borrow_mut();
            let Some((state, owner, events)) = test.as_mut() else { return };
            events.push(format!("open={}", state.is_open()));
            events.push(format!("nested={:?}", track(*owner, state, Language::En, POINT { x: 10, y: 10 }, None)));
            events.push(format!("deferred={}", state.request_exit()));
        });
    }

    #[test]
    fn exit_request_closes_the_open_message_box() {
        let _guard = lock_gui_resource_tests();
        let state: &'static ModalState = Box::leak(Box::default());
        let owner = owner_window();
        MESSAGE_TEST.with(|test| *test.borrow_mut() = Some((state, owner, Vec::new())));
        unsafe { SetTimer(Some(owner), 2, 300, Some(on_message_timer)) };
        let started = std::time::Instant::now();
        message(owner, state, "NORN test", "closes by itself");
        let events = MESSAGE_TEST.with(|test| test.borrow_mut().take().map(|(_, _, events)| events)).unwrap();
        let _ = unsafe { DestroyWindow(owner) };
        assert!(started.elapsed() < std::time::Duration::from_secs(5), "{:?}", started.elapsed());
        assert_eq!(events, vec!["open=true", "nested=None", "deferred=true"]);
        assert!(!state.is_open());
        assert!(state.exit_pending());
        // 終了の要求の後は出さない（出せば、閉じるまでこのテストが戻らない）。
        message(owner, state, "NORN test", "must not appear");
    }
}
