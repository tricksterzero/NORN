//! 常駐の土台: 隠したトップレベルのウィンドウとメッセージループ。
//!
//! 隠したウィンドウはメッセージ専用のウィンドウにしない（エクスプローラーの再起動で送られる
//! `TaskbarCreated` はトップレベルのウィンドウにだけ届き、メッセージ専用のウィンドウには届かない）。
//! 取得のスレッドは状態が変わると `WM_NORN_STATE` を投げるだけで、UI のスレッドは取得を待たない。
//! 状態が変わるたびに、選んだタスクバーに埋め込んだバーを描き直す。
//! 時計などの位置の読み取りのスレッドも、読み終えると `WM_NORN_TRAY` を投げるだけにする。
//! タスクバーの大きさ・向き・ほかのアプリの子ウィンドウ・DPI・明暗の変化は通知が来ないものがあるので、
//! 2 秒ごとに見直し、変わったときだけ描き直す。エクスプローラーの再起動は `TaskbarCreated` で知る。
//! バーの右クリックで、このウィンドウがメニューを出す。メニューの間に届いた閉じる要求（`WM_CLOSE`・
//! `--exit-after` のタイマー）は、メニューを閉じてから、メニューを出した処理が戻った後にウィンドウを壊す。
//! 設定のダイアログ（モードレス）とポップアップはこのウィンドウのコンテキストが持ち、閉じる要求
//! （`WM_NORN_SETTINGS_CLOSED`・`WM_NORN_POPUP_CLOSED`）を受けて壊す。このウィンドウが壊れるときも、コンテキストと
//! 一緒に壊れる。ポップアップは、バーの左クリックで開き、開いているときの同じバーの左クリックで閉じる。
//! 新しいバージョンの確認は別のスレッドで行い、結果を置いて `WM_NORN_UPDATE` を投げる。新しいバージョンがあれば、
//! ポップアップとメニューに出す。メニューから選ぶと、更新の案内（ページを開く・winget のコマンド）を出す。
//! 画面ロックとその解除はセッションの通知（`WM_WTSSESSION_CHANGE`）で知り、取得のスレッドと共有するフラグに置く。

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    NOTIFY_FOR_THIS_SESSION, WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW, GetWindowLongPtrW,
    MSG, PostMessageW, PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW,
    TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY, WM_DRAWITEM, WM_MEASUREITEM, WM_NCDESTROY, WM_TIMER,
    WM_WTSSESSION_CHANGE, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_POPUP, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
};
use windows::core::{PCWSTR, w};

use crate::bar::Notify;
use crate::config::{self, Config, TaskbarChoice};
use crate::display::Display;
use crate::lang::{self, Language, Text, fill, text};
use crate::menu::{self, Command, ModalState};
use crate::poller::{self, Environment, Poller, Sources};
use crate::popup::{self, PopupWindow};
use crate::settings::{self, SettingsWindow};
use crate::taskbar::{self, Monitor};
use crate::update::{self, Check, Checker, Install, NewSource, Release};
use crate::{autostart, clipboard, idle, log, report, time};

/// 取得の状態が変わった（取得のスレッドから投げる）。
pub const WM_NORN_STATE: u32 = WM_APP + 1;
/// 時計などの位置を読み終えた（読み取りのスレッドから投げる）。
const WM_NORN_TRAY: u32 = WM_APP + 2;
/// バーが右クリックされた（バーのウィンドウから投げる。`LPARAM` は画面の座標）。
const WM_NORN_MENU: u32 = WM_APP + 3;
/// 設定のダイアログを閉じる（ダイアログの OK・キャンセルなどから投げる）。
const WM_NORN_SETTINGS_CLOSED: u32 = WM_APP + 4;
/// バーが左クリックされた（バーのウィンドウから投げる。`WPARAM` はバーの HWND）。
const WM_NORN_POPUP: u32 = WM_APP + 5;
/// ポップアップを閉じる（ポップアップが前面でなくなったとき・Esc で投げる。`WPARAM` はポップアップの HWND）。
const WM_NORN_POPUP_CLOSED: u32 = WM_APP + 6;
/// 新しいバージョンの確認の結果を置いた（確認のスレッドから投げる）。
const WM_NORN_UPDATE: u32 = WM_APP + 7;
/// `--exit-after` のタイマー。
const TIMER_EXIT: usize = 1;
/// タスクバーの様子（大きさ・向き・ほかのアプリの子ウィンドウ・DPI・明暗）を見直すタイマー。
const TIMER_FOLLOW: usize = 2;
/// 見直す間隔（ミリ秒）。変化が無ければ描き直さない。
const FOLLOW_INTERVAL_MS: u32 = 2000;
const CLASS_NAME: PCWSTR = w!("NORN.Host");

