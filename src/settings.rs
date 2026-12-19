//! 設定のダイアログ（リソース `res/settings.rc`。モードレスで、同時に1つだけ）。
//!
//! 寿命: 常駐のウィンドウが `SettingsWindow` を持つ。閉じる（OK の成功・キャンセル・×・Esc）ときは、その場で壊さず
//! `on_close` を呼ぶ（常駐のウィンドウへ閉じる要求を投げる）。常駐のウィンドウがそれを受けて `SettingsWindow` を捨て、
//! `Drop` がウィンドウを壊す。ダイアログ自身はモーダル（メッセージボックスなど）を出さない（誤りはダイアログの中の文字）。
//!
//! 文言は表示の言語に合わせて `WM_INITDIALOG` で入れる。画面の値と設定の間の変換（`form_of`・`config_of`）と
//! タスクバーの選択肢（`taskbar_items`）は、ウィンドウを使わない関数にしてある。

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetMonitorInfoW, GetTextExtentPoint32W, HFONT, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    ReleaseDC, SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    BM_GETCHECK, BM_SETCHECK, BN_CLICKED, CB_ADDSTRING, CB_GETCOUNT, CB_GETCURSEL, CB_GETLBTEXT, CB_GETLBTEXTLEN,
    CB_SETCURSEL, CB_SETDROPPEDWIDTH, CreateDialogParamW, DestroyWindow, GetDlgItem, GetWindowLongPtrW, GetWindowRect,
    HWND_TOP, IsDialogMessageW, IsWindow, MSG, PostMessageW, SM_CXVSCROLL, SW_SHOW, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow,
    WINDOW_LONG_PTR_INDEX, WM_APP, WM_CLOSE, WM_COMMAND, WM_DPICHANGED, WM_GETFONT, WM_INITDIALOG, WM_NCDESTROY,
};
use windows::core::PCWSTR;

use crate::config::{BarToggles, Config, TaskbarChoice};
use crate::lang::{Language, LanguageSetting, Text, fill, text};
use crate::poller::ServiceId;
use crate::taskbar::Monitor;
use crate::view::Toggles;

include!(concat!(env!("OUT_DIR"), "/resource_ids.rs"));

/// `IDOK`・`IDCANCEL`（`WM_COMMAND` の ID）。
const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
/// DPI が変わった後（既定の処理がダイアログを伸縮し終えてから）、一覧の幅を合わせ直す。
const WM_APP_FIT_LISTS: u32 = WM_APP + 1;
/// ダイアログの `DWLP_USER`（`DWLP_MSGRESULT`・`DWLP_DLGPROC` の後。どちらもポインタの大きさ）。
const DWLP_USER: WINDOW_LONG_PTR_INDEX = WINDOW_LONG_PTR_INDEX((2 * size_of::<isize>()) as i32);

/// サービスの行（表示の順）: サービス、名前、名前のラベル、5時間枠・週間枠のチェックボックス。
const BAR_ROWS: [(ServiceId, &str, i32, i32, i32); 3] = [
    (ServiceId::Claude, "Claude", IDC_CLAUDE_LABEL, IDC_CLAUDE_FIVE_HOUR, IDC_CLAUDE_WEEKLY),
    (ServiceId::Codex, "Codex", IDC_CODEX_LABEL, IDC_CODEX_FIVE_HOUR, IDC_CODEX_WEEKLY),
    (ServiceId::Muse, "Muse Code", IDC_MUSE_LABEL, IDC_MUSE_FIVE_HOUR, IDC_MUSE_WEEKLY),
];

/// 表示の言語の選択肢（一覧の順）。
pub const LANGUAGE_CHOICES: [LanguageSetting; 3] = [LanguageSetting::Auto, LanguageSetting::Ja, LanguageSetting::En];

/// 表示の言語の選択肢の文言（日本語・English は、どの言語でもその言語の名前で出す）。
fn language_label(language: Language, setting: LanguageSetting) -> &'static str {
    match setting {
        LanguageSetting::Auto => text(language, Text::LanguageAuto),
        LanguageSetting::Ja => "日本語",
        LanguageSetting::En => "English",
    }
}

/// 表示するタスクバーの選択肢。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskbarItem {
    pub choice: TaskbarChoice,
    pub label: String,
}

