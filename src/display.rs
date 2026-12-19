//! 取得の状態を、選んだタスクバーに埋め込んだバーに描く。

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HINSTANCE, HWND};

use crate::bar::{self, BarWindow, Notify};
use crate::config::{BarToggles, TaskbarChoice};
use crate::layout::{FontRole, Layout, Orientation, Rect, font_spec, layout};
use crate::placement::{Surroundings, place};
use crate::poller::ServiceId;
use crate::render::{Theme, render};
use crate::state::ServiceState;
use crate::taskbar::{self, Monitor, Taskbar};
use crate::text::{GdiText, TextRaster};
use crate::tray_area::{Failure, Reading, TrayAreaReader};
use crate::view::{RowView, row_view};

/// 1つのタスクバーで描き直した結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// `rect`（タスクバーのクライアント座標）に置いた。
    Placed(Rect),
    /// タスクバーの大きさが読めない。
    NoTaskbar,
    /// 表示する行が無い（バーを全て off にした）。
    NoRows,
    /// 入る場所が無い。
    NoRoom,
    /// 時計などの位置を読んでいる途中（読み終えたら置く）。
    Reading,
    /// 時計などの位置が読めない。
    NoTrayArea(String),
    Failed(String),
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Shown::Placed(r) => write!(f, "placed at ({}, {}) size {}x{}", r.x, r.y, r.w, r.h),
            Shown::NoTaskbar => write!(f, "cannot read the taskbar, hidden"),
            Shown::NoRows => write!(f, "no rows, hidden"),
            Shown::NoRoom => write!(f, "no room, hidden"),
            Shown::Reading => write!(f, "reading the clock position, hidden"),
            Shown::NoTrayArea(message) => write!(f, "cannot read the clock position, hidden: {message}"),
            Shown::Failed(message) => write!(f, "failed, hidden: {message}"),
        }
    }
}

/// タスクバーを表示の対象にするか。モニターの指定は、識別子の完全一致。
fn is_chosen(choice: &TaskbarChoice, is_main: bool, monitor_id: Option<&str>) -> bool {
    match choice {
        TaskbarChoice::Main => is_main,
        TaskbarChoice::All => true,
        TaskbarChoice::Monitor(id) => monitor_id == Some(id.as_str()),
    }
}

/// 表示するタスクバー（`taskbars` の中の位置）と、モニターの指定の代わりにメインを使ったか。
/// `taskbars` は、タスクバーごとの「メインか」と「モニターの識別子」の組。指定したモニターのタスクバーが無い間
/// （未接続など）は、メインのタスクバーに出す。設定は変えないので、そのモニターのタスクバーが現れたら戻る。
fn choose(choice: &TaskbarChoice, taskbars: &[(bool, Option<&str>)]) -> (Vec<usize>, bool) {
    let positions = |pick: &dyn Fn(bool, Option<&str>) -> bool| {
        taskbars.iter().enumerate().filter(|(_, (is_main, id))| pick(*is_main, *id)).map(|(i, _)| i).collect::<Vec<_>>()
    };
    let chosen = positions(&|is_main, id| is_chosen(choice, is_main, id));
    if chosen.is_empty() && matches!(choice, TaskbarChoice::Monitor(_)) {
        return (positions(&|is_main, _| is_main), true);
    }
    (chosen, false)
}

/// ログに書くタスクバーの名前。
fn taskbar_label(taskbar: &Taskbar) -> String {
    let kind = if taskbar.is_main { "main" } else { "secondary" };
    match &taskbar.monitor {
        Some(monitor) => format!("taskbar {kind} {}", monitor.name),
        None => format!("taskbar {kind}"),
    }
}

/// タスクバーの向きと太さ。
fn orientation(surroundings: &Surroundings) -> Orientation {
    if surroundings.is_vertical() {
        Orientation::Vertical { width: surroundings.width }
    } else {
        Orientation::Horizontal { height: surroundings.height }
    }
}