/// 隠したウィンドウのコンテキスト。`GWLP_USERDATA` に置き、共有参照で取り出す。
struct HostContext {
    instance: HINSTANCE,
    poller: Poller,
    display: RefCell<Display>,
    /// 最後にログへ書いた状態と置き場所（同じ内容を繰り返し書かない）。
    last_report: RefCell<String>,
    last_shown: RefCell<String>,
    /// エクスプローラーがタスクバーを作り直したときに送るメッセージ（`RegisterWindowMessageW` の値）。
    taskbar_created: u32,
    /// 設定ファイルの設定（起動の引数で上書きする前のもの。設定のダイアログはこれを開き、OK で置き換える）。
    config: RefCell<Config>,
    /// 設定ファイルの場所。決まらなければ（`APPDATA` が無い）`None` で、保存できない。
    config_path: Option<PathBuf>,
    /// 起動の引数で選んだタスクバー（設定より優先する。設定のダイアログで OK を押すと外す）。
    taskbar_override: RefCell<Option<TaskbarChoice>>,
    /// メニューとダイアログの文言の言語。
    language: Cell<Language>,
    /// 右クリックのメニューの状態。
    modal: ModalState,
    /// 開いている設定のダイアログ。
    settings: RefCell<Option<SettingsWindow>>,
    /// 開いているポップアップ。
    popup: RefCell<Option<PopupWindow>>,
    /// 新しいバージョンの確認先を作る（確認を on にするたびに作る）。
    latest: NewSource,
    /// 確認のスレッド（確認が off なら `None`）。
    checker: RefCell<Option<Checker>>,
    /// 確認のスレッドが置いた、まだ受け取っていない結果。
    check_result: Arc<Mutex<Option<Check>>>,
    /// 分かっている新しいバージョン。
    newer: RefCell<Option<Release>>,
    /// 自動起動を登録するキー（`HKEY_CURRENT_USER` の下）。
    autostart_key: String,
    /// ページをブラウザーで開く（模擬の起動では、開かずにログに書く）。
    open_url: OpenUrl,
    /// 画面ロック中か（取得のスレッドが取得の間隔を決めるのに読む）。
    locked: Arc<AtomicBool>,
}

/// `text` が `last` と違えば、ログに書いて覚える。
fn print_if_changed(last: &RefCell<String>, text: String) {
    let mut last = last.borrow_mut();
    if *last != text {
        log::line(&text);
        *last = text;
    }
}

impl HostContext {
    /// 取得の状態が変わった。状態をログに書き、描き直す。
    fn update(&self) {
        print_if_changed(&self.last_report, report::describe_all(&self.poller.snapshot(), time::now_unix()));
        self.follow();
    }

    /// 描き直す（前回と同じ内容なら描かない）。置き場所が前に書いたものと違えば、ログに書く。
    fn follow(&self) {
        let states = self.poller.snapshot();
        let now = time::now_unix();
        // 描き直しの途中で同じ処理に戻ってきたら、今回は描かない（次の見直しで描く）。
        if let Ok(mut display) = self.display.try_borrow_mut() {
            let config = self.config.borrow();
            let choice = self.taskbar_override.borrow().clone().unwrap_or_else(|| config.taskbar.clone());
            display.configure(choice, config.bars);
            drop(config);
            let shown = display.refresh(&states, now);
            print_if_changed(&self.last_shown, shown.join("\n"));
        }
        self.update_popup(&states, now);
    }