/// 表示するタスクバーの選択肢: メインだけ、全て、つながっているモニター（`connected` の順、同じ識別子は1つ）、
/// 続いて `chosen` のモニターがつながっていなければ、それを「未接続」として残す。
pub fn taskbar_items(language: Language, chosen: &TaskbarChoice, connected: &[Monitor]) -> Vec<TaskbarItem> {
    let mut items = vec![
        TaskbarItem { choice: TaskbarChoice::Main, label: text(language, Text::TaskbarMain).to_string() },
        TaskbarItem { choice: TaskbarChoice::All, label: text(language, Text::TaskbarAll).to_string() },
    ];
    for monitor in connected {
        let choice = TaskbarChoice::Monitor(monitor.id.clone());
        if items.iter().any(|item| item.choice == choice) {
            continue;
        }
        let what = format!("{} ({})", monitor.description, monitor.name);
        items.push(TaskbarItem { choice, label: fill(text(language, Text::TaskbarMonitor), &what) });
    }
    if let TaskbarChoice::Monitor(id) = chosen
        && !items.iter().any(|item| &item.choice == chosen)
    {
        items.push(TaskbarItem { choice: chosen.clone(), label: fill(text(language, Text::TaskbarDisconnected), id) });
    }
    items
}

/// ダイアログのコントロールの値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Form {
    pub bars: BarToggles,
    /// 表示するタスクバーの一覧で選んだ位置。
    pub taskbar: usize,
    /// 表示の言語の一覧（`LANGUAGE_CHOICES`）で選んだ位置。
    pub language: usize,
    pub check_updates: bool,
    /// Windows の起動時に起動する（設定ファイルには持たない）。
    pub autostart: bool,
}

/// `config` をダイアログに入れるときの値（`items` は `taskbar_items` で `config.taskbar` から作ったもの）。
/// `autostart` は今の自動起動の登録の状態。
pub fn form_of(config: &Config, items: &[TaskbarItem], autostart: bool) -> Form {
    Form {
        bars: config.bars,
        taskbar: items.iter().position(|item| item.choice == config.taskbar).unwrap_or(0),
        language: LANGUAGE_CHOICES.iter().position(|&setting| setting == config.language).unwrap_or(0),
        check_updates: config.check_updates,
        autostart,
    }
}

/// ダイアログの値から作る設定（自動起動は含まない）。一覧の範囲の外の位置（何も選ばれていないなど）は、`base` の値のまま。
pub fn config_of(base: &Config, form: &Form, items: &[TaskbarItem]) -> Config {
    Config {
        bars: form.bars,
        taskbar: items.get(form.taskbar).map_or_else(|| base.taskbar.clone(), |item| item.choice.clone()),
        language: LANGUAGE_CHOICES.get(form.language).copied().unwrap_or(base.language),
        check_updates: form.check_updates,
    }
}

/// OK で呼ぶ（保存と反映）。2つ目は自動起動の変更（開いたときから変えたときだけ `Some`）。
/// 失敗したら、ダイアログに出す文を返す。
pub type OnOk = Box<dyn Fn(Config, Option<bool>) -> Result<(), String>>;

/// 自動起動の変更: 開いたときの状態 `initial` から変えたときだけ `Some(新しい状態)`。
pub fn autostart_change(initial: bool, form: &Form) -> Option<bool> {
    (form.autostart != initial).then_some(form.autostart)
}
/// 閉じるとき（常駐のウィンドウへ閉じる要求を投げる）。
pub type OnClose = Box<dyn Fn()>;

thread_local! {
    /// 今の設定のダイアログ（メッセージループが `IsDialogMessageW` に通す。無ければ 0）。`WM_NCDESTROY` で消す。
    static ACTIVE: Cell<isize> = const { Cell::new(0) };
    /// `WM_INITDIALOG` でウィンドウに結び付けたコンテキスト（作れなかったときに、解放の担い手を見分ける）。
    static ATTACHED: Cell<isize> = const { Cell::new(0) };
}

