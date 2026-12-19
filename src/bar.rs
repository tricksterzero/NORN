//! タスクバーの子にするレイヤードウィンドウ。
//!
//! 位置は `SetWindowPos`（親のクライアント座標）で決め、中身は位置を渡さない `UpdateLayeredWindow` で描く。
//! 親はエクスプローラーのウィンドウなので、エクスプローラーが落ちると親と一緒に外から壊される。
//! そのため壊れたかどうかは、このウィンドウ自身の `WM_NCDESTROY` で知る（HWND は使い回されうるので `IsWindow` に頼らない）。
//! 右クリックと左クリックは、メニュー・ポップアップを出す常駐のウィンドウへ投げるだけにする（親のタスクバーへは流さない）。
//! クリックでタスクバーを前面にしない（開いているポップアップが前面のまま、もう一度のクリックで閉じられるように）。

use std::cell::Cell;
use std::rc::Rc;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOP, MA_NOACTIVATE,
    PostMessageW, RegisterClassExW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, ULW_ALPHA, UpdateLayeredWindow, WM_CONTEXTMENU, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_NCDESTROY,
    WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
};
use windows::core::{PCWSTR, w};

use crate::canvas::Pixmap;
use crate::layout::Rect;

const CLASS_NAME: PCWSTR = w!("NORN.Bar");

/// バーのウィンドウクラスを登録する（プロセスで1回）。
pub fn register_class(instance: HINSTANCE) -> Result<(), String> {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err(format!("RegisterClassExW: {}", windows::core::Error::from_thread()));
    }
    Ok(())
}

/// バーのクリックを知らせる先: 常駐のウィンドウと、右クリック（`LPARAM` は `WM_CONTEXTMENU` と同じ画面の座標）・
/// 左クリック（`WPARAM` はバーの HWND）のメッセージ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notify {
    pub host: HWND,
    pub context_menu: u32,
    pub left_click: u32,
}

/// バーのウィンドウと、そのウィンドウプロシージャが共有するもの（`GWLP_USERDATA` に1つ置く）。
struct Shared {
    /// ウィンドウがまだ壊れていないか。`WM_NCDESTROY` で false にする。
    alive: Cell<bool>,
    notify: Notify,
}

/// タスクバーの子のレイヤードウィンドウ。作ったスレッドで使い、壊す。
pub struct BarWindow {
    hwnd: HWND,
    parent: HWND,
    shared: Rc<Shared>,
}

impl BarWindow {
    /// `parent`（タスクバー）の子として、見えない状態で作る。クリックされたら `notify` に知らせる。
    pub fn create(instance: HINSTANCE, parent: HWND, notify: Notify) -> Result<BarWindow, String> {
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_NOACTIVATE,
                CLASS_NAME,
                w!("NORN"),
                WS_CHILD | WS_CLIPSIBLINGS,
                0,
                0,
                0,
                0,
                Some(parent),
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        let shared = Rc::new(Shared { alive: Cell::new(true), notify });
        // `WM_NCDESTROY` で取り戻す参照を1つ渡す。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(Rc::clone(&shared)) as isize) };
        Ok(BarWindow { hwnd, parent, shared })
    }

    pub fn parent(&self) -> HWND {
        self.parent
    }

    pub fn is_alive(&self) -> bool {
        self.shared.alive.get()
    }

    /// 中身を `pixmap` にして、`rect`（親のクライアント座標。大きさは `pixmap` と同じ）に置いて見せる。
    pub fn show(&self, rect: Rect, pixmap: &Pixmap) -> Result<(), String> {
        assert_eq!((rect.w, rect.h), (pixmap.width(), pixmap.height()), "rect and pixmap sizes differ");
        if !self.is_alive() {
            return Err("the bar window was destroyed".to_string());
        }
        // 文字やバーの間も含めて、範囲の全体で右クリックを受ける。
        present(self.hwnd, &pixmap.hit_testable())?;
        unsafe {
            SetWindowPos(self.hwnd, Some(HWND_TOP), rect.x, rect.y, rect.w, rect.h, SWP_NOACTIVATE | SWP_SHOWWINDOW)
        }
        .map_err(|e| format!("SetWindowPos: {e}"))
    }

    pub fn hide(&self) {
        if self.is_alive() {
            let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
        }
    }
}

impl Drop for BarWindow {
    fn drop(&mut self) {
        if self.is_alive() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

/// `pixmap`（premultiplied の BGRA）をレイヤードウィンドウの中身にする。位置は変えない。
pub fn present(hwnd: HWND, pixmap: &Pixmap) -> Result<(), String> {
    let (width, height) = (pixmap.width(), pixmap.height());
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // 負の高さで、上の行から並ぶ。
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    unsafe {
        let memory = CreateCompatibleDC(None);
        if memory.is_invalid() {
            return Err(format!("CreateCompatibleDC: {}", windows::core::Error::from_thread()));
        }
        let mut bits = std::ptr::null_mut();
        let bitmap = match CreateDIBSection(Some(memory), &info, DIB_RGB_COLORS, &mut bits, None, 0) {
            Ok(bitmap) if !bits.is_null() => bitmap,
            Ok(bitmap) => {
                let _ = DeleteObject(bitmap.into());
                let _ = DeleteDC(memory);
                return Err("CreateDIBSection returned no bits".to_string());
            }
            Err(e) => {
                let _ = DeleteDC(memory);
                return Err(format!("CreateDIBSection: {e}"));
            }
        };
        let source = pixmap.bgra();
        std::ptr::copy_nonoverlapping(source.as_ptr(), bits as *mut u8, source.len());
        let old = SelectObject(memory, bitmap.into());
        let size = SIZE { cx: width, cy: height };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let result = UpdateLayeredWindow(
            hwnd,
            None,
            None,
            Some(&size),
            Some(memory),
            Some(&origin),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(memory, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        result.map_err(|e| format!("UpdateLayeredWindow: {e}"))
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Shared;
    match msg {
        WM_CONTEXTMENU => {
            // 既定の処理に流すと親（タスクバー）へ送られ、タスクバーのメニューが出る。
            if let Some(shared) = unsafe { ptr.as_ref() } {
                let notify = shared.notify;
                let _ = unsafe { PostMessageW(Some(notify.host), notify.context_menu, WPARAM(0), lparam) };
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if let Some(shared) = unsafe { ptr.as_ref() } {
                let notify = shared.notify;
                let _ =
                    unsafe { PostMessageW(Some(notify.host), notify.left_click, WPARAM(hwnd.0 as usize), LPARAM(0)) };
            }
            return LRESULT(0);
        }
        // 既定の処理は親（タスクバー）に尋ね、タスクバーが前面になる。
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        _ => {}
    }
    if msg == WM_NCDESTROY && !ptr.is_null() {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        let shared = unsafe { Rc::from_raw(ptr) };
        shared.alive.set(false);
        // エクスプローラーの再起動でも届く。追従を確かめられるように、コンソールに書く。
        println!("{} bar window destroyed", crate::time::local_clock());
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
