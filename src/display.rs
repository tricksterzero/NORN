//! 取得の状態を、メインのタスクバーに埋め込んだバーに描く。

use std::fmt;

use windows::Win32::Foundation::HINSTANCE;

use crate::bar::{self, BarWindow};
use crate::layout::{FontRole, Layout, Orientation, Rect, font_spec, layout};
use crate::placement::{Surroundings, place};
use crate::poller::ServiceId;
use crate::render::{Theme, render};
use crate::state::ServiceState;
use crate::taskbar;
use crate::text::{GdiText, TextRaster};
use crate::view::{RowView, Toggles, row_view};

/// 描き直した結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Shown {
    /// `rect`（タスクバーのクライアント座標）に置いた。
    Placed(Rect),
    /// タスクバーが見つからない。
    NoTaskbar,
    /// 表示する行が無い（バーを全て off にした）。
    NoRows,
    /// 入る場所が無い。
    NoRoom,
    Failed(String),
}

impl fmt::Display for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Shown::Placed(r) => write!(f, "taskbar: placed at ({}, {}) size {}x{}", r.x, r.y, r.w, r.h),
            Shown::NoTaskbar => write!(f, "taskbar: not found, hidden"),
            Shown::NoRows => write!(f, "taskbar: no rows, hidden"),
            Shown::NoRoom => write!(f, "taskbar: no room, hidden"),
            Shown::Failed(message) => write!(f, "taskbar: failed, hidden: {message}"),
        }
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

/// 表示する行（取得の順）。
fn rows(states: &[(ServiceId, ServiceState)], toggles: Toggles, now: i64) -> Vec<RowView> {
    states.iter().filter_map(|(id, state)| row_view(*id, state, toggles, now)).collect()
}

/// バーのウィンドウと、描くのに使うもの。UI のスレッドで作って使う。
pub struct Display {
    instance: HINSTANCE,
    text: GdiText,
    theme: Theme,
    bar: Option<BarWindow>,
}

impl Display {
    pub fn new(instance: HINSTANCE) -> Result<Display, String> {
        bar::register_class(instance)?;
        Ok(Display { instance, text: GdiText::new()?, theme: Theme::for_taskbar(taskbar::is_dark()), bar: None })
    }

    /// 今の状態を描いて、入る場所に置く。置けなければ隠す。
    pub fn refresh(&mut self, states: &[(ServiceId, ServiceState)], now: i64) -> Shown {
        let shown = self.try_show(states, now);
        if !matches!(shown, Shown::Placed(_))
            && let Some(bar) = &self.bar
        {
            bar.hide();
        }
        shown
    }

    fn try_show(&mut self, states: &[(ServiceId, ServiceState)], now: i64) -> Shown {
        let Some(taskbar) = taskbar::main_taskbar() else { return Shown::NoTaskbar };
        let Some(surroundings) = taskbar::surroundings(taskbar) else { return Shown::NoTaskbar };
        let rows = rows(states, Toggles::ALL, now);
        let dpi = taskbar::dpi(taskbar);
        let text = &mut self.text;
        let mut measure = |s: &str, role: FontRole| text.measure(s, font_spec(role, dpi));
        let Some(placed) = layout(orientation(&surroundings), dpi, &rows, &mut measure) else {
            return if rows.is_empty() { Shown::NoRows } else { Shown::NoRoom };
        };
        let Some(rect) = arrange(&surroundings, &placed) else { return Shown::NoRoom };
        // エクスプローラーが落ちて壊れた、またはタスクバーが作り直されたら、作り直す。
        if self.bar.as_ref().is_none_or(|bar| !bar.is_alive() || bar.parent() != taskbar) {
            self.bar = None;
            match BarWindow::create(self.instance, taskbar) {
                Ok(bar) => self.bar = Some(bar),
                Err(message) => return Shown::Failed(message),
            }
        }
        let pixmap = render(&rows, &placed, &self.theme, dpi, &mut self.text);
        match self.bar.as_ref().map(|bar| bar.show(rect, &pixmap)) {
            Some(Ok(())) => Shown::Placed(rect),
            Some(Err(message)) => Shown::Failed(message),
            None => Shown::Failed("no bar window".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout_of(width: i32, height: i32) -> Layout {
        Layout { width, height, rows: Vec::new() }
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
}