/// ダイアログのコンテキスト（`DWLP_USER`。`WM_NCDESTROY` で解放）。
struct Ctx {
    base: Config,
    items: Vec<TaskbarItem>,
    language: Language,
    /// 開いたときの自動起動の登録の状態。
    autostart: bool,
    on_ok: OnOk,
    on_close: OnClose,
    /// 閉じる要求を出した（二重に出さず、その後の OK も受けない）。
    closing: Cell<bool>,
}

/// ウィンドウの `Ctx` を共有参照で取り出す（まだ・もう無ければ `None`）。
fn ctx_ref<'a>(dialog: HWND) -> Option<&'a Ctx> {
    unsafe { (GetWindowLongPtrW(dialog, DWLP_USER) as *const Ctx).as_ref() }
}

/// 設定のダイアログ。`Drop` でウィンドウを壊す（まだあれば）。
pub struct SettingsWindow {
    hwnd: HWND,
}

impl SettingsWindow {
    /// ダイアログを作り、`near`（画面の座標）のあるモニターの中央に出す。`base` は開いたときの設定、
    /// `autostart` は開いたときの自動起動の登録の状態で、`connected` はつながっているモニター。
    /// OK で `on_ok` を呼び、閉じるときに `on_close` を呼ぶ。
    pub fn create(
        base: Config,
        autostart: bool,
        connected: &[Monitor],
        language: Language,
        near: POINT,
        on_ok: OnOk,
        on_close: OnClose,
    ) -> Result<SettingsWindow, String> {
        let items = taskbar_items(language, &base.taskbar, connected);
        let ctx = Ctx { base, items, language, autostart, on_ok, on_close, closing: Cell::new(false) };
        let raw = Box::into_raw(Box::new(ctx));
        ATTACHED.with(|attached| attached.set(0));
        let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let created = unsafe {
            CreateDialogParamW(
                Some(instance.into()),
                PCWSTR(std::ptr::without_provenance(IDD_SETTINGS as usize)),
                None,
                Some(dialog_proc),
                LPARAM(raw as isize),
            )
        };
        let hwnd = match created {
            Ok(hwnd) => hwnd,
            Err(e) => {
                // WM_INITDIALOG に届く前に作れなかったなら、コンテキストはウィンドウに結び付いていないので、ここで解放する
                // （届いていれば、ウィンドウの破棄の WM_NCDESTROY が解放する）。
                if ATTACHED.with(Cell::get) != raw as isize {
                    drop(unsafe { Box::from_raw(raw) });
                }
                return Err(format!("CreateDialogParamW: {e}"));
            }
        };
        center_on_monitor(hwnd, near);
        let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        let _ = unsafe { SetForegroundWindow(hwnd) };
        Ok(SettingsWindow { hwnd })
    }

    /// 前に出す（開いているときに、もう一度開こうとしたとき）。
    pub fn bring_to_front(&self) {
        let _ = unsafe { ShowWindow(self.hwnd, SW_SHOW) };
        let _ = unsafe { SetForegroundWindow(self.hwnd) };
    }

    #[cfg(test)]
    fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

/// メッセージループ: 設定のダイアログ宛てのメッセージを `IsDialogMessageW` に通す（Tab・アクセスキー・Enter・Esc）。
/// 処理したら true（呼び出し側は `TranslateMessage` に通さない）。
pub fn is_dialog_message(msg: &MSG) -> bool {
    let raw = ACTIVE.with(Cell::get);
    raw != 0 && unsafe { IsDialogMessageW(HWND(raw as *mut _), msg) }.as_bool()
}

/// `near` のあるモニターの作業領域の中央に置く。先にそのモニターへ動かし（DPI が違えば、ダイアログが伸縮する）、
/// 伸縮した後の大きさで中央を決める。
fn center_on_monitor(dialog: HWND, near: POINT) {
    let monitor = unsafe { MonitorFromPoint(near, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return;
    }
    let work = info.rcWork;
    let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
    let _ = unsafe { SetWindowPos(dialog, Some(HWND_TOP), work.left, work.top, 0, 0, flags) };
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(dialog, &mut rect) }.is_err() {
        return;
    }
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    let x = work.left + ((work.right - work.left - width) / 2).max(0);
    let y = work.top + ((work.bottom - work.top - height) / 2).max(0);
    let _ = unsafe { SetWindowPos(dialog, Some(HWND_TOP), x, y, 0, 0, flags) };
}

fn item(dialog: HWND, id: i32) -> Option<HWND> {
    unsafe { GetDlgItem(Some(dialog), id) }.ok()
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

fn set_text(dialog: HWND, id: i32, value: &str) {
    if let Some(control) = item(dialog, id) {
        let value = wide(value);
        let _ = unsafe { SetWindowTextW(control, PCWSTR(value.as_ptr())) };
    }
}

fn set_check(dialog: HWND, id: i32, on: bool) {
    if let Some(control) = item(dialog, id) {
        unsafe { SendMessageW(control, BM_SETCHECK, Some(WPARAM(usize::from(on))), None) };
    }
}

fn get_check(dialog: HWND, id: i32) -> bool {
    // BST_CHECKED = 1
    item(dialog, id).is_some_and(|control| unsafe { SendMessageW(control, BM_GETCHECK, None, None) }.0 == 1)
}

/// 一覧に `labels` を入れ、`selected` を選ぶ。
fn fill_combo<'a>(dialog: HWND, id: i32, labels: impl IntoIterator<Item = &'a str>, selected: usize) {
    let Some(combo) = item(dialog, id) else { return };
    for label in labels {
        let label = wide(label);
        unsafe { SendMessageW(combo, CB_ADDSTRING, None, Some(LPARAM(label.as_ptr() as isize))) };
    }
    unsafe { SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(selected)), None) };
}

