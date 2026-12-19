//! 右クリックのメニューの項目を自前で描く（オーナードロー）。標準のメニューは、Windows のダークモードの下で
//! 選択行が白地に薄い灰色になり見分けにくいので、選択行をシステムの選択色で塗る。
//!
//! - 項目のデータ（`ItemData`）は `Box` に入れて `OwnerDrawnMenu` が持ち、そのアドレスを `itemData` として渡す。
//! - `OwnerDrawnMenu` の `Drop` は、先にメニューを壊してから、項目のデータとフォントを捨てる。
//! - メニューのオーナーのウィンドウは、`WM_MEASUREITEM`・`WM_DRAWITEM` で `on_measure_item`・`on_draw_item` を
//!   呼ぶ。どちらもメニューの表示中に再入して届くので、`itemData` を共有参照で読むだけにする。

use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    COLOR_3DHIGHLIGHT, COLOR_3DSHADOW, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_MENU,
    COLOR_MENUTEXT, CreateFontIndirectW, DEFAULT_GUI_FONT, DT_CALCRECT, DT_HIDEPREFIX, DT_SINGLELINE, DT_VCENTER,
    DeleteObject, DrawTextW, FillRect, GetDC, GetStockObject, GetSysColor, GetSysColorBrush, HDC, HFONT,
    MONITOR_DEFAULTTONEAREST, MonitorFromPoint, ReleaseDC, RestoreDC, SYS_COLOR_INDEX, SaveDC, SelectObject, SetBkMode,
    SetTextColor, TRANSPARENT,
};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_GRAYED, ODS_NOACCEL, ODS_SELECTED, ODT_MENU,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI, SystemParametersInfoForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyMenu, HMENU, MF_OWNERDRAW, MF_SEPARATOR, NONCLIENTMETRICSW,
    SPI_GETNONCLIENTMETRICS,
};
use windows::core::PCWSTR;

use crate::layout::scale;

// 寸法（96 DPI 基準。メニューを出すモニターの DPI で換算する）。
/// 文字の左の余白（標準のメニューのチェックマークの欄と同じくらい空ける）。
const TEXT_LEFT: i32 = 26;
const TEXT_RIGHT: i32 = 8;
const TEXT_PAD_Y: i32 = 4;
const SEPARATOR_HEIGHT: i32 = 9;
const SEPARATOR_PAD_X: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Command,
    Separator,
}

/// 項目1つ分の描画の材料（`itemData` が指す）。
struct ItemData {
    kind: Kind,
    /// 表示の文字列（NUL なし）。
    text: Vec<u16>,
    /// `OwnerDrawnMenu` の `font`（メニューを壊すまで残る）。
    font: HFONT,
    dpi: u32,
}

/// メニューのフォント（その DPI の `lfMenuFont`）。作れなければ既定の GUI フォントを借りる（借りたものは消さない）。
struct MenuFont {
    font: HFONT,
    owned: bool,
}

impl MenuFont {
    fn new(dpi: u32) -> Self {
        let mut metrics =
            NONCLIENTMETRICSW { cbSize: std::mem::size_of::<NONCLIENTMETRICSW>() as u32, ..Default::default() };
        let read = unsafe {
            SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some((&mut metrics as *mut NONCLIENTMETRICSW).cast::<c_void>()),
                0,
                dpi,
            )
        };
        if read.is_ok() {
            let font = unsafe { CreateFontIndirectW(&metrics.lfMenuFont) };
            if !font.is_invalid() {
                return Self { font, owned: true };
            }
        }
        Self { font: HFONT(unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0), owned: false }
    }
}

impl Drop for MenuFont {
    fn drop(&mut self) {
        if self.owned {
            let _ = unsafe { DeleteObject(self.font.into()) };
        }
    }
}

/// 画面の点があるモニターの DPI。読めなければ 96。
fn dpi_at(point: POINT) -> u32 {
    let monitor = unsafe { MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST) };
    let (mut x, mut y) = (0u32, 0u32);
    match unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y) } {
        Ok(()) if x > 0 => x,
        _ => 96,
    }
}

/// 項目を自前で描くポップアップメニュー。表示している間（`TrackPopupMenu` から戻るまで）は、項目を足したり、
/// この値を壊したりしない。
pub struct OwnerDrawnMenu {
    menu: HMENU,
    /// 項目のアドレスをメニューの `itemData` に渡すので、`Vec` が伸びても中身が動かないよう `Box` に入れる。
    items: Vec<Box<ItemData>>,
    font: MenuFont,
    dpi: u32,
}

impl OwnerDrawnMenu {
    /// 画面の `point` に出すメニュー（その位置のモニターの DPI で描く）。
    pub fn new(point: POINT) -> windows::core::Result<Self> {
        let menu = unsafe { CreatePopupMenu()? };
        let dpi = dpi_at(point);
        Ok(Self { menu, items: Vec::new(), font: MenuFont::new(dpi), dpi })
    }