    /// ポップアップの中身。
    fn popup_contents(&self, states: &[(poller::ServiceId, crate::state::ServiceState)], now: i64) -> popup::Contents {
        let bars = self.config.borrow().bars;
        let language = self.language.get();
        let sections = popup::sections(states, &bars, language, now, &|unix| time::local_time(unix, None));
        let notice = self.newer.borrow().as_ref().map(|release| fill(text(language, Text::UpdateNotice), &release.tag));
        popup::Contents { sections, notice }
    }

    /// 開いているポップアップを描き直す（変わっていなければ描かない）。バーが無くなっていたら閉じる。
    fn update_popup(&self, states: &[(poller::ServiceId, crate::state::ServiceState)], now: i64) {
        let Ok(mut slot) = self.popup.try_borrow_mut() else { return };
        let Some(open) = slot.as_mut() else { return };
        let result = match popup::placement_of(open.bar()) {
            Some(placement) => open.update(placement, self.popup_contents(states, now)),
            None => Err("the bar is gone".to_string()),
        };
        if let Err(message) = result {
            log::line(&format!("popup closed: {message}"));
            let closed = slot.take();
            drop(slot);
            drop(closed);
        }
    }

    /// バー `bar` の左クリック: 開いていれば閉じ、それが同じバーならそこまで。違えば `bar` の場所に開く。
    fn toggle_popup(&self, host: HWND, bar: HWND) {
        let closed = self.popup.borrow_mut().take();
        let same_bar = closed.as_ref().is_some_and(|open| open.bar() == bar);
        drop(closed);
        if same_bar {
            return;
        }
        let Some(placement) = popup::placement_of(bar) else { return };
        let contents = self.popup_contents(&self.poller.snapshot(), time::now_unix());
        if contents == popup::Contents::default() {
            return;
        }
        match PopupWindow::open(self.instance, host, WM_NORN_POPUP_CLOSED, bar, placement, contents) {
            Ok(open) => *self.popup.borrow_mut() = Some(open),
            Err(message) => log::line(&format!("popup: {message}")),
        }
    }

    /// 届いた時計などの位置を取り込んで、描き直す。
    fn take_tray_readings(&self) {
        if let Ok(mut display) = self.display.try_borrow_mut() {
            for line in display.take_readings() {
                log::line(&line);
            }
        }
        self.follow();
    }

    /// エクスプローラーがタスクバーを作り直した。覚えたことを捨てて置き直す（後は定期の見直しに任せる）。
    fn on_taskbar_created(&self) {
        log::line("TaskbarCreated");
        if let Ok(mut display) = self.display.try_borrow_mut() {
            display.forget_taskbars();
        }
        self.follow();
    }

    /// 右クリックのメニューを `point` に出し、選ばれた操作をする。
    fn show_menu(&self, hwnd: HWND, point: POINT) {
        let update = self.newer.borrow().as_ref().map(|release| release.tag.clone());
        let command = menu::track(hwnd, &self.modal, self.language.get(), point, update.as_deref());
        if self.modal.exit_pending() {
            // メニューの間に閉じる要求が来た。メニューは閉じたので、改めて閉じる。
            post_close(hwnd);
            return;
        }
        match command {
            Some(Command::Refresh) => {
                log::line("refresh requested");
                self.poller.refresh();
            }
            Some(Command::Settings) => self.open_settings(hwnd, point),
            Some(Command::Update) => self.guide_update(hwnd),
            Some(Command::Exit) => post_close(hwnd),
            None => {}
        }
    }

