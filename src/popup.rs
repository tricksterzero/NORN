//! 左クリックのポップアップ: サービスごとの使用率・リセット時刻と残り時間・モデル別の週間枠・取得時刻と状態。
//!
//! 中身（`sections` と案内の行）、描画（`render`）、置く位置（`position`）は、ウィンドウを使わない関数にしてある。
//! ウィンドウは最前面のレイヤードウィンドウ。前面でなくなったときと Esc で、常駐のウィンドウへ閉じる要求を投げる
//! （その場では壊さない）。常駐のウィンドウがそれを受けて `PopupWindow` を捨て、`Drop` がウィンドウを壊す。

use std::cell::Cell;
use std::rc::Rc;

use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetParent, GetWindowLongPtrW, HWND_TOPMOST,
    IDC_ARROW, IsWindow, LoadCursorW, PostMessageW, RegisterClassExW, SW_SHOW, SWP_NOACTIVATE, SetForegroundWindow,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, WA_INACTIVE, WM_ACTIVATE, WM_DPICHANGED, WM_KEYDOWN, WM_NCDESTROY,
    WNDCLASSEXW, WS_EX_LAYERED, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::bar;
use crate::canvas::{Pixmap, Rgba};
use crate::config::BarToggles;
use crate::lang::{self, Language, Text, fill, text};
use crate::layout::{FontSpec, Rect, scale};
use crate::poller::ServiceId;
use crate::render::level_color;
use crate::state::{FailureKind, ServiceState, Status};
use crate::taskbar;
use crate::text::{GdiText, TextRaster};
use crate::time::LocalTime;
use crate::usage::Window;
use crate::view::{Fill, NO_VALUE, current_percent, fill_of, shown_percent};

/// サービスの名前（言語で変えない）。
pub fn service_name(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Claude => "Claude",
        ServiceId::Codex => "Codex",
        ServiceId::Muse => "Muse Code",
    }
}

/// 1つの使用枠の行。
#[derive(Debug, Clone, PartialEq)]
pub struct WindowLine {
    /// 枠の名前（例: `5時間枠`、`週間枠（Fable）`）。
    pub name: String,
    /// バーの塗り。値が無ければ `None`（溝だけを描く）。
    pub fill: Option<Fill>,
    /// 使用率（例: `17%`）。値が無ければ `--`。
    pub percent: String,
    /// リセットの日時と残り時間（例: `14:40 にリセット（あと 2時間56分）`）。分からなければ `None`。
    pub reset: Option<String>,
}

/// 1つのサービスのまとまり。
#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: &'static str,
    /// 状態（取得できているときは `None`）。前に取れた値があれば「HH:MM 時点」を添える。
    pub status: Option<String>,
    /// 値を薄く出す（直前の取得で取れた値でない）。
    pub faded: bool,
    pub windows: Vec<WindowLine>,
    /// 取得できているときの、取得した日時。
    pub fetched: Option<String>,
}

/// ポップアップの中身: サービスのまとまりと、最後に出す案内の行（新しいバージョンなど）。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Contents {
    pub sections: Vec<Section>,
    pub notice: Option<String>,
}

/// 状態の文言。取得できていれば `None`。
fn status_text(language: Language, status: &Status) -> Option<&'static str> {
    let key = match status {
        Status::Ok => return None,
        Status::Pending => Text::Fetching,
        Status::RateLimited { .. } => Text::RateLimited,
        Status::Expired => Text::RenewingSignIn,
        Status::NeedsLogin => Text::NeedsSignIn,
        Status::NoPlan => Text::NoPlan,
        Status::Failed(failure) => match failure.kind {
            FailureKind::NotInstalled => Text::NotInstalled,
            FailureKind::Network => Text::NetworkError,
            FailureKind::Server => Text::ServerError,
            FailureKind::Protocol => Text::ProtocolError,
        },
    };
    Some(text(language, key))
}

/// 地方時への変換（UNIX 時間の秒から。変換できなければ `None`）。
pub type ToLocal<'a> = &'a dyn Fn(i64) -> Option<LocalTime>;

/// 1つの枠の行。リセット時刻を過ぎた枠は、バーと同じく値を出さない。
fn window_line(language: Language, name: String, window: &Window, now: i64, local: ToLocal) -> WindowLine {
    let Some(percent) = current_percent(window, now) else {
        return WindowLine { name, fill: None, percent: NO_VALUE.to_string(), reset: None };
    };
    let reset = window.resets_at.and_then(|at| {
        let (today, local_at) = (local(now)?, local(at)?);
        // 値が出せる枠は、リセット時刻が今より後（`current_percent` が確かめている）。
        let left = u64::try_from(at.saturating_sub(now)).unwrap_or(0);
        Some(lang::resets(language, local_at, today) + &lang::resets_in(language, left))
    });
    WindowLine { name, fill: Some(fill_of(percent)), percent: format!("{}%", shown_percent(percent)), reset }
}