/// レイアウトの全体をタスクバーのどこに置くか。入らなければ `None`。
fn arrange(surroundings: &Surroundings, layout: &Layout) -> Option<Rect> {
    let length = if surroundings.is_vertical() { layout.height } else { layout.width };
    place(surroundings, length)
}

/// 表示する行（取得の順）。2本とも off のサービスは行にしない。
fn rows(states: &[(ServiceId, ServiceState)], bars: &BarToggles, now: i64) -> Vec<RowView> {
    states.iter().filter_map(|(id, state)| row_view(*id, state, bars.of(*id), now)).collect()
}

/// 時計などの位置の読み取りを、今のタスクバーに使えるか。
enum TrayArea<'a> {
    Ready(&'a [Rect]),
    Failed(&'a str),
    /// 読んだ結果が無いか、読んだ後にタスクバーが動いた。
    Missing,
}

/// 読んだときと今で、タスクバーのウィンドウの矩形が同じなら、その結果を使う。
fn tray_area<'a>(reading: Option<&'a Reading>, window: Rect) -> TrayArea<'a> {
    match reading {
        Some(reading) if reading.window == window => match &reading.area {
            Ok(rects) => TrayArea::Ready(rects),
            Err(Failure::Other(message)) => TrayArea::Failed(message),
            Err(Failure::TaskbarMoved) => TrayArea::Missing,
        },
        _ => TrayArea::Missing,
    }
}

/// 時計などの位置を読み直す間隔（読み直す間は前の結果を使い続ける）。
const TRAY_REREAD: Duration = Duration::from_secs(10);

/// 1つのタスクバーに描いた内容。前回と同じなら描き直さない。
#[derive(Debug, Clone, PartialEq)]
struct Drawn {
    rect: Rect,
    dpi: u32,
    dark: bool,
    rows: Vec<RowView>,
}

/// 時計などの位置を（読み直しを含めて）読むか。読んだ結果が無い、読んだ後にタスクバーが動いた、
/// または読んでから `TRAY_REREAD` 以上たったときに読む。`reading` は結果と、届いてからの時間。
fn needs_reading(reading: Option<(&Reading, Duration)>, window: Rect) -> bool {
    reading.is_none_or(|(reading, age)| reading.window != window || age >= TRAY_REREAD)
}

/// バーのウィンドウと、描くのに使うもの。UI のスレッドで作って使う。
pub struct Display {
    instance: HINSTANCE,
    /// バーのクリックを知らせる先。
    notify: Notify,
    choice: TaskbarChoice,
    bars_shown: BarToggles,
    text: GdiText,
    bars: Vec<BarWindow>,
    /// タスクバー（HWND の値）ごとの、最後に描いた内容。
    drawn: HashMap<isize, Drawn>,
    /// タスクバーごとのモニター（タスクバーの組が変わったときだけ読み直す）。
    monitors: HashMap<isize, Option<Monitor>>,
    reader: TrayAreaReader,
    /// タスクバーごとの、時計などの位置の読み取りと、それが届いた時刻。
    readings: HashMap<isize, (Reading, Instant)>,
    /// 読み取りを頼んで、まだ結果が届いていないタスクバー。
    requested: HashSet<isize>,
}

impl Display {
    /// `tray_read` は、時計などの位置を読み終えたときに読み取りのスレッドから呼ぶ（UI のスレッドへ知らせる）。
    /// バーがクリックされたら、`notify` に知らせる。
    pub fn new(
        instance: HINSTANCE,
        notify: Notify,
        choice: TaskbarChoice,
        bars_shown: BarToggles,
        tray_read: Box<dyn Fn() + Send>,
    ) -> Result<Display, String> {
        bar::register_class(instance)?;
        Ok(Display {
            instance,
            notify,
            choice,
            bars_shown,
            text: GdiText::new()?,
            bars: Vec::new(),
            drawn: HashMap::new(),
            monitors: HashMap::new(),
            reader: TrayAreaReader::start(tray_read),
            readings: HashMap::new(),
            requested: HashSet::new(),
        })
    }