/// 一覧で選んだ位置。何も選ばれていなければ `usize::MAX`（`config_of` が元の値を使う）。
fn combo_index(dialog: HWND, id: i32) -> usize {
    item(dialog, id).map_or(usize::MAX, |combo| {
        usize::try_from(unsafe { SendMessageW(combo, CB_GETCURSEL, None, None) }.0).unwrap_or(usize::MAX)
    })
}

/// `control` のフォントで `value` を書いたときの幅（ピクセル）。
fn text_width(control: HWND, value: &str) -> i32 {
    let font = HFONT(unsafe { SendMessageW(control, WM_GETFONT, None, None) }.0 as *mut _);
    let dc = unsafe { GetDC(Some(control)) };
    let old = unsafe { SelectObject(dc, font.into()) };
    let value: Vec<u16> = value.encode_utf16().collect();
    let mut size = SIZE::default();
    let _ = unsafe { GetTextExtentPoint32W(dc, &value, &mut size) };
    unsafe { SelectObject(dc, old) };
    unsafe { ReleaseDC(Some(control), dc) };
    size.cx
}

/// 一覧の項目の文。
fn combo_text(combo: HWND, index: usize) -> String {
    let length = unsafe { SendMessageW(combo, CB_GETLBTEXTLEN, Some(WPARAM(index)), None) }.0;
    let Ok(length) = usize::try_from(length) else { return String::new() };
    let mut buffer = vec![0u16; length + 1];
    unsafe { SendMessageW(combo, CB_GETLBTEXT, Some(WPARAM(index)), Some(LPARAM(buffer.as_mut_ptr() as isize))) };
    String::from_utf16_lossy(&buffer[..length])
}

/// 開いた一覧の幅を、いちばん長い項目が収まる幅にする（モニターの説明や識別子は長いことがある）。
fn fit_dropped_width(combo: HWND) {
    let count = usize::try_from(unsafe { SendMessageW(combo, CB_GETCOUNT, None, None) }.0).unwrap_or(0);
    let widest = (0..count).map(|index| text_width(combo, &combo_text(combo, index))).max().unwrap_or(0);
    let dpi = unsafe { GetDpiForWindow(combo) };
    let margin = unsafe { GetSystemMetricsForDpi(SM_CXVSCROLL, dpi) } + 8 * dpi as i32 / 96;
    unsafe { SendMessageW(combo, CB_SETDROPPEDWIDTH, Some(WPARAM((widest + margin).max(0) as usize)), None) };
}

fn fit_lists(dialog: HWND) {
    for id in [IDC_TASKBAR, IDC_LANGUAGE] {
        if let Some(combo) = item(dialog, id) {
            fit_dropped_width(combo);
        }
    }
}