/// ポップアップの中身。バーを2本とも off にしたサービスは出さない（バーに行が無いので）。
/// 出すサービスでは、取れている枠を全て出す（5時間枠・週間枠・モデル別の週間枠の順）。
pub fn sections(
    states: &[(ServiceId, ServiceState)],
    bars: &BarToggles,
    language: Language,
    now: i64,
    local: ToLocal,
) -> Vec<Section> {
    let shown = |id: ServiceId| {
        let toggles = bars.of(id);
        toggles.five_hour || toggles.weekly
    };
    states.iter().filter(|(id, _)| shown(*id)).map(|(id, state)| section(*id, state, language, now, local)).collect()
}

fn section(id: ServiceId, state: &ServiceState, language: Language, now: i64, local: ToLocal) -> Section {
    let reading = state.last.as_ref();
    let fetched_when = reading.and_then(|reading| Some((local(now)?, local(reading.fetched_at)?)));
    let status = status_text(language, &state.status).map(|status| match fetched_when {
        Some((today, at)) => format!("{status} · {}", lang::as_of(language, at, today)),
        None => status.to_string(),
    });
    let fetched = match (&state.status, fetched_when) {
        (Status::Ok, Some((today, at))) => Some(lang::fetched_at(language, at, today)),
        _ => None,
    };
    let mut windows = Vec::new();
    if let Some(reading) = reading {
        let usage = &reading.usage;
        let named = [(Text::FiveHour, &usage.five_hour), (Text::Weekly, &usage.weekly)];
        for (key, window) in named {
            if let Some(window) = window {
                windows.push(window_line(language, text(language, key).to_string(), window, now, local));
            }
        }
        for model in &usage.models {
            let name = fill(text(language, Text::ModelWeekly), &model.model);
            windows.push(window_line(language, name, &model.window, now, local));
        }
    }
    Section { title: service_name(id), status, faded: state.status != Status::Ok, windows, fetched }
}

// 寸法（96 DPI での値）。
const PADDING: i32 = 12;
const SECTION_GAP: i32 = 12;
const LINE_GAP: i32 = 4;
const COLUMN_GAP: i32 = 8;
const BAR_WIDTH: i32 = 56;
const BAR_HEIGHT: i32 = 6;
const CORNER: i32 = 8;
/// タスクバーとの間。
const GAP: i32 = 8;
const TITLE_FONT: FontSpec = FontSpec { px: 14, weight: 600 };
const BODY_FONT: FontSpec = FontSpec { px: 12, weight: 400 };
/// 古い値の、文字とバーの濃さ（バーと同じ）。
const FADE: f32 = 0.45;
/// 使用率の列の幅を決める、いちばん幅を取る値。
const WIDEST_PERCENT: &str = "999%";

/// ポップアップの色（タスクバーの明暗に合わせる）。
struct Palette {
    background: Rgba,
    border: Rgba,
    text: Rgba,
    secondary: Rgba,
    track: Rgba,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            background: Rgba::rgb(0x2B, 0x2B, 0x2B),
            border: Rgba::rgb(0x4A, 0x4A, 0x4A),
            text: Rgba::rgb(0xFF, 0xFF, 0xFF),
            secondary: Rgba::rgb(0xC5, 0xC5, 0xC5),
            track: Rgba { r: 255, g: 255, b: 255, a: 46 },
        }
    } else {
        Palette {
            background: Rgba::rgb(0xF9, 0xF9, 0xF9),
            border: Rgba::rgb(0xD0, 0xD0, 0xD0),
            text: Rgba::rgb(0x1A, 0x1A, 0x1A),
            secondary: Rgba::rgb(0x5C, 0x5C, 0x5C),
            track: Rgba { r: 0, g: 0, b: 0, a: 38 },
        }
    }
}

fn font(spec: FontSpec, dpi: u32) -> FontSpec {
    FontSpec { px: scale(spec.px, dpi), ..spec }
}

/// 列の幅と行の高さ（ピクセル）。
struct Metrics {
    title: FontSpec,
    body: FontSpec,
    title_height: i32,
    line_height: i32,
    body_height: i32,
    name_width: i32,
    percent_width: i32,
    padding: i32,
    gap: i32,
    line_gap: i32,
    section_gap: i32,
    bar_width: i32,
    bar_height: i32,
    width: i32,
    height: i32,
}