    /// 表示するタスクバーとバーを変える（変わったところは次の `refresh` で描き直す）。
    pub fn configure(&mut self, choice: TaskbarChoice, bars_shown: BarToggles) {
        self.choice = choice;
        self.bars_shown = bars_shown;
    }

    /// エクスプローラーが再起動した。HWND の値は使い回されうるので、タスクバーについて覚えたことを捨てる。
    pub fn forget_taskbars(&mut self) {
        self.bars.clear();
        self.drawn.clear();
        self.monitors.clear();
        self.readings.clear();
        self.requested.clear();
    }

    /// 届いた読み取りの結果を取り込む。位置が前と変わった読み取りを、1行ずつ返す。
    pub fn take_readings(&mut self) -> Vec<String> {
        let mut changed = Vec::new();
        for reading in self.reader.take() {
            self.requested.remove(&reading.taskbar);
            // 読んでいる間にタスクバーが動いたら、前の結果も捨てて、次の見直しで読み直す。
            if reading.area == Err(Failure::TaskbarMoved) {
                self.readings.remove(&reading.taskbar);
                continue;
            }
            let before = self.readings.get(&reading.taskbar).map(|(r, _)| (&r.window, &r.area));
            if before != Some((&reading.window, &reading.area)) {
                changed.push(format!(
                    "tray area {:?} read in {} ms: {:?}",
                    reading.taskbar, reading.elapsed_ms, reading.area
                ));
            }
            self.readings.insert(reading.taskbar, (reading, Instant::now()));
        }
        changed
    }

    /// 今の状態を、選んだタスクバーに描いて置く。前回と同じ内容なら描き直さない。
    /// 置けないタスクバーでは隠す。テーマの明暗を1行、続いてタスクバーごとに結果を1行で返す。
    pub fn refresh(&mut self, states: &[(ServiceId, ServiceState)], now: i64) -> Vec<String> {
        let windows = taskbar::taskbar_windows();
        let keys: HashSet<isize> = windows.iter().map(|(hwnd, _)| hwnd.0 as isize).collect();
        // 無くなったタスクバーについて覚えたことを捨て、新しいタスクバーのモニターだけを読む。
        self.monitors.retain(|key, _| keys.contains(key));
        self.readings.retain(|key, _| keys.contains(key));
        for (hwnd, _) in &windows {
            self.monitors.entry(hwnd.0 as isize).or_insert_with(|| taskbar::monitor_of(*hwnd));
        }
        let all: Vec<Taskbar> = windows
            .into_iter()
            .map(|(hwnd, is_main)| Taskbar { hwnd, is_main, monitor: self.monitors[&(hwnd.0 as isize)].clone() })
            .collect();
        let kinds: Vec<(bool, Option<&str>)> =
            all.iter().map(|t| (t.is_main, t.monitor.as_ref().map(|m| m.id.as_str()))).collect();
        let (positions, instead) = choose(&self.choice, &kinds);
        let taskbars: Vec<&Taskbar> = positions.iter().map(|&i| &all[i]).collect();
        // 壊れたバーと、選んだタスクバーに無いバーを外す（捨てると壊す）。
        self.bars.retain(|bar| bar.is_alive() && taskbars.iter().any(|t| t.hwnd == bar.parent()));
        self.drawn.retain(|key, _| taskbars.iter().any(|t| t.hwnd.0 as isize == *key));
        if taskbars.is_empty() {
            return vec![format!("taskbar: none matches {:?}", self.choice)];
        }
        let dark = taskbar::is_dark();
        let rows = rows(states, &self.bars_shown, now);
        let theme = format!("theme: {}", if dark { "dark" } else { "light" });
        let instead = instead.then(|| format!("taskbar: {:?} is not found; using the main taskbar", self.choice));
        let placed = taskbars.iter().map(|taskbar| {
            let shown = self.show_on(taskbar.hwnd, &rows, dark);
            if !matches!(shown, Shown::Placed(_)) {
                self.drawn.remove(&(taskbar.hwnd.0 as isize));
                if let Some(bar) = self.bars.iter().find(|bar| bar.parent() == taskbar.hwnd) {
                    bar.hide();
                }
            }
            format!("{}: {shown}", taskbar_label(taskbar))
        });
        std::iter::once(theme).chain(instead).chain(placed).collect()
    }