    pub fn handle(&self) -> HMENU {
        self.menu
    }

    /// 項目のデータを作り、そのアドレスを返す。
    fn push(&mut self, kind: Kind, label: &str) -> PCWSTR {
        let data =
            Box::new(ItemData { kind, text: label.encode_utf16().collect(), font: self.font.font, dpi: self.dpi });
        let address = PCWSTR(&*data as *const ItemData as *const u16);
        self.items.push(data);
        address
    }

    /// 項目を足す（足せなければ、その項目が出ないだけ）。
    pub fn append(&mut self, id: u32, label: &str) {
        let data = self.push(Kind::Command, label);
        let _ = unsafe { AppendMenuW(self.menu, MF_OWNERDRAW, id as usize, data) };
    }

    pub fn append_separator(&mut self) {
        let data = self.push(Kind::Separator, "");
        let _ = unsafe { AppendMenuW(self.menu, MF_OWNERDRAW | MF_SEPARATOR, 0, data) };
    }
}

impl Drop for OwnerDrawnMenu {
    fn drop(&mut self) {
        // メニューを先に壊す（項目のデータとフォントは、この後にフィールドとして捨てられる）。
        let _ = unsafe { DestroyMenu(self.menu) };
    }
}

/// 項目の大きさ（px）。`text` は文字の幅と高さ（`DrawTextW` の `DT_CALCRECT`）。システムはこの幅に固定の幅を足して描かせる。
fn item_size(kind: Kind, text: (i32, i32), dpi: u32) -> (u32, u32) {
    let (width, height) = match kind {
        Kind::Separator => (0, scale(SEPARATOR_HEIGHT, dpi)),
        Kind::Command => (scale(TEXT_LEFT, dpi) + text.0 + scale(TEXT_RIGHT, dpi), text.1 + 2 * scale(TEXT_PAD_Y, dpi)),
    };
    (width.max(0) as u32, height.max(0) as u32)
}

/// 項目の状態で決める色（システム色）。
#[derive(Debug, PartialEq, Eq)]
struct ItemColors {
    background: SYS_COLOR_INDEX,
    text: SYS_COLOR_INDEX,
}

fn item_colors(selected: bool, grayed: bool) -> ItemColors {
    let background = if selected { COLOR_HIGHLIGHT } else { COLOR_MENU };
    let text = if grayed {
        COLOR_GRAYTEXT
    } else if selected {
        COLOR_HIGHLIGHTTEXT
    } else {
        COLOR_MENUTEXT
    };
    ItemColors { background, text }
}

/// 描くときと同じフォントで、文字の幅と高さを測る。
unsafe fn measure_text(hwnd: HWND, data: &ItemData) -> (i32, i32) {
    unsafe {
        let hdc = GetDC(Some(hwnd));
        let old = SelectObject(hdc, data.font.into());
        let mut text = data.text.clone();
        let mut rect = RECT::default();
        DrawTextW(hdc, &mut text, &mut rect, DT_CALCRECT | DT_SINGLELINE);
        SelectObject(hdc, old);
        ReleaseDC(Some(hwnd), hdc);
        (rect.right - rect.left, rect.bottom - rect.top)
    }
}

/// `WM_MEASUREITEM`。このモジュールの項目なら大きさを埋めて `true`。
///
/// # Safety
/// `lparam` は `WM_MEASUREITEM` の `MEASUREITEMSTRUCT` へのポインタで、`ODT_MENU` の項目の `itemData` は
/// `OwnerDrawnMenu` が作った `ItemData` であること（自前で描くメニューは、このモジュールでしか作らない）。
pub unsafe fn on_measure_item(hwnd: HWND, lparam: LPARAM) -> bool {
    let measure = unsafe { &mut *(lparam.0 as *mut MEASUREITEMSTRUCT) };
    if measure.CtlType != ODT_MENU || measure.itemData == 0 {
        return false;
    }
    let data = unsafe { &*(measure.itemData as *const ItemData) };
    let text = match data.kind {
        Kind::Separator => (0, 0),
        Kind::Command => unsafe { measure_text(hwnd, data) },
    };
    let (width, height) = item_size(data.kind, text, data.dpi);
    measure.itemWidth = width;
    measure.itemHeight = height;
    #[cfg(test)]
    test_support::count_measure();
    true
}