fn measure(contents: &Contents, dpi: u32, text: &mut dyn TextRaster) -> Metrics {
    let sections = &contents.sections;
    let s = |value| scale(value, dpi);
    let (title, body) = (font(TITLE_FONT, dpi), font(BODY_FONT, dpi));
    let (gap, bar_width, bar_height) = (s(COLUMN_GAP), s(BAR_WIDTH), s(BAR_HEIGHT));
    let title_height = text.measure("Ag", title).1;
    let body_height = text.measure("Ag", body).1;
    let line_height = body_height.max(bar_height);
    let lines = || sections.iter().flat_map(|section| &section.windows);
    let name_width = lines().map(|line| text.measure(&line.name, body).0).max().unwrap_or(0);
    let percent_width = text.measure(WIDEST_PERCENT, body).0;
    let reset_width = lines().filter_map(|line| line.reset.as_deref()).map(|reset| text.measure(reset, body).0).max();
    let line_width = name_width + gap + bar_width + gap + percent_width + reset_width.map_or(0, |width| gap + width);
    let mut content_width = if lines().next().is_some() { line_width } else { 0 };
    let (line_gap, section_gap) = (s(LINE_GAP), s(SECTION_GAP));
    let mut content_height = 0;
    for (index, section) in sections.iter().enumerate() {
        let status_width = section.status.as_deref().map_or(0, |status| gap + text.measure(status, body).0);
        content_width = content_width.max(text.measure(section.title, title).0 + status_width);
        if let Some(fetched) = &section.fetched {
            content_width = content_width.max(text.measure(fetched, body).0);
        }
        if index > 0 {
            content_height += section_gap;
        }
        content_height += title_height + section.windows.len() as i32 * (line_gap + line_height);
        if section.fetched.is_some() {
            content_height += line_gap + body_height;
        }
    }
    if let Some(notice) = &contents.notice {
        content_width = content_width.max(text.measure(notice, body).0);
        if !sections.is_empty() {
            content_height += section_gap;
        }
        content_height += body_height;
    }
    let padding = s(PADDING);
    Metrics {
        title,
        body,
        title_height,
        line_height,
        body_height,
        name_width,
        percent_width,
        padding,
        gap,
        line_gap,
        section_gap,
        bar_width,
        bar_height,
        width: content_width + 2 * padding,
        height: content_height + 2 * padding,
    }
}

/// 文字を `(x, y)` の行（高さ `height`）の上下の中央に描き、幅を返す。
fn draw_text(
    pixmap: &mut Pixmap,
    text: &mut dyn TextRaster,
    value: &str,
    spec: FontSpec,
    at: (i32, i32, i32),
    color: Rgba,
) -> i32 {
    let (x, y, height) = at;
    let mask = text.render(value, spec);
    pixmap.draw_mask(x, y + (height - mask.height) / 2, &mask, color);
    mask.width
}

/// 中身を描く。角は丸め、外側は透明にする。
pub fn render(contents: &Contents, dpi: u32, dark: bool, text: &mut dyn TextRaster) -> Pixmap {
    let m = measure(contents, dpi, text);
    let sections = &contents.sections;
    let colors = palette(dark);
    let mut pixmap = Pixmap::new(m.width, m.height);
    let corner = scale(CORNER, dpi) as f32;
    pixmap.fill_round_rect(Rect { x: 0, y: 0, w: m.width, h: m.height }, corner, colors.border);
    pixmap.fill_round_rect(Rect { x: 1, y: 1, w: m.width - 2, h: m.height - 2 }, corner - 1.0, colors.background);
    let left = m.padding;
    let mut y = m.padding;
    // まとまりの間に線を引く。
    let separate = |pixmap: &mut Pixmap, y: i32| {
        let line = Rect { x: left, y: y - m.section_gap / 2, w: m.width - 2 * left, h: 1 };
        pixmap.fill_round_rect(line, 0.0, colors.border);
    };
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            y += m.section_gap;
            separate(&mut pixmap, y);
        }
        let fade = if section.faded { FADE } else { 1.0 };
        let width = draw_text(&mut pixmap, text, section.title, m.title, (left, y, m.title_height), colors.text);
        if let Some(status) = &section.status {
            let at = (left + width + m.gap, y, m.title_height);
            draw_text(&mut pixmap, text, status, m.body, at, colors.secondary);
        }
        y += m.title_height;
        for line in &section.windows {
            y += m.line_gap;
            let mut x = left;
            draw_text(&mut pixmap, text, &line.name, m.body, (x, y, m.line_height), colors.text.faded(fade));
            x += m.name_width + m.gap;
            let track = Rect { x, y: y + (m.line_height - m.bar_height) / 2, w: m.bar_width, h: m.bar_height };
            let radius = m.bar_height as f32 / 2.0;
            pixmap.fill_round_rect(track, radius, colors.track);
            if let Some(fill) = line.fill {
                let width = (fill.fraction * f64::from(track.w)).round() as i32;
                // 0% でなければ、少なくとも丸い端の分は見せる（バーと同じ）。
                let width = if fill.fraction > 0.0 { width.max(track.h) } else { width };
                let filled = Rect { w: width.min(track.w), ..track };
                pixmap.fill_round_rect(filled, radius, level_color(fill.level).faded(fade));
            }
            x += m.bar_width + m.gap;
            let mask = text.render(&line.percent, m.body);
            let percent_x = x + m.percent_width - mask.width;
            pixmap.draw_mask(percent_x, y + (m.line_height - mask.height) / 2, &mask, colors.text.faded(fade));
            x += m.percent_width + m.gap;
            if let Some(reset) = &line.reset {
                draw_text(&mut pixmap, text, reset, m.body, (x, y, m.line_height), colors.secondary.faded(fade));
            }
            y += m.line_height;
        }
        if let Some(fetched) = &section.fetched {
            y += m.line_gap;
            draw_text(&mut pixmap, text, fetched, m.body, (left, y, m.body_height), colors.secondary);
            y += m.body_height;
        }
    }
    if let Some(notice) = &contents.notice {
        if !sections.is_empty() {
            y += m.section_gap;
            separate(&mut pixmap, y);
        }
        draw_text(&mut pixmap, text, notice, m.body, (left, y, m.body_height), colors.text);
    }
    pixmap
}