/// 文言と値を入れる。
fn load(dialog: HWND, ctx: &Ctx) {
    let language = ctx.language;
    let say = |key| text(language, key);
    let title = wide(say(Text::SettingsTitle));
    let _ = unsafe { SetWindowTextW(dialog, PCWSTR(title.as_ptr())) };
    set_text(dialog, IDC_BARS_GROUP, say(Text::BarsGroup));
    let form = form_of(&ctx.base, &ctx.items, ctx.autostart);
    for (service, name, label, five_hour, weekly) in BAR_ROWS {
        let toggles = form.bars.of(service);
        set_text(dialog, label, name);
        set_text(dialog, five_hour, say(Text::FiveHour));
        set_text(dialog, weekly, say(Text::Weekly));
        set_check(dialog, five_hour, toggles.five_hour);
        set_check(dialog, weekly, toggles.weekly);
    }
    set_text(dialog, IDC_TASKBAR_LABEL, say(Text::TaskbarLabel));
    fill_combo(dialog, IDC_TASKBAR, ctx.items.iter().map(|item| item.label.as_str()), form.taskbar);
    set_text(dialog, IDC_LANGUAGE_LABEL, say(Text::LanguageLabel));
    fill_combo(dialog, IDC_LANGUAGE, LANGUAGE_CHOICES.map(|setting| language_label(language, setting)), form.language);
    set_text(dialog, IDC_AUTOSTART, say(Text::Autostart));
    set_check(dialog, IDC_AUTOSTART, form.autostart);
    set_text(dialog, IDC_CHECK_UPDATES, say(Text::CheckUpdates));
    set_check(dialog, IDC_CHECK_UPDATES, form.check_updates);
    set_text(dialog, ID_OK, say(Text::Ok));
    set_text(dialog, ID_CANCEL, say(Text::Cancel));
    set_text(dialog, IDC_VERSION, &version_label());
    fit_lists(dialog);
}

/// ダイアログの左下に出すバージョン（言語で変えない）。
fn version_label() -> String {
    format!("NORN v{}", crate::update::CURRENT)
}

/// コントロールの値を読む。
fn read_form(dialog: HWND) -> Form {
    let toggles =
        |five_hour, weekly| Toggles { five_hour: get_check(dialog, five_hour), weekly: get_check(dialog, weekly) };
    let [claude, codex, muse] = BAR_ROWS.map(|(_, _, _, five_hour, weekly)| toggles(five_hour, weekly));
    Form {
        bars: BarToggles { claude, codex, muse },
        taskbar: combo_index(dialog, IDC_TASKBAR),
        language: combo_index(dialog, IDC_LANGUAGE),
        check_updates: get_check(dialog, IDC_CHECK_UPDATES),
        autostart: get_check(dialog, IDC_AUTOSTART),
    }
}

/// 閉じる要求を1回だけ出す。
fn request_close(dialog: HWND) {
    let Some(ctx) = ctx_ref(dialog) else { return };
    if !ctx.closing.replace(true) {
        (ctx.on_close)();
    }
}

/// OK: 値を読んで `on_ok` を呼ぶ。成功したら閉じ、失敗したら理由をダイアログに出して開いたままにする。
fn press_ok(dialog: HWND) {
    let Some(ctx) = ctx_ref(dialog) else { return };
    if ctx.closing.get() {
        return;
    }
    let form = read_form(dialog);
    let config = config_of(&ctx.base, &form, &ctx.items);
    // `on_ok` はメッセージを処理しながら待たない（保存と反映だけ）。閉じる要求は投げるだけなので、ここで
    // ウィンドウは壊れない。
    match (ctx.on_ok)(config, autostart_change(ctx.autostart, &form)) {
        Ok(()) => request_close(dialog),
        Err(message) => set_text(dialog, IDC_ERROR, &message),
    }
}

