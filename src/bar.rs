//! タスクバーの子にするレイヤードウィンドウ。
//!
//! 位置は `SetWindowPos`（親のクライアント座標）で決め、中身は位置を渡さない `UpdateLayeredWindow` で描く。
//! 親はエクスプローラーのウィンドウなので、エクスプローラーが落ちると親と一緒に外から壊される。
//! そのため壊れたかどうかは、このウィンドウ自身の `WM_NCDESTROY` で知る（HWND は使い回されうるので `IsWindow` に頼らない）。

use std::cell::Cell;
use std::rc::Rc;

use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetWindowLongPtrW, HWND_TOP, RegisterClassExW,
    SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WM_NCDESTROY, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE,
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

/// タスクバーの子のレイヤードウィンドウ。作ったスレッドで使い、壊す。
pub struct BarWindow {
    hwnd: HWND,
    parent: HWND,
    /// ウィンドウがまだ壊れていないか。`WM_NCDESTROY` で false にする。
    alive: Rc<Cell<bool>>,
}

impl BarWindow {
    /// `parent`（タスクバー）の子として、見えない状態で作る。
    pub fn create(instance: HINSTANCE, parent: HWND) -> Result<BarWindow, String> {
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
        let alive = Rc::new(Cell::new(true));
        // `WM_NCDESTROY` で取り戻す参照を1つ渡す。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(Rc::clone(&alive)) as isize) };
        Ok(BarWindow { hwnd, parent, alive })
    }

    pub fn parent(&self) -> HWND {
        self.parent
    }

    pub fn is_alive(&self) -> bool {
        self.alive.get()
    }

    /// 中身を `pixmap` にして、`rect`（親のクライアント座標。大きさは `pixmap` と同じ）に置いて見せる。
    pub fn show(&self, rect: Rect, pixmap: &Pixmap) -> Result<(), String> {
        assert_eq!((rect.w, rect.h), (pixmap.width(), pixmap.height()), "rect and pixmap sizes differ");
        if !self.is_alive() {
            return Err("the bar window was destroyed".to_string());
        }
        present(self.hwnd, pixmap)?;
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
fn present(hwnd: HWND, pixmap: &Pixmap) -> Result<(), String> {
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
    if msg == WM_NCDESTROY {
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Cell<bool>;
        if !ptr.is_null() {
            unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
            let alive = unsafe { Rc::from_raw(ptr) };
            alive.set(false);
            // エクスプローラーの再起動でも届く。追従を確かめられるように、コンソールに書く。
            println!("{} bar window destroyed", crate::time::local_clock());
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