    /// 更新の案内: zip から使っていればリリースのページを開き、winget で入れていればコマンドをクリップボードに
    /// コピーして、メッセージボックスで案内する。
    fn guide_update(&self, hwnd: HWND) {
        let Some(release) = self.newer.borrow().clone() else { return };
        let exe = std::env::current_exe().unwrap_or_default();
        match update::install_of(&exe) {
            Install::Zip => {
                let url = release.page_url();
                log::line(&format!("update: opening {url}"));
                if let Err(message) = (self.open_url)(&url) {
                    log::line(&format!("update: {message}"));
                }
            }
            Install::Winget => {
                let command = update::winget_command();
                if let Err(message) = clipboard::copy_text(hwnd, &command) {
                    log::line(&format!("update: clipboard: {message}"));
                }
                let language = self.language.get();
                log::line("update: showing the winget guide");
                menu::message(
                    hwnd,
                    &self.modal,
                    text(language, Text::UpdateTitle),
                    &fill(text(language, Text::WingetGuide), &command),
                );
                if self.modal.exit_pending() {
                    // 案内の間に閉じる要求が来た。案内は閉じたので、改めて閉じる。
                    post_close(hwnd);
                }
            }
        }
    }

    /// 確認の設定に合わせて、確認のスレッドを始める・止める。止めたら、分かっている新しいバージョンも忘れる。
    fn sync_checker(&self, hwnd: HWND) {
        let on = self.config.borrow().check_updates;
        let mut checker = self.checker.borrow_mut();
        if on && checker.is_none() {
            let (slot, target) = (Arc::clone(&self.check_result), hwnd.0 as isize);
            *checker = Some(Checker::start(
                (self.latest)(),
                Box::new(move |check| {
                    *slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(check);
                    let _ = unsafe { PostMessageW(Some(HWND(target as _)), WM_NORN_UPDATE, WPARAM(0), LPARAM(0)) };
                }),
            ));
            log::line("update: checking enabled");
        } else if !on && checker.is_some() {
            *checker = None;
            *self.newer.borrow_mut() = None;
            log::line("update: checking disabled");
        }
    }

    /// 確認の結果を受け取る。確認が off なら（止める前に置かれた結果）捨てる。
    fn take_check_result(&self) {
        let Some(check) = self.check_result.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).take() else {
            return;
        };
        if self.checker.borrow().is_none() {
            return;
        }
        log::line(&update::describe(&check));
        match check {
            Check::Newer(release) => *self.newer.borrow_mut() = Some(release),
            Check::Current => *self.newer.borrow_mut() = None,
            // 分からなかったときは、前に分かったことを残す。
            Check::NoInfo(_) | Check::Failed(_) => {}
        }
        self.follow();
    }

    /// 設定のダイアログを `point` のあるモニターに開く。開いていれば前に出す。
    fn open_settings(&self, hwnd: HWND, point: POINT) {
        if let Some(window) = self.settings.borrow().as_ref() {
            window.bring_to_front();
            return;
        }
        let monitors: Vec<Monitor> =
            taskbar::all_taskbars().into_iter().filter_map(|taskbar| taskbar.monitor).collect();
        // HWND は値にして持つ（ダイアログより先にこのウィンドウが壊れても、`context` が `None` を返すだけ）。
        let target = hwnd.0 as isize;
        let exe = std::env::current_exe().unwrap_or_default();
        let created = SettingsWindow::create(
            self.config.borrow().clone(),
            autostart::is_registered(&self.autostart_key, &exe),
            &monitors,
            self.language.get(),
            point,
            Box::new(move |config, autostart| apply_settings(HWND(target as _), config, autostart)),
            Box::new(move || {
                let _ = unsafe { PostMessageW(Some(HWND(target as _)), WM_NORN_SETTINGS_CLOSED, WPARAM(0), LPARAM(0)) };
            }),
        );
        match created {
            Ok(window) => *self.settings.borrow_mut() = Some(window),
            Err(message) => log::line(&format!("settings: {message}")),
        }
    }

    /// 設定のダイアログの OK: 保存してから反映し、自動起動を変えたなら登録を書く。保存できなければ反映せず、
    /// ダイアログに出す文を返す。登録を書けなければ（設定は反映したまま）、ダイアログに出す文を返す。
    fn apply_settings(&self, hwnd: HWND, config: Config, autostart: Option<bool>) -> Result<(), String> {
        let language = self.language.get();
        let Some(path) = &self.config_path else {
            return Err(text(language, Text::NoConfigFolder).to_string());
        };
        config::save(path, &config).map_err(|error| {
            log::line(&format!("settings: cannot save {}: {error}", path.display()));
            fill(text(language, Text::SaveFailed), &error.to_string())
        })?;
        log::line(&format!("settings saved: {}", path.display()));
        self.language.set(config.language.resolve(lang::ui_language()));
        *self.taskbar_override.borrow_mut() = None;
        *self.config.borrow_mut() = config;
        self.sync_checker(hwnd);
        self.follow();
        if let Some(on) = autostart {
            let exe = std::env::current_exe()
                .map_err(|error| fill(text(language, Text::AutostartFailed), &error.to_string()))?;
            autostart::set(&self.autostart_key, &exe, on).map_err(|error| {
                log::line(&format!("autostart: {error}"));
                fill(text(language, Text::AutostartFailed), &error)
            })?;
            log::line(&format!("autostart: {} ({})", if on { "registered" } else { "removed" }, exe.display()));
        }
        Ok(())
    }
}

