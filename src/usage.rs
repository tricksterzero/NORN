//! サービスに共通の使用量の型。

/// 1つの使用枠（5時間枠・週間枠など）。
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// 使用率（%）。サービスの返した値のまま（100 を超えることもある）。
    pub percent: f64,
    /// 枠がリセットされる時刻（UNIX 時間の秒）。サービスが返さなければ `None`。
    pub resets_at: Option<i64>,
}

/// モデル別の週間枠。
#[derive(Debug, Clone, PartialEq)]
pub struct ModelWindow {
    /// サービスの表示名（例: `Fable`）。
    pub model: String,
    pub window: Window,
}

/// 1回の取得で得た使用量。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Usage {
    pub five_hour: Option<Window>,
    pub weekly: Option<Window>,
    pub models: Vec<ModelWindow>,
}