/// ポップアップの左上（画面の座標）。`taskbar` はタスクバー、`anchor` はクリックしたバー、`work` はそのモニターの
/// 作業領域（どれも画面の座標）、`size` はポップアップの大きさ。タスクバーの内側（作業領域の中心の側）に `gap` 空けて
/// 隣り合わせ、タスクバーに沿う向きはバーの中央に合わせてから作業領域に収める（作業領域より大きければ、始まりに合わせる）。
pub fn position(taskbar: Rect, anchor: Rect, work: Rect, size: (i32, i32), gap: i32) -> (i32, i32) {
    let (width, height) = size;
    let fit = |start: i32, length: i32, low: i32, span: i32| start.min(low + span - length).max(low);
    let center = |rect: Rect| (rect.x + rect.w / 2, rect.y + rect.h / 2);
    let (taskbar_x, taskbar_y) = center(taskbar);
    let (work_x, work_y) = center(work);
    if taskbar.h > taskbar.w {
        let x = if taskbar_x < work_x { taskbar.right() + gap } else { taskbar.x - gap - width };
        let y = fit(anchor.y + anchor.h / 2 - height / 2, height, work.y, work.h);
        (x, y)
    } else {
        let y = if taskbar_y > work_y { taskbar.y - gap - height } else { taskbar.bottom() + gap };
        let x = fit(anchor.x + anchor.w / 2 - width / 2, width, work.x, work.w);
        (x, y)
    }
}

/// ポップアップを置く場所と、描き方を決めるもの。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// タスクバー・クリックしたバー・作業領域（画面の座標）。
    pub taskbar: Rect,
    pub anchor: Rect,
    pub work: Rect,
    pub dpi: u32,
    pub dark: bool,
}

