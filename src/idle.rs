//! ユーザーの操作の様子。

use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use crate::state::Activity;

/// 最後のキーボード・マウスの入力からの秒数。取れなければ 0（操作中とみなす）。
pub fn idle_secs() -> u64 {
    let mut info = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: `cbSize` を設定した構造体を渡している。
    let ok = unsafe { GetLastInputInfo(&mut info) }.as_bool();
    if !ok {
        return 0;
    }
    // どちらも起動からのミリ秒の 32 ビットで、約 49.7 日で一周する。差は一周をまたいでも正しい。
    // SAFETY: 引数のない関数。
    let now = unsafe { GetTickCount() };
    u64::from(now.wrapping_sub(info.dwTime)) / 1000
}

/// 今の操作の様子。`locked` は画面ロック中か（ウィンドウが受けるセッションの通知で知る）。
pub fn current_activity(locked: bool) -> Activity {
    Activity { idle_secs: idle_secs(), locked }
}