/// 設定のダイアログの OK（`hwnd` は常駐のウィンドウ）。
fn apply_settings(hwnd: HWND, config: Config, autostart: Option<bool>) -> Result<(), String> {
    match context(hwnd) {
        Some(context) => context.apply_settings(hwnd, config, autostart),
        None => Err("NORN is closing".to_string()),
    }
}

/// 閉じる要求を投げる（メニューを出した処理が戻ってから届く）。
fn post_close(hwnd: HWND) {
    let _ = unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// 閉じる要求。メニューを開いていれば、メニューだけ閉じる（壊すのはメニューから戻った後）。
fn close(hwnd: HWND) {
    if context(hwnd).is_some_and(|context| context.modal.request_exit()) {
        return;
    }
    let _ = unsafe { DestroyWindow(hwnd) };
}

/// `WM_CONTEXTMENU` の `LPARAM`（下位・上位の 16 ビットに、符号つきの画面の座標）を読む。
fn point_of(lparam: LPARAM) -> POINT {
    POINT { x: i32::from(lparam.0 as u16 as i16), y: i32::from((lparam.0 >> 16) as u16 as i16) }
}

/// `exit_after_secs` 秒後のタイマーのミリ秒（`SetTimer` は上限を超える値を上限に丸める）。
fn exit_timer_ms(exit_after_secs: u32) -> u32 {
    exit_after_secs.saturating_mul(1000)
}

/// ページをブラウザーで開く。
pub type OpenUrl = Box<dyn Fn(&str) -> Result<(), String>>;

/// 常駐のしかた。
pub struct Options {
    /// この秒数がたったら終わる。
    pub exit_after_secs: Option<u32>,
    /// 決まった取得の間隔（秒。模擬の取得で間隔を縮めるとき）。`None` なら操作の様子から決める。
    pub fixed_interval_secs: Option<u32>,
    /// 設定ファイルの設定。
    pub config: Config,
    /// 設定ファイルの場所（決まらなければ `None` で、保存できない）。
    pub config_path: Option<PathBuf>,
    /// 起動の引数で選んだタスクバー（設定より優先する）。
    pub taskbar_override: Option<TaskbarChoice>,
    /// メニューとダイアログの言語。
    pub language: Language,
    /// 新しいバージョンの確認先を作る。
    pub latest: NewSource,
    /// 自動起動を登録するキー（`HKEY_CURRENT_USER` の下）。
    pub autostart_key: String,
    /// ページをブラウザーで開く。
    pub open_url: OpenUrl,
}

/// 隠したウィンドウを作って取得を始め、ウィンドウが壊れるまでメッセージを回す。
pub fn run(sources: Sources, options: Options) -> Result<(), String> {
    let Options {
        exit_after_secs,
        fixed_interval_secs,
        config,
        config_path,
        taskbar_override,
        language,
        latest,
        autostart_key,
        open_url,
    } = options;
    let instance = unsafe { GetModuleHandleW(PCWSTR::null()) }.map_err(|e| format!("GetModuleHandleW: {e}"))?;
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: instance.into(),
        lpszClassName: CLASS_NAME,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 {
        return Err(format!("RegisterClassExW: {}", windows::core::Error::from_thread()));
    }
    // ツールウィンドウにして、表示しない（タスクバーのボタンも出さない）。
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS_NAME,
            w!("NORN"),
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
    .map_err(|e| format!("CreateWindowExW: {e}"))?;

    // HWND は Send でないので、値にしてほかのスレッドへ渡す。
    let target = hwnd.0 as isize;
    let post = move |msg: u32| {
        // ウィンドウが壊れた後は失敗するだけなので、結果は見ない。
        let _ = unsafe { PostMessageW(Some(HWND(target as _)), msg, WPARAM(0), LPARAM(0)) };
    };
    let notify = Notify { host: hwnd, context_menu: WM_NORN_MENU, left_click: WM_NORN_POPUP };
    let choice = taskbar_override.clone().unwrap_or_else(|| config.taskbar.clone());
    let tray_read = Box::new(move || post(WM_NORN_TRAY));
    let display = match popup::register_class(instance.into())
        .and_then(|()| Display::new(instance.into(), notify, choice, config.bars, tray_read))
    {
        Ok(display) => display,
        Err(message) => {
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(message);
        }
    };
    let locked = Arc::new(AtomicBool::new(false));
    let locked_for_poller = Arc::clone(&locked);
    let poller = Poller::start(
        sources,
        Environment {
            clock: Box::new(time::now_unix),
            activity: Box::new(move || idle::current_activity(locked_for_poller.load(Ordering::Relaxed))),
            on_change: Box::new(move || post(WM_NORN_STATE)),
            tick: poller::tick_for(fixed_interval_secs.map(i64::from)),
            fixed_interval_secs: fixed_interval_secs.map(i64::from),
        },
    );
    let raw_context = Box::into_raw(Box::new(HostContext {
        instance: instance.into(),
        poller,
        display: RefCell::new(display),
        last_report: RefCell::new(String::new()),
        last_shown: RefCell::new(String::new()),
        taskbar_created: unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) },
        config: RefCell::new(config),
        config_path,
        taskbar_override: RefCell::new(taskbar_override),
        language: Cell::new(language),
        modal: ModalState::default(),
        settings: RefCell::new(None),
        popup: RefCell::new(None),
        latest,
        checker: RefCell::new(None),
        check_result: Arc::new(Mutex::new(None)),
        newer: RefCell::new(None),
        autostart_key,
        open_url,
        locked,
    }));
    unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, raw_context as isize) };
    // 登録できなくても、操作が無い間の判定で間隔は延びるので、ログに書いて続ける。
    if let Err(e) = unsafe { WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) } {
        log::line(&format!("WTSRegisterSessionNotification: {e}"));
    }
    // 取得を待たずに、未取得の状態で一度置く。
    if let Some(context) = context(hwnd) {
        context.update();
        context.sync_checker(hwnd);
    }
    unsafe { SetTimer(Some(hwnd), TIMER_FOLLOW, FOLLOW_INTERVAL_MS, None) };
    if let Some(secs) = exit_after_secs {
        unsafe { SetTimer(Some(hwnd), TIMER_EXIT, exit_timer_ms(secs), None) };
    }

    let mut msg = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 {
            0 => return Ok(()),
            -1 => return Err(format!("GetMessageW: {}", windows::core::Error::from_thread())),
            // 設定のダイアログ宛ては、Tab・Enter・Esc を効かせるために `IsDialogMessageW` に通す。
            _ if settings::is_dialog_message(&msg) => {}
            _ => unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            },
        }
    }
}

