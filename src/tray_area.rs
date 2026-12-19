//! 通知領域の HWND が無いタスクバー（サブのモニターのタスクバー）で、時計など通知まわりの要素の位置を読む。
//!
//! これらの要素は XAML で描かれていて HWND が無いので、UI オートメーションで読む。
//! UI オートメーションはエクスプローラーとやり取りして待つことがあるので、UI のスレッドでは呼ばず、別のスレッドで読む。
//! 読み終えたら結果を送り、`notify` で UI のスレッドに知らせる。

use std::sync::mpsc::{self, Receiver, Sender};

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomation2, TreeScope_Descendants};
use windows::core::Interface;

use crate::layout::Rect;
use crate::taskbar;

/// UI オートメーションの1回の問い合わせを待つ上限（ミリ秒）。
const TIMEOUT_MS: u32 = 2000;

/// 通知まわりの要素のクラス名の頭（時計は `SystemTray.OmniButton` など）。
const TRAY_CLASS_PREFIX: &str = "SystemTray.";

/// 読めなかった理由。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// 読んでいる間にタスクバーが動いた（読み直せばよい）。
    TaskbarMoved,
    /// タスクバーが無くなった、UI オートメーションが失敗したなど。
    Other(String),
}

/// 1つのタスクバーの読み取りの結果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reading {
    /// タスクバーの HWND（値）。
    pub taskbar: isize,
    /// 読んだときのタスクバーのウィンドウの矩形（スクリーン座標）。これが変わったら読み直す。
    pub window: Rect,
    /// 要素の矩形（タスクバーのクライアント座標）。読めなかったときはその理由。
    pub area: Result<Vec<Rect>, Failure>,
    /// 読むのにかかった時間（ミリ秒）。
    pub elapsed_ms: u128,
}

/// UI オートメーションの要素を、通知まわりのものとして数えるか。
fn is_tray_element(class_name: &str, offscreen: bool, rect: Rect) -> bool {
    class_name.starts_with(TRAY_CLASS_PREFIX) && !offscreen && rect.w > 0 && rect.h > 0
}

/// 読み取りのスレッドへの依頼口。落とすと、スレッドは今の読み取りを終えてから止まる（止まるのは待たない）。
pub struct TrayAreaReader {
    requests: Sender<isize>,
    results: Receiver<Reading>,
}

impl TrayAreaReader {
    pub fn start(notify: Box<dyn Fn() + Send>) -> TrayAreaReader {
        let (requests, requested) = mpsc::channel();
        let (send, results) = mpsc::channel();
        std::thread::spawn(move || worker(requested, send, notify));
        TrayAreaReader { requests, results }
    }

    /// `taskbar` を読む依頼を送る（結果は `take` で受け取る）。
    pub fn request(&self, taskbar: HWND) {
        let _ = self.requests.send(taskbar.0 as isize);
    }

    /// 届いている結果を全て受け取る。
    pub fn take(&self) -> Vec<Reading> {
        self.results.try_iter().collect()
    }
}

fn worker(requested: Receiver<isize>, results: Sender<Reading>, notify: Box<dyn Fn() + Send>) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let automation = if initialized { create_automation() } else { Err("CoInitializeEx failed".to_string()) };
    for taskbar in requested {
        let reading = read(automation.as_ref(), HWND(taskbar as _));
        if results.send(reading).is_err() {
            break;
        }
        notify();
    }
    drop(automation);
    if initialized {
        unsafe { CoUninitialize() };
    }
}

fn create_automation() -> Result<IUIAutomation, String> {
    let automation: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("CoCreateInstance(CUIAutomation): {e}"))?;
    // エクスプローラーが応答しないときに、いつまでも待たないようにする。
    if let Ok(timeouts) = automation.cast::<IUIAutomation2>() {
        unsafe {
            let _ = timeouts.SetConnectionTimeout(TIMEOUT_MS);
            let _ = timeouts.SetTransactionTimeout(TIMEOUT_MS);
        }
    }
    Ok(automation)
}

fn read(automation: Result<&IUIAutomation, &String>, taskbar: HWND) -> Reading {
    let started = std::time::Instant::now();
    let before = taskbar::window_rect(taskbar);
    let area = match automation {
        Ok(automation) => find_area(automation, taskbar),
        Err(message) => Err(Failure::Other(message.clone())),
    };
    let after = taskbar::window_rect(taskbar);
    let window = after.unwrap_or_default();
    let area = match (before, after) {
        (Some(before), Some(after)) if before == after => {
            area.map(|rects| rects.into_iter().map(|rect| taskbar::screen_to_client(taskbar, rect)).collect())
        }
        (Some(_), Some(_)) => Err(Failure::TaskbarMoved),
        _ => Err(Failure::Other("the taskbar is gone".to_string())),
    };
    Reading { taskbar: taskbar.0 as isize, window, area, elapsed_ms: started.elapsed().as_millis() }
}

/// 通知まわりの要素の矩形（スクリーン座標）。
fn find_area(automation: &IUIAutomation, taskbar: HWND) -> Result<Vec<Rect>, Failure> {
    let found = (|| -> windows::core::Result<Vec<Rect>> {
        unsafe {
            let root = automation.ElementFromHandle(taskbar)?;
            let condition = automation.CreateTrueCondition()?;
            let elements = root.FindAll(TreeScope_Descendants, &condition)?;
            let mut rects = Vec::new();
            for index in 0..elements.Length()? {
                let element = elements.GetElement(index)?;
                let class_name = String::from_utf16_lossy(&element.CurrentClassName()?);
                if !class_name.starts_with(TRAY_CLASS_PREFIX) {
                    continue;
                }
                let RECT { left, top, right, bottom } = element.CurrentBoundingRectangle()?;
                let rect = Rect { x: left, y: top, w: right - left, h: bottom - top };
                if is_tray_element(&class_name, element.CurrentIsOffscreen()?.as_bool(), rect) {
                    rects.push(rect);
                }
            }
            Ok(rects)
        }
    })();
    found.map_err(|e| Failure::Other(format!("UI Automation: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tray_elements_are_visible_system_tray_classes() {
        let rect = Rect { x: 0, y: 0, w: 10, h: 10 };
        assert!(is_tray_element("SystemTray.OmniButton", false, rect));
        assert!(is_tray_element("SystemTray.OmniButtonLeft", false, rect));
        assert!(!is_tray_element("SystemTray.OmniButton", true, rect));
        assert!(!is_tray_element("SystemTray.OmniButton", false, Rect { w: 0, ..rect }));
        assert!(!is_tray_element("SystemTray.OmniButton", false, Rect { h: 0, ..rect }));
        assert!(!is_tray_element("Taskbar.TaskListButtonAutomationPeer", false, rect));
        assert!(!is_tray_element("systemtray.omnibutton", false, rect));
    }
}