/// `WM_DRAWITEM`。このモジュールの項目なら描いて `true`。
///
/// # Safety
/// `lparam` は `WM_DRAWITEM` の `DRAWITEMSTRUCT` へのポインタで、`ODT_MENU` の項目の `itemData` は
/// `OwnerDrawnMenu` が作った `ItemData` であること。
pub unsafe fn on_draw_item(lparam: LPARAM) -> bool {
    let draw = unsafe { &*(lparam.0 as *const DRAWITEMSTRUCT) };
    if draw.CtlType != ODT_MENU || draw.itemData == 0 {
        return false;
    }
    let data = unsafe { &*(draw.itemData as *const ItemData) };
    // 変えた DC の状態（文字色・背景の描き方・選んだフォント）を戻す（WM_DRAWITEM の決まり）。
    let saved = unsafe { SaveDC(draw.hDC) };
    unsafe { paint(data, draw.hDC, draw.rcItem, draw.itemState.0) };
    if saved != 0 {
        let _ = unsafe { RestoreDC(draw.hDC, saved) };
    }
    #[cfg(test)]
    test_support::count_draw();
    true
}

/// 項目を `rect` に描く。
unsafe fn paint(data: &ItemData, hdc: HDC, rect: RECT, state: u32) {
    let dpi = data.dpi;
    let selected = state & ODS_SELECTED.0 != 0 && data.kind == Kind::Command;
    let grayed = state & (ODS_GRAYED.0 | ODS_DISABLED.0) != 0;
    let colors = item_colors(selected, grayed);
    unsafe {
        FillRect(hdc, &rect, GetSysColorBrush(colors.background));
        match data.kind {
            Kind::Separator => {
                // 影と明るい線の2本（太さは DPI で換算）。
                let thickness = scale(1, dpi);
                let middle = (rect.top + rect.bottom) / 2;
                let pad = scale(SEPARATOR_PAD_X, dpi);
                for (top, color) in [(middle - thickness, COLOR_3DSHADOW), (middle, COLOR_3DHIGHLIGHT)] {
                    let line = RECT { left: rect.left + pad, top, right: rect.right - pad, bottom: top + thickness };
                    FillRect(hdc, &line, GetSysColorBrush(color));
                }
            }
            Kind::Command => {
                SetBkMode(hdc, TRANSPARENT);
                SetTextColor(hdc, COLORREF(GetSysColor(colors.text)));
                SelectObject(hdc, data.font.into());
                let mut text_rect = RECT {
                    left: rect.left + scale(TEXT_LEFT, dpi),
                    top: rect.top,
                    right: rect.right - scale(TEXT_RIGHT, dpi),
                    bottom: rect.bottom,
                };
                let mut flags = DT_SINGLELINE | DT_VCENTER;
                if state & ODS_NOACCEL.0 != 0 {
                    flags |= DT_HIDEPREFIX;
                }
                let mut text = data.text.clone();
                DrawTextW(hdc, &mut text, &mut text_rect, flags);
            }
        }
    }
}

#[cfg(test)]
pub mod test_support {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static MEASURED: AtomicUsize = AtomicUsize::new(0);
    static DRAWN: AtomicUsize = AtomicUsize::new(0);

    pub(super) fn count_measure() {
        MEASURED.fetch_add(1, Ordering::SeqCst);
    }

    pub(super) fn count_draw() {
        DRAWN.fetch_add(1, Ordering::SeqCst);
    }

    /// これまでに項目を測った回数と描いた回数（実際のメニューが自前で描く経路を通ったかを、前後の差で確かめる）。
    pub fn counts() -> (usize, usize) {
        (MEASURED.load(Ordering::SeqCst), DRAWN.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_follow_selection_and_gray_state() {
        assert_eq!(item_colors(false, false), ItemColors { background: COLOR_MENU, text: COLOR_MENUTEXT });
        assert_eq!(item_colors(true, false), ItemColors { background: COLOR_HIGHLIGHT, text: COLOR_HIGHLIGHTTEXT });
        assert_eq!(item_colors(false, true), ItemColors { background: COLOR_MENU, text: COLOR_GRAYTEXT });
        assert_eq!(item_colors(true, true), ItemColors { background: COLOR_HIGHLIGHT, text: COLOR_GRAYTEXT });
    }

    #[test]
    fn sizes_add_margins_and_scale_with_dpi() {
        assert_eq!(item_size(Kind::Command, (100, 16), 96), ((TEXT_LEFT + 100 + TEXT_RIGHT) as u32, 24));
        assert_eq!(item_size(Kind::Command, (200, 32), 192), ((2 * TEXT_LEFT + 200 + 2 * TEXT_RIGHT) as u32, 48));
        // 区切り線の幅は、ほかの項目に合わせてシステムが決める。
        assert_eq!(item_size(Kind::Separator, (0, 0), 96), (0, SEPARATOR_HEIGHT as u32));
        assert_eq!(item_size(Kind::Separator, (0, 0), 144), (0, 14));
        assert_eq!(item_size(Kind::Command, (0, 0), 96), ((TEXT_LEFT + TEXT_RIGHT) as u32, 2 * TEXT_PAD_Y as u32));
    }
}