unsafe extern "system" fn dialog_proc(dialog: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> isize {
    match msg {
        WM_INITDIALOG => {
            let raw = lparam.0 as *mut Ctx;
            unsafe { SetWindowLongPtrW(dialog, DWLP_USER, raw as isize) };
            ATTACHED.with(|attached| attached.set(raw as isize));
            if let Some(ctx) = ctx_ref(dialog) {
                load(dialog, ctx);
            }
            ACTIVE.with(|active| active.set(dialog.0 as isize));
            1
        }
        WM_COMMAND => {
            let id = (wparam.0 & 0xffff) as i32;
            let code = ((wparam.0 >> 16) & 0xffff) as u32;
            if code == BN_CLICKED || code == 0 {
                match id {
                    ID_OK => {
                        press_ok(dialog);
                        return 1;
                    }
                    ID_CANCEL => {
                        request_close(dialog);
                        return 1;
                    }
                    _ => {}
                }
            }
            0
        }
        WM_CLOSE => {
            request_close(dialog);
            1
        }
        WM_DPICHANGED => {
            // 既定の処理（ダイアログの伸縮）の後に、一覧の幅を合わせ直す。
            let _ = unsafe { PostMessageW(Some(dialog), WM_APP_FIT_LISTS, WPARAM(0), LPARAM(0)) };
            0
        }
        WM_APP_FIT_LISTS => {
            fit_lists(dialog);
            1
        }
        WM_NCDESTROY => {
            let raw = unsafe { GetWindowLongPtrW(dialog, DWLP_USER) } as *mut Ctx;
            if !raw.is_null() {
                unsafe { SetWindowLongPtrW(dialog, DWLP_USER, 0) };
                drop(unsafe { Box::from_raw(raw) });
            }
            if ACTIVE.with(Cell::get) == dialog.0 as isize {
                ACTIVE.with(|active| active.set(0));
            }
            0
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui_lock::lock_gui_resource_tests;
    use std::cell::RefCell;
    use std::rc::Rc;
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetClientRect, GetSystemMetrics, PM_REMOVE, PeekMessageW, SM_CXMENUCHECK, TranslateMessage,
    };

    fn monitor(id: &str, name: &str) -> Monitor {
        Monitor { id: id.to_string(), name: name.to_string(), description: "Generic PnP Monitor".to_string() }
    }

    #[test]
    fn taskbar_items_list_connected_monitors_once() {
        let connected = [monitor("A", r"\\.\DISPLAY1"), monitor("B", r"\\.\DISPLAY2"), monitor("A", r"\\.\DISPLAY1")];
        let items = taskbar_items(Language::Ja, &TaskbarChoice::Main, &connected);
        let choices: Vec<_> = items.iter().map(|item| item.choice.clone()).collect();
        assert_eq!(
            choices,
            vec![
                TaskbarChoice::Main,
                TaskbarChoice::All,
                TaskbarChoice::Monitor("A".into()),
                TaskbarChoice::Monitor("B".into())
            ]
        );
        assert_eq!(items[0].label, "メインのタスクバーだけ");
        assert_eq!(items[3].label, r"モニター: Generic PnP Monitor (\\.\DISPLAY2)");
    }

    #[test]
    fn disconnected_chosen_monitor_is_kept_last() {
        let chosen = TaskbarChoice::Monitor("GONE".into());
        let items = taskbar_items(Language::En, &chosen, &[monitor("A", r"\\.\DISPLAY1")]);
        assert_eq!(items.len(), 4);
        assert_eq!(items[3], TaskbarItem { choice: chosen.clone(), label: "Disconnected monitor: GONE".into() });
        // つながっていれば、未接続として足さない。
        let items = taskbar_items(Language::En, &chosen, &[monitor("GONE", r"\\.\DISPLAY3")]);
        assert_eq!(items.len(), 3);
        assert_eq!(items[2].label, r"Monitor: Generic PnP Monitor (\\.\DISPLAY3)");
    }

    #[test]
    fn form_round_trips_the_config() {
        let config = Config {
            bars: BarToggles {
                claude: Toggles { five_hour: false, weekly: true },
                codex: Toggles { five_hour: true, weekly: false },
                muse: Toggles { five_hour: false, weekly: false },
            },
            taskbar: TaskbarChoice::Monitor("GONE".into()),
            language: LanguageSetting::En,
            check_updates: false,
        };
        let items = taskbar_items(Language::Ja, &config.taskbar, &[monitor("A", "x")]);
        let form = form_of(&config, &items, true);
        assert_eq!((form.taskbar, form.language, form.autostart), (3, 2, true));
        assert_eq!(config_of(&Config::default(), &form, &items), config);
    }

    #[test]
    fn autostart_changes_only_when_toggled() {
        let items = taskbar_items(Language::Ja, &TaskbarChoice::Main, &[]);
        for initial in [false, true] {
            let form = form_of(&Config::default(), &items, initial);
            assert_eq!(autostart_change(initial, &form), None);
            let toggled = Form { autostart: !initial, ..form };
            assert_eq!(autostart_change(initial, &toggled), Some(!initial));
        }
    }

    #[test]
    fn out_of_range_choices_keep_the_base() {
        let base = Config { taskbar: TaskbarChoice::All, language: LanguageSetting::Ja, ..Config::default() };
        let items = taskbar_items(Language::Ja, &base.taskbar, &[]);
        let form =
            Form { bars: BarToggles::ALL, taskbar: usize::MAX, language: 3, check_updates: true, autostart: false };
        let config = config_of(&base, &form, &items);
        assert_eq!((config.taskbar, config.language), (TaskbarChoice::All, LanguageSetting::Ja));
    }

    /// 送られたものを含め、たまっているメッセージを処理する（設定のダイアログ宛ては `is_dialog_message` に通す）。
    fn pump() {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if !is_dialog_message(&msg) {
                let _ = unsafe { TranslateMessage(&msg) };
                unsafe { DispatchMessageW(&msg) };
            }
        }
    }

    /// テストで開いたダイアログと、OK・閉じる要求で受け取ったもの。
    /// OK で渡された設定と自動起動の変更。
    type Saved = Rc<RefCell<Vec<(Config, Option<bool>)>>>;

    struct Opened {
        window: Option<SettingsWindow>,
        saved: Saved,
        closes: Rc<Cell<u32>>,
    }

    impl Opened {
        fn dialog(&self) -> HWND {
            self.window.as_ref().unwrap().hwnd()
        }

        fn click(&self, id: i32) {
            unsafe { SendMessageW(self.dialog(), WM_COMMAND, Some(WPARAM(id as usize)), None) };
            pump();
        }
    }

    fn open(base: Config, language: Language, result: Result<(), String>) -> Opened {
        let saved = Rc::new(RefCell::new(Vec::new()));
        let closes = Rc::new(Cell::new(0));
        let (saved_by_ok, counted) = (Rc::clone(&saved), Rc::clone(&closes));
        let window = SettingsWindow::create(
            base,
            false,
            &[monitor(r"\\?\DISPLAY#TEST#1", r"\\.\DISPLAY9")],
            language,
            POINT { x: 10, y: 10 },
            Box::new(move |config, autostart| {
                saved_by_ok.borrow_mut().push((config, autostart));
                result.clone()
            }),
            Box::new(move || counted.set(counted.get() + 1)),
        )
        .unwrap();
        pump();
        Opened { window: Some(window), saved, closes }
    }

    #[test]
    fn ok_passes_the_edited_settings_and_closes_once() {
        let _guard = lock_gui_resource_tests();
        let opened = open(Config::default(), Language::Ja, Ok(()));
        let dialog = opened.dialog();
        set_check(dialog, IDC_CODEX_WEEKLY, false);
        set_check(dialog, IDC_CHECK_UPDATES, false);
        set_check(dialog, IDC_AUTOSTART, true);
        let taskbar = item(dialog, IDC_TASKBAR).unwrap();
        unsafe { SendMessageW(taskbar, CB_SETCURSEL, Some(WPARAM(2)), None) };
        let language = item(dialog, IDC_LANGUAGE).unwrap();
        unsafe { SendMessageW(language, CB_SETCURSEL, Some(WPARAM(2)), None) };
        opened.click(ID_OK);
        opened.click(ID_OK);
        let saved = opened.saved.borrow().clone();
        assert_eq!(saved.len(), 1, "OK after closing must not save again");
        let expected = Config {
            bars: BarToggles { codex: Toggles { five_hour: true, weekly: false }, ..BarToggles::ALL },
            taskbar: TaskbarChoice::Monitor(r"\\?\DISPLAY#TEST#1".into()),
            language: LanguageSetting::En,
            check_updates: false,
        };
        assert_eq!(saved[0], (expected, Some(true)));
        assert_eq!(opened.closes.get(), 1);
    }

    #[test]
    fn cancel_and_close_do_not_save() {
        let _guard = lock_gui_resource_tests();
        for close in [
            |dialog: HWND| unsafe { SendMessageW(dialog, WM_COMMAND, Some(WPARAM(ID_CANCEL as usize)), None) },
            |dialog: HWND| unsafe { SendMessageW(dialog, WM_CLOSE, None, None) },
        ] {
            let opened = open(Config::default(), Language::En, Ok(()));
            close(opened.dialog());
            pump();
            assert!(opened.saved.borrow().is_empty());
            assert_eq!(opened.closes.get(), 1);
        }
    }

    #[test]
    fn failed_ok_shows_the_reason_and_stays_open() {
        let _guard = lock_gui_resource_tests();
        let opened = open(Config::default(), Language::Ja, Err("保存できません".into()));
        opened.click(ID_OK);
        assert_eq!(opened.closes.get(), 0);
        let error = item(opened.dialog(), IDC_ERROR).unwrap();
        let mut buffer = [0u16; 64];
        let length = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(error, &mut buffer) } as usize;
        assert_eq!(String::from_utf16_lossy(&buffer[..length]), "保存できません");
    }

    #[test]
    fn dropping_the_window_destroys_the_dialog() {
        let _guard = lock_gui_resource_tests();
        let mut opened = open(Config::default(), Language::Ja, Ok(()));
        let dialog = opened.dialog();
        opened.window = None;
        assert!(!unsafe { IsWindow(Some(dialog)) }.as_bool());
        assert_eq!(ACTIVE.with(Cell::get), 0);
    }

    /// 見出し・チェックボックス・ボタンの文言が、どちらの言語でも枠に収まる。
    #[test]
    fn every_text_fits_in_both_languages() {
        let _guard = lock_gui_resource_tests();
        let checkboxes = [
            IDC_CLAUDE_FIVE_HOUR,
            IDC_CLAUDE_WEEKLY,
            IDC_CODEX_FIVE_HOUR,
            IDC_CODEX_WEEKLY,
            IDC_MUSE_FIVE_HOUR,
            IDC_MUSE_WEEKLY,
            IDC_AUTOSTART,
            IDC_CHECK_UPDATES,
        ];
        let labels =
            [IDC_CLAUDE_LABEL, IDC_CODEX_LABEL, IDC_MUSE_LABEL, IDC_TASKBAR_LABEL, IDC_LANGUAGE_LABEL, IDC_VERSION];
        for language in [Language::Ja, Language::En] {
            let opened = open(Config::default(), language, Ok(()));
            let dialog = opened.dialog();
            let read = |control: HWND| {
                let mut buffer = [0u16; 256];
                let length = unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowTextW(control, &mut buffer) };
                String::from_utf16_lossy(&buffer[..length as usize]).replace('&', "")
            };
            let width = |control: HWND| {
                let mut rect = RECT::default();
                let _ = unsafe { GetClientRect(control, &mut rect) };
                rect.right - rect.left
            };
            let check_box = unsafe { GetSystemMetrics(SM_CXMENUCHECK) } * 2;
            for id in checkboxes {
                let control = item(dialog, id).unwrap();
                let text = read(control);
                assert!(text_width(control, &text) + check_box <= width(control), "{language:?} {id}: {text}");
            }
            for id in labels.into_iter().chain([ID_OK, ID_CANCEL]) {
                let control = item(dialog, id).unwrap();
                let text = read(control);
                assert!(text_width(control, &text) <= width(control), "{language:?} {id}: {text}");
            }
            // 一覧の項目は、選ぶ前の枠（矢印の分を除く）に収まる（開いた一覧は項目に合わせて広げる）。
            for id in [IDC_LANGUAGE] {
                let combo = item(dialog, id).unwrap();
                let count = unsafe { SendMessageW(combo, CB_GETCOUNT, None, None) }.0 as usize;
                for index in 0..count {
                    let text = combo_text(combo, index);
                    assert!(text_width(combo, &text) + check_box <= width(combo), "{language:?} {id}: {text}");
                }
            }
            let group = item(dialog, IDC_BARS_GROUP).unwrap();
            let title = read(group);
            assert!(text_width(group, &title) <= width(group), "{language:?}: {title}");
            assert_eq!(read(item(dialog, IDC_VERSION).unwrap()), format!("NORN v{}", env!("CARGO_PKG_VERSION")));
        }
    }
}