/// `GWLP_USERDATA` のコンテキスト。置く前と、`WM_NCDESTROY` で外した後は `None`。
fn context<'a>(hwnd: HWND) -> Option<&'a HostContext> {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const HostContext;
    unsafe { ptr.as_ref() }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_NORN_STATE => {
            if let Some(context) = context(hwnd) {
                context.update();
            }
            LRESULT(0)
        }
        WM_NORN_UPDATE => {
            if let Some(context) = context(hwnd) {
                context.take_check_result();
            }
            LRESULT(0)
        }
        WM_NORN_TRAY => {
            if let Some(context) = context(hwnd) {
                context.take_tray_readings();
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_FOLLOW => {
            if let Some(context) = context(hwnd) {
                context.follow();
            }
            LRESULT(0)
        }
        WM_NORN_SETTINGS_CLOSED => {
            if let Some(context) = context(hwnd) {
                // 借用を返してから壊す。
                let window = context.settings.borrow_mut().take();
                drop(window);
            }
            LRESULT(0)
        }
        WM_NORN_POPUP => {
            if let Some(context) = context(hwnd) {
                context.toggle_popup(hwnd, HWND(wparam.0 as *mut _));
            }
            LRESULT(0)
        }
        WM_NORN_POPUP_CLOSED => {
            if let Some(context) = context(hwnd) {
                // 閉じる要求を投げた後に、別のポップアップを開いていることがあるので、HWND で確かめる。
                let mut slot = context.popup.borrow_mut();
                if slot.as_ref().is_some_and(|open| open.hwnd().0 as usize == wparam.0) {
                    let closed = slot.take();
                    drop(slot);
                    drop(closed);
                }
            }
            LRESULT(0)
        }
        WM_NORN_MENU => {
            if let Some(context) = context(hwnd) {
                context.show_menu(hwnd, point_of(lparam));
            }
            LRESULT(0)
        }
        // 右クリックのメニューの項目を測る・描く（メニューの間に再入して届く。コンテキストは使わない）。
        WM_MEASUREITEM if unsafe { crate::menu_draw::on_measure_item(hwnd, lparam) } => LRESULT(1),
        WM_DRAWITEM if unsafe { crate::menu_draw::on_draw_item(lparam) } => LRESULT(1),
        // 既定の処理は `DestroyWindow` を呼ぶので、メニューの間に壊さないよう自分で扱う。
        WM_CLOSE => {
            close(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_EXIT => {
            close(hwnd);
            LRESULT(0)
        }
        WM_WTSSESSION_CHANGE if matches!(wparam.0 as u32, WTS_SESSION_LOCK | WTS_SESSION_UNLOCK) => {
            if let Some(context) = context(hwnd) {
                let locked = wparam.0 as u32 == WTS_SESSION_LOCK;
                context.locked.store(locked, Ordering::Relaxed);
                log::line(if locked { "session locked" } else { "session unlocked" });
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            debug_assert!(
                !context(hwnd).is_some_and(|context| context.modal.is_open()),
                "destroyed while the menu is open"
            );
            // 登録していなければ失敗するだけなので、結果は見ない。
            let _ = unsafe { WTSUnRegisterSessionNotification(hwnd) };
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        WM_NCDESTROY => {
            // コンテキストを外してから壊す（取得のスレッドに止める依頼を送る。取得の終わりは待たない）。
            let ptr = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut HostContext;
            if !ptr.is_null() {
                drop(unsafe { Box::from_raw(ptr) });
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        // `TaskbarCreated` は実行時に決まる値なので、定数のアームには書けない。
        _ if msg != 0 && context(hwnd).is_some_and(|context| msg == context.taskbar_created) => {
            if let Some(context) = context(hwnd) {
                context.on_taskbar_created();
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_menu_point_is_signed() {
        let lparam = |x: i16, y: i16| LPARAM(((y as u16 as isize) << 16) | x as u16 as isize);
        assert_eq!(point_of(lparam(10, 1080)), POINT { x: 10, y: 1080 });
        // 主モニターより左・上のモニターでは負の座標になる。
        assert_eq!(point_of(lparam(-1920, -5)), POINT { x: -1920, y: -5 });
    }

    #[test]
    fn exit_timer_saturates() {
        assert_eq!(exit_timer_ms(1), 1000);
        assert_eq!(exit_timer_ms(u32::MAX), u32::MAX);
    }
}