/// バー `bar`（タスクバーの子）から、置く場所を読む。バーかタスクバーが無くなっていれば `None`。
pub fn placement_of(bar: HWND) -> Option<Placement> {
    let parent = unsafe { GetParent(bar) }.ok()?;
    let taskbar = taskbar::window_rect(parent)?;
    let anchor = taskbar::window_rect(bar)?;
    let monitor = unsafe { MonitorFromWindow(bar, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    let work = info.rcWork;
    let work = Rect { x: work.left, y: work.top, w: work.right - work.left, h: work.bottom - work.top };
    Some(Placement { taskbar, anchor, work, dpi: taskbar::dpi(parent), dark: taskbar::is_dark() })
}

const CLASS_NAME: PCWSTR = w!("NORN.Popup");

/// ポップアップのウィンドウクラスを登録する（登録済みなら何もしない）。
pub fn register_class(instance: HINSTANCE) -> Result<(), String> {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        let error = windows::core::Error::from_thread();
        if error.code() != ERROR_CLASS_ALREADY_EXISTS.to_hresult() {
            return Err(format!("RegisterClassExW: {error}"));
        }
    }
    Ok(())
}

/// ウィンドウとウィンドウプロシージャが共有するもの（`GWLP_USERDATA` に1つ置く。`WM_NCDESTROY` で外す）。
struct Shared {
    /// 閉じる要求を投げる常駐のウィンドウと、そのメッセージ（`WPARAM` はポップアップの HWND）。
    host: HWND,
    closed: u32,
    /// 閉じる要求を投げた（2回目は投げない）。
    requested: Cell<bool>,
}

/// 開いているポップアップ。作ったスレッドで使い、`Drop` で壊す。
pub struct PopupWindow {
    hwnd: HWND,
    /// 開いたときにクリックされたバー。
    bar: HWND,
    text: GdiText,
    /// 今の中身と置き場所（同じなら描き直さない）。
    shown: (Contents, Placement),
}

impl PopupWindow {
    /// `contents` を描いて `placement` の場所に開き、前面にする。前面でなくなったとき・Esc で、`host` に `closed` の
    /// メッセージ（`WPARAM` はポップアップの HWND）を1回だけ投げる。`bar` はクリックされたバー（覚えておくだけ）。
    pub fn open(
        instance: HINSTANCE,
        host: HWND,
        closed: u32,
        bar: HWND,
        placement: Placement,
        contents: Contents,
    ) -> Result<PopupWindow, String> {
        let mut text = GdiText::new()?;
        let pixmap = render(&contents, placement.dpi, placement.dark, &mut text);
        let size = (pixmap.width(), pixmap.height());
        let (x, y) = position(placement.taskbar, placement.anchor, placement.work, size, scale(GAP, placement.dpi));
        // 置く場所に作る（後から動かすと、DPI の違うモニターへ動いたときに大きさが変わる）。
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                CLASS_NAME,
                w!("NORN"),
                WS_POPUP,
                x,
                y,
                size.0,
                size.1,
                None,
                None,
                Some(instance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW: {e}"))?;
        let shared = Rc::new(Shared { host, closed, requested: Cell::new(false) });
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::into_raw(shared) as isize) };
        let popup = PopupWindow { hwnd, bar, text, shown: (contents, placement) };
        bar::present(hwnd, &pixmap)?;
        let _ = unsafe { ShowWindow(hwnd, SW_SHOW) };
        // バーのクリックの直後なので、前面にできる。前面にならなければ、外のクリック・Esc では閉じない。
        if !unsafe { SetForegroundWindow(hwnd) }.as_bool() {
            crate::log::line("popup: could not bring to the front");
        }
        Ok(popup)
    }

    pub fn bar(&self) -> HWND {
        self.bar
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// 中身と置き場所が変わっていれば、描き直して置き直す（前面にはしない）。
    pub fn update(&mut self, placement: Placement, contents: Contents) -> Result<(), String> {
        if self.shown.0 == contents && self.shown.1 == placement {
            return Ok(());
        }
        let pixmap = render(&contents, placement.dpi, placement.dark, &mut self.text);
        let size = (pixmap.width(), pixmap.height());
        let (x, y) = position(placement.taskbar, placement.anchor, placement.work, size, scale(GAP, placement.dpi));
        bar::present(self.hwnd, &pixmap)?;
        unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, size.0, size.1, SWP_NOACTIVATE) }
            .map_err(|e| format!("SetWindowPos: {e}"))?;
        self.shown = (contents, placement);
        Ok(())
    }
}

impl Drop for PopupWindow {
    fn drop(&mut self) {
        if unsafe { IsWindow(Some(self.hwnd)) }.as_bool() {
            let _ = unsafe { DestroyWindow(self.hwnd) };
        }
    }
}