    fn show_on(&mut self, taskbar: HWND, rows: &[RowView], dark: bool) -> Shown {
        let (Some(mut surroundings), Some(window)) = (taskbar::surroundings(taskbar), taskbar::window_rect(taskbar))
        else {
            return Shown::NoTaskbar;
        };
        let key = taskbar.0 as isize;
        if surroundings.anchor.is_none() {
            // 通知領域の HWND が無い（サブ）。時計などの位置を別のスレッドで読み、届いた結果で置く。
            // 時計は後から出ることがあるので、間隔をおいて読み直す（読み直す間は前の結果を使う）。
            let due = needs_reading(self.readings.get(&key).map(|(r, at)| (r, at.elapsed())), window);
            if due && self.requested.insert(key) {
                self.reader.request(taskbar);
            }
            match tray_area(self.readings.get(&key).map(|(r, _)| r), window) {
                TrayArea::Ready(rects) => surroundings = surroundings.with_tray_area(rects),
                TrayArea::Failed(message) => return Shown::NoTrayArea(message.to_string()),
                TrayArea::Missing => return Shown::Reading,
            }
        }
        let dpi = taskbar::dpi(taskbar);
        let text = &mut self.text;
        let mut measure = |s: &str, role: FontRole| text.measure(s, font_spec(role, dpi));
        let Some(placed) = layout(orientation(&surroundings), dpi, rows, &mut measure) else {
            return if rows.is_empty() { Shown::NoRows } else { Shown::NoRoom };
        };
        let Some(rect) = arrange(&surroundings, &placed) else { return Shown::NoRoom };
        let drawn = Drawn { rect, dpi, dark, rows: rows.to_vec() };
        let has_bar = self.bars.iter().any(|bar| bar.parent() == taskbar);
        if has_bar && self.drawn.get(&key) == Some(&drawn) {
            return Shown::Placed(rect);
        }
        if !has_bar {
            match BarWindow::create(self.instance, taskbar, self.notify) {
                Ok(bar) => self.bars.push(bar),
                Err(message) => return Shown::Failed(message),
            }
        }
        let pixmap = render(rows, &placed, &Theme::for_taskbar(dark), dpi, &mut self.text);
        let result = self.bars.iter().find(|bar| bar.parent() == taskbar).map(|bar| bar.show(rect, &pixmap));
        match result {
            Some(Ok(())) => {
                self.drawn.insert(key, drawn);
                Shown::Placed(rect)
            }
            Some(Err(message)) => {
                // 描けなかったバーは壊して、次の見直しで作り直す。
                self.bars.retain(|bar| bar.parent() != taskbar);
                Shown::Failed(message)
            }
            None => Shown::Failed("no bar window".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_of(width: i32, height: i32) -> Layout {
        Layout { width, height, label_style: crate::view::LabelStyle::Short, rows: Vec::new() }
    }

    #[test]
    fn orientation_follows_the_longer_side() {
        let vertical = Surroundings { width: 160, height: 1440, anchor: None, avoid: vec![] };
        assert_eq!(orientation(&vertical), Orientation::Vertical { width: 160 });
        let horizontal = Surroundings { width: 1920, height: 48, anchor: None, avoid: vec![] };
        assert_eq!(orientation(&horizontal), Orientation::Horizontal { height: 48 });
    }

    #[test]
    fn arrange_uses_the_length_along_the_taskbar() {
        let vertical = Surroundings { width: 160, height: 1440, anchor: Some(1137), avoid: vec![] };
        assert_eq!(arrange(&vertical, &layout_of(160, 66)), Some(Rect { x: 0, y: 1071, w: 160, h: 66 }));
        let horizontal = Surroundings { width: 1920, height: 48, anchor: Some(1700), avoid: vec![] };
        assert_eq!(arrange(&horizontal, &layout_of(300, 48)), Some(Rect { x: 1400, y: 0, w: 300, h: 48 }));
        assert_eq!(arrange(&horizontal, &layout_of(1701, 48)), None);
    }

    #[test]
    fn choice_selects_taskbars() {
        let id = r"\\?\DISPLAY#DELF016#1";
        assert!(is_chosen(&TaskbarChoice::Main, true, Some(id)));
        assert!(!is_chosen(&TaskbarChoice::Main, false, Some(id)));
        assert!(is_chosen(&TaskbarChoice::All, false, None));
        let monitor = TaskbarChoice::Monitor(id.to_string());
        assert!(is_chosen(&monitor, false, Some(id)));
        assert!(!is_chosen(&monitor, true, Some(r"\\?\DISPLAY#OTHER#1")));
        assert!(!is_chosen(&monitor, false, None));
        // 部分一致では選ばない。
        assert!(!is_chosen(&monitor, false, Some(r"\\?\DISPLAY#DELF016#10")));
    }

    #[test]
    fn missing_monitor_falls_back_to_the_main_taskbar() {
        let taskbars = [(false, Some("A")), (true, Some("M")), (false, None)];
        let monitor = |id: &str| TaskbarChoice::Monitor(id.to_string());
        assert_eq!(choose(&monitor("A"), &taskbars), (vec![0], false));
        // 指定したモニターのタスクバーが無ければ、メインに出す。
        assert_eq!(choose(&monitor("GONE"), &taskbars), (vec![1], true));
        assert_eq!(choose(&TaskbarChoice::Main, &taskbars), (vec![1], false));
        assert_eq!(choose(&TaskbarChoice::All, &taskbars), (vec![0, 1, 2], false));
        // メインのタスクバーも無ければ、どこにも出さない。
        assert_eq!(choose(&monitor("GONE"), &[(false, Some("A"))]), (vec![], true));
        assert_eq!(choose(&monitor("A"), &[]), (vec![], true));
    }

    #[test]
    fn tray_area_is_read_again_when_old_or_moved() {
        let window = Rect { x: 2560, y: 360, w: 160, h: 1080 };
        let reading = Reading { taskbar: 1, window, area: Ok(vec![]), elapsed_ms: 0 };
        assert!(needs_reading(None, window));
        assert!(!needs_reading(Some((&reading, Duration::ZERO)), window));
        assert!(!needs_reading(Some((&reading, TRAY_REREAD - Duration::from_millis(1))), window));
        assert!(needs_reading(Some((&reading, TRAY_REREAD)), window));
        assert!(needs_reading(Some((&reading, Duration::ZERO)), Rect { y: 0, ..window }));
    }

    #[test]
    fn tray_area_is_used_only_while_the_taskbar_stays() {
        let window = Rect { x: 2560, y: 360, w: 160, h: 1080 };
        let clock = Rect { x: 19, y: 1036, w: 122, h: 36 };
        let ok = Reading { taskbar: 1, window, area: Ok(vec![clock]), elapsed_ms: 0 };
        assert!(matches!(tray_area(Some(&ok), window), TrayArea::Ready([c]) if *c == clock));
        assert!(matches!(tray_area(Some(&ok), Rect { h: 1000, ..window }), TrayArea::Missing));
        assert!(matches!(tray_area(None, window), TrayArea::Missing));
        let failed = Reading { taskbar: 1, window, area: Err(Failure::Other("timeout".to_string())), elapsed_ms: 0 };
        assert!(matches!(tray_area(Some(&failed), window), TrayArea::Failed("timeout")));
    }
}
