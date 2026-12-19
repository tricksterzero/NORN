//! GUI のリソース（ウィンドウ・メニュー・アイコン・ビットマップ・フォント・DC）を作る・壊す・数えるテストの直列化。
//! 該当するテストは、対象の操作の前にロックを取り、検証と後片付けが終わるまで持つ。

use std::sync::{Mutex, MutexGuard};

static GUI_RESOURCE_TESTS: Mutex<()> = Mutex::new(());

/// ポイズニングされていても取れる（失敗したテストが残した状態までは戻らない）。
pub fn lock_gui_resource_tests() -> MutexGuard<'static, ()> {
    GUI_RESOURCE_TESTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