/// 閉じる要求を1回だけ投げる。
fn request_close(hwnd: HWND, shared: &Shared) {
    if !shared.requested.replace(true) {
        let _ = unsafe { PostMessageW(Some(shared.host), shared.closed, WPARAM(hwnd.0 as usize), LPARAM(0)) };
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Shared;
    let shared = unsafe { ptr.as_ref() };
    match msg {
        WM_ACTIVATE if (wparam.0 & 0xffff) as u32 == WA_INACTIVE => {
            if let Some(shared) = shared {
                request_close(hwnd, shared);
            }
            LRESULT(0)
        }
        WM_KEYDOWN if wparam.0 == usize::from(VK_ESCAPE.0) => {
            if let Some(shared) = shared {
                request_close(hwnd, shared);
            }
            LRESULT(0)
        }
        // 大きさは中身から決める（既定の処理の伸縮はしない）。DPI は次の見直しで読み直す。
        WM_DPICHANGED => LRESULT(0),
        WM_NCDESTROY => {
            if !ptr.is_null() {
                unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
                drop(unsafe { Rc::from_raw(ptr) });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Mask;
    use crate::gui_lock::lock_gui_resource_tests;
    use crate::state::{Failure, Outcome};
    use crate::time::{local_time, parse_rfc3339};
    use crate::usage::{ModelWindow, Usage};
    use crate::view::{Level, Toggles};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::{GR_GDIOBJECTS, GR_USEROBJECTS, GetCurrentProcess, GetGuiResources};
    use windows::Win32::System::Time::TIME_ZONE_INFORMATION;
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongW, IsWindowVisible, MSG, PM_REMOVE, PeekMessageW, SWP_NOSIZE, SWP_NOZORDER,
        SendMessageW,
    };

    /// 2026-12-19 09:05（日本時間、土曜日）。
    fn now() -> i64 {
        parse_rfc3339("2026-12-19T00:05:00Z").unwrap()
    }

    fn japan(unix: i64) -> Option<LocalTime> {
        local_time(unix, Some(&TIME_ZONE_INFORMATION { Bias: -540, ..Default::default() }))
    }

    fn usage() -> Usage {
        Usage {
            five_hour: Some(Window { percent: 17.4, resets_at: Some(now() + 2 * 3600 + 56 * 60 + 30) }),
            weekly: Some(Window { percent: 130.0, resets_at: Some(now() + 2 * 86_400 + 19 * 3600) }),
            models: vec![ModelWindow { model: "Fable".into(), window: Window { percent: 7.0, resets_at: None } }],
        }
    }

    fn fetched() -> ServiceState {
        ServiceState::default().apply(now() - 300, Outcome::Fetched(usage()))
    }

    fn one(state: ServiceState, language: Language) -> Section {
        let states = [(ServiceId::Claude, state)];
        let mut all = sections(&states, &BarToggles::ALL, language, now(), &japan);
        assert_eq!(all.len(), 1);
        all.remove(0)
    }

    #[test]
    fn values_resets_models_and_fetch_time() {
        let section = one(fetched(), Language::Ja);
        assert_eq!(section.title, "Claude");
        assert_eq!(section.status, None);
        assert!(!section.faded);
        assert_eq!(section.fetched.as_deref(), Some("09:00 に取得"));
        let lines: Vec<_> =
            section.windows.iter().map(|w| (w.name.as_str(), w.percent.as_str(), w.reset.as_deref())).collect();
        assert_eq!(
            lines,
            vec![
                ("5時間枠", "17%", Some("12:01 にリセット（あと 2時間56分）")),
                ("週間枠", "130%", Some("12/22(火) 04:05 にリセット（あと 2日19時間）")),
                ("週間枠（Fable）", "7%", None),
            ]
        );
        assert_eq!(section.windows[1].fill, Some(Fill { fraction: 1.0, level: Level::High }));
        let english = one(fetched(), Language::En);
        assert_eq!(english.fetched.as_deref(), Some("Updated 09:00"));
        assert_eq!(english.windows[0].reset.as_deref(), Some("Resets at 12:01 (in 2 h 56 min)"));
        assert_eq!(english.windows[2].name, "Weekly (Fable)");
    }

    #[test]
    fn status_with_and_without_last_value() {
        let limited = fetched().apply(now(), Outcome::RateLimited { retry_after: Some(60) });
        let section = one(limited, Language::Ja);
        assert_eq!(section.status.as_deref(), Some("問い合わせ制限中 · 09:00 時点"));
        assert!(section.faded);
        assert_eq!(section.fetched, None);
        assert_eq!(section.windows.len(), 3);

        let cases = [
            (Outcome::NeedsLogin, "要ログイン"),
            (Outcome::NoPlan, "プランなし"),
            (Outcome::Expired, "ログインを更新中"),
            (Outcome::Failed(Failure::new(FailureKind::NotInstalled, "x")), "CLI が見つかりません"),
            (Outcome::Failed(Failure::new(FailureKind::Network, "x")), "接続できません"),
            (Outcome::Failed(Failure::new(FailureKind::Server, "x")), "サーバーのエラー"),
            (Outcome::Failed(Failure::new(FailureKind::Protocol, "x")), "応答を読めません"),
        ];
        for (outcome, expected) in cases {
            let section = one(ServiceState::default().apply(now(), outcome), Language::Ja);
            assert_eq!(section.status.as_deref(), Some(expected));
            assert!(section.windows.is_empty());
        }
        assert_eq!(one(ServiceState::default(), Language::En).status.as_deref(), Some("Fetching"));
    }

    #[test]
    fn windows_past_their_reset_have_no_value() {
        let mut passed = usage();
        passed.five_hour.as_mut().unwrap().resets_at = Some(now());
        let state = ServiceState::default().apply(now() - 600, Outcome::Fetched(passed));
        let line = &one(state, Language::Ja).windows[0];
        assert_eq!((line.percent.as_str(), line.fill, line.reset.as_deref()), ("--", None, None));
    }

    #[test]
    fn times_are_left_out_when_they_cannot_be_converted() {
        let states = [(ServiceId::Codex, fetched().apply(now(), Outcome::NeedsLogin))];
        let section = sections(&states, &BarToggles::ALL, Language::Ja, now(), &|_| None).remove(0);
        assert_eq!(section.status.as_deref(), Some("要ログイン"));
        assert!(section.windows.iter().all(|line| line.reset.is_none()));
        assert_eq!(section.windows[0].percent, "17%");
    }

    #[test]
    fn hidden_services_are_left_out() {
        let states = [(ServiceId::Claude, fetched()), (ServiceId::Codex, fetched()), (ServiceId::Muse, fetched())];
        let off = Toggles { five_hour: false, weekly: false };
        let bars = BarToggles { claude: off, codex: Toggles { five_hour: false, weekly: true }, muse: Toggles::ALL };
        let titles: Vec<_> = sections(&states, &bars, Language::En, now(), &japan).iter().map(|s| s.title).collect();
        assert_eq!(titles, vec!["Codex", "Muse Code"]);
        // 1本だけ表示しているサービスでも、枠は全て出す。
        assert_eq!(sections(&states, &bars, Language::En, now(), &japan)[0].windows.len(), 3);
    }

    fn rect(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn position_beside_each_taskbar_edge() {
        let size = (300, 200);
        // 左端の縦置き（幅 160、モニター 2560x1440）。バーの中央に合わせる。
        let work = rect(160, 0, 2400, 1440);
        assert_eq!(position(rect(0, 0, 160, 1440), rect(0, 1054, 160, 66), work, size, 8), (168, 987));
        // 下に寄りすぎたら作業領域に収める。
        assert_eq!(position(rect(0, 0, 160, 1440), rect(0, 1400, 160, 40), work, size, 8), (168, 1240));
        // 右端の縦置き。
        let work = rect(0, 0, 2400, 1440);
        assert_eq!(position(rect(2400, 0, 160, 1440), rect(2400, 10, 160, 66), work, size, 8), (2092, 0));
        // 下の横置き（高さ 48）。右に寄りすぎたら収める。
        let work = rect(0, 0, 1920, 1032);
        assert_eq!(position(rect(0, 1032, 1920, 48), rect(1500, 1032, 160, 48), work, size, 8), (1430, 824));
        assert_eq!(position(rect(0, 1032, 1920, 48), rect(1800, 1032, 160, 48), work, size, 8), (1620, 824));
        // 上の横置き。
        let work = rect(0, 48, 1920, 1032);
        assert_eq!(position(rect(0, 0, 1920, 48), rect(10, 0, 160, 48), work, size, 8), (0, 56));
        // 負の座標のモニター（主モニターの左）。
        let work = rect(-1760, 0, 1760, 1080);
        assert_eq!(position(rect(-1920, 0, 160, 1080), rect(-1920, 500, 160, 60), work, size, 8), (-1752, 430));
        // 作業領域より高いポップアップは、始まりに合わせる。
        assert_eq!(position(rect(0, 0, 160, 1440), rect(0, 700, 160, 60), rect(160, 0, 2400, 100), size, 8), (168, 0));
    }

    /// 文字1つを幅 6・高さ 12 の塗りつぶしとみなす偽の文字。
    struct BlockText;

    impl TextRaster for BlockText {
        fn measure(&mut self, text: &str, _spec: FontSpec) -> (i32, i32) {
            (text.chars().count() as i32 * 6, 12)
        }

        fn render(&mut self, text: &str, spec: FontSpec) -> Mask {
            let (width, height) = self.measure(text, spec);
            Mask { width, height, coverage: vec![255; (width * height) as usize] }
        }
    }

    #[test]
    fn render_sizes_and_rounds_corners() {
        let all = [(ServiceId::Claude, fetched()), (ServiceId::Muse, ServiceState::default())];
        let shown = Contents { sections: sections(&all, &BarToggles::ALL, Language::En, now(), &japan), notice: None };
        let pixmap = render(&shown, 96, true, &mut BlockText);
        // 幅: 余白 12 × 2 と、いちばん長い枠の行（名前 14 文字・バー 56・使用率 4 文字・リセット 31 文字、間 8 × 3）。
        let reset = "Resets Tue, Dec 22, 04:05 (in 2 d 19 h)".chars().count() as i32;
        assert_eq!(pixmap.width(), 24 + 14 * 6 + 8 + 56 + 8 + 4 * 6 + 8 + reset * 6);
        // 高さ: 余白、見出し 12 + 枠 3 行 × (4 + 12) + 取得時刻 (4 + 12)、間 12、見出し 12。
        assert_eq!(pixmap.height(), 24 + 12 + 3 * 16 + 16 + 12 + 12);
        assert_eq!(pixmap.pixel(0, 0).unwrap()[3], 0, "the corner is transparent");
        let inside = pixmap.pixel(pixmap.width() - 3, pixmap.height() / 2).unwrap();
        assert_eq!(inside, [0x2B, 0x2B, 0x2B, 255]);
        // 200% では寸法が倍になる。
        let large = render(&shown, 192, true, &mut BlockText);
        assert_eq!(large.height(), 2 * 24 + 12 + 3 * (8 + 12) + (8 + 12) + 24 + 12);
        // 案内の行は、間を空けて最後に足す。いちばん長ければ、その幅になる。
        let notice = "x".repeat(200);
        let with_notice = render(&Contents { notice: Some(notice), ..shown.clone() }, 96, true, &mut BlockText);
        assert_eq!(with_notice.height(), pixmap.height() + 12 + 12);
        assert_eq!(with_notice.width(), 24 + 200 * 6);
        // まとまりが無ければ、間は空けない。
        let only_notice =
            render(&Contents { sections: Vec::new(), notice: Some("abc".into()) }, 96, true, &mut BlockText);
        assert_eq!((only_notice.width(), only_notice.height()), (24 + 18, 24 + 12));
    }

    // 以下はウィンドウを作る（GUI のリソースのロックを取る）。

    fn instance() -> HINSTANCE {
        unsafe { GetModuleHandleW(PCWSTR::null()) }.unwrap().into()
    }

    /// 閉じる要求を受けるための、見えないウィンドウ。
    fn host_window() -> HWND {
        unsafe {
            CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                w!(""),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance()),
                None,
            )
        }
        .unwrap()
    }

    const CLOSED: u32 = windows::Win32::UI::WindowsAndMessaging::WM_APP + 77;

    /// たまっている閉じる要求の数（取り出す）。
    fn take_close_requests() -> Vec<usize> {
        let mut found = Vec::new();
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, CLOSED, CLOSED, PM_REMOVE) }.as_bool() {
            found.push(msg.wParam.0);
        }
        found
    }

    fn placement() -> Placement {
        Placement {
            taskbar: rect(0, 0, 160, 1440),
            anchor: rect(0, 1054, 160, 66),
            work: rect(160, 0, 2400, 1440),
            dpi: 96,
            dark: true,
        }
    }

    fn open(host: HWND) -> PopupWindow {
        register_class(instance()).unwrap();
        let shown = Contents {
            sections: sections(&[(ServiceId::Claude, fetched())], &BarToggles::ALL, Language::Ja, now(), &japan),
            notice: None,
        };
        PopupWindow::open(instance(), host, CLOSED, HWND(std::ptr::without_provenance_mut(0x1234)), placement(), shown)
            .unwrap()
    }

    #[test]
    fn opens_topmost_and_escape_requests_close_once() {
        let _guard = lock_gui_resource_tests();
        let host = host_window();
        let popup = open(host);
        let hwnd = popup.hwnd();
        assert!(unsafe { IsWindowVisible(hwnd) }.as_bool());
        let style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
        assert_ne!(style & WS_EX_TOPMOST.0, 0);
        let window = taskbar::window_rect(hwnd).unwrap();
        assert_eq!((window.x, window.y - (1054 + 33 - window.h / 2)), (168, 0));
        let escape = || unsafe { SendMessageW(hwnd, WM_KEYDOWN, Some(WPARAM(usize::from(VK_ESCAPE.0))), None) };
        escape();
        escape();
        assert_eq!(take_close_requests(), vec![hwnd.0 as usize]);
        drop(popup);
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool());
        let _ = unsafe { DestroyWindow(host) };
        take_close_requests();
    }

    #[test]
    fn update_redraws_only_on_change_and_nothing_leaks() {
        let _guard = lock_gui_resource_tests();
        let host = host_window();
        let counts = || unsafe {
            (GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS), GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS))
        };
        drop(open(host));
        let before = counts();
        for _ in 0..5 {
            let mut popup = open(host);
            let width = taskbar::window_rect(popup.hwnd()).unwrap().w;
            let english = Contents {
                sections: sections(&[(ServiceId::Claude, fetched())], &BarToggles::ALL, Language::En, now(), &japan),
                notice: None,
            };
            popup.update(placement(), english.clone()).unwrap();
            let placed = taskbar::window_rect(popup.hwnd()).unwrap();
            assert_ne!(placed.w, width, "the English text has another width");
            // 1 ピクセル動かす。同じ中身なら描き直さず、置き直さないので、動かした位置のまま。
            unsafe {
                SetWindowPos(
                    popup.hwnd(),
                    None,
                    placed.x + 1,
                    placed.y,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                )
            }
            .unwrap();
            popup.update(placement(), english).unwrap();
            assert_eq!(taskbar::window_rect(popup.hwnd()).unwrap().x, placed.x + 1);
        }
        take_close_requests();
        assert_eq!(counts(), before);
        let _ = unsafe { DestroyWindow(host) };
    }
}
