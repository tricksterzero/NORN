//! 取得の状態を、表示する値（行ごとのラベル・バー・数字）に直す。I/O をしない。

use crate::poller::ServiceId;
use crate::state::{ServiceState, Status};
use crate::usage::{Usage, Window};

/// この使用率（%）以上で黄。
pub const MID_PERCENT: f64 = 60.0;
/// この使用率（%）以上で赤。
pub const HIGH_PERCENT: f64 = 90.0;
/// 数字で出す使用率の上限。これより大きい値もこの値で出す（数字の列の幅を一定にするため）。
pub const MAX_SHOWN_PERCENT: u32 = 999;
/// 値が無いときの数字。
pub const NO_VALUE: &str = "--";
/// 全てのサービスのラベル（列の幅を、表示している行によらず一定にするため）。
pub const ALL_LABELS: [&str; 3] = ["CLD", "CDX", "MUS"];

/// 使用率の段階（色を決める）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Low,
    Mid,
    High,
}

/// 使用率（%、有限の値）の段階。
pub fn level(percent: f64) -> Level {
    if percent >= HIGH_PERCENT {
        Level::High
    } else if percent >= MID_PERCENT {
        Level::Mid
    } else {
        Level::Low
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    FiveHour,
    Weekly,
}

/// バーの塗り。`fraction` は 0 以上 1 以下（100% を超えたら 1 で止める）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fill {
    pub fraction: f64,
    pub level: Level,
}

/// 1本のバー。`fill` が `None` なら値が無い（溝だけを描く）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    pub kind: WindowKind,
    pub fill: Option<Fill>,
}

/// 値の新しさ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Freshness {
    /// 直前の取得で取れた値。
    Current,
    /// 直前の取得は失敗したが、前に取れた値がある（薄く出す）。
    Stale,
    /// 出せる値が1つも無い。
    Missing,
}

/// 数字の出し方。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NumberStyle {
    /// 表示している最初のバー（5時間枠、それが off なら週間枠）の使用率だけ（例: `17%`）。
    First,
    /// 表示している全てのバーの使用率（例: `17/59`）。
    Both,
}

/// 1つのサービスのバーの表示の on/off。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Toggles {
    pub five_hour: bool,
    pub weekly: bool,
}

impl Toggles {
    pub const ALL: Toggles = Toggles { five_hour: true, weekly: true };
}

/// 1行（縦置き）・1タイル（横置き）の表示。`bars` は1本か2本。
#[derive(Debug, Clone, PartialEq)]
pub struct RowView {
    pub service: ServiceId,
    pub label: &'static str,
    pub bars: Vec<Bar>,
    pub number: String,
    pub freshness: Freshness,
}

pub fn label(service: ServiceId) -> &'static str {
    match service {
        ServiceId::Claude => ALL_LABELS[0],
        ServiceId::Codex => ALL_LABELS[1],
        ServiceId::Muse => ALL_LABELS[2],
    }
}

/// `now` の時点で出せる枠の使用率。リセット時刻を過ぎた枠と、有限でない値は出せない（`None`）。負の値は 0 にする。
fn current_percent(window: &Window, now: i64) -> Option<f64> {
    if window.resets_at.is_some_and(|at| at <= now) {
        return None;
    }
    window.percent.is_finite().then(|| window.percent.max(0.0))
}

fn window_of(usage: &Usage, kind: WindowKind) -> Option<&Window> {
    match kind {
        WindowKind::FiveHour => usage.five_hour.as_ref(),
        WindowKind::Weekly => usage.weekly.as_ref(),
    }
}

/// 数字で出す使用率（0 以上の有限の値）。切り捨てる（上限に届く前に 100 と出さないため）。
pub fn shown_percent(percent: f64) -> u32 {
    (percent.floor() as u64).min(u64::from(MAX_SHOWN_PERCENT)) as u32
}

/// 1つのサービスの行。2本とも off なら `None`（行ごと隠す）。
pub fn row_view(
    service: ServiceId,
    state: &ServiceState,
    toggles: Toggles,
    style: NumberStyle,
    now: i64,
) -> Option<RowView> {
    let kinds: Vec<WindowKind> = [(WindowKind::FiveHour, toggles.five_hour), (WindowKind::Weekly, toggles.weekly)]
        .into_iter()
        .filter_map(|(kind, on)| on.then_some(kind))
        .collect();
    if kinds.is_empty() {
        return None;
    }
    let usage = state.last.as_ref().map(|reading| &reading.usage);
    let percent_of = |kind| usage.and_then(|usage| window_of(usage, kind)).and_then(|w| current_percent(w, now));
    let bars: Vec<Bar> = kinds
        .iter()
        .map(|&kind| Bar {
            kind,
            fill: percent_of(kind).map(|percent| Fill { fraction: (percent / 100.0).min(1.0), level: level(percent) }),
        })
        .collect();
    let number_kinds = match style {
        NumberStyle::First => &kinds[..1],
        NumberStyle::Both => &kinds[..],
    };
    let numbers: Vec<String> = number_kinds
        .iter()
        .map(|&kind| percent_of(kind).map_or(NO_VALUE.to_string(), |p| shown_percent(p).to_string()))
        .collect();
    let number = match style {
        NumberStyle::First if numbers[0] == NO_VALUE => NO_VALUE.to_string(),
        NumberStyle::First => format!("{}%", numbers[0]),
        NumberStyle::Both => numbers.join("/"),
    };
    let freshness = if bars.iter().all(|bar| bar.fill.is_none()) {
        Freshness::Missing
    } else if state.status == Status::Ok {
        Freshness::Current
    } else {
        Freshness::Stale
    };
    Some(RowView { service, label: label(service), bars, number, freshness })
}

/// 数字の列の幅を測るための、いちばん幅を取る数字。
pub fn widest_number(style: NumberStyle) -> String {
    match style {
        NumberStyle::First => format!("{MAX_SHOWN_PERCENT}%"),
        NumberStyle::Both => format!("{MAX_SHOWN_PERCENT}/{MAX_SHOWN_PERCENT}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Failure, FailureKind, Outcome};

    const NOW: i64 = 1_000_000;

    fn usage(five_hour: f64, weekly: f64) -> Usage {
        Usage {
            five_hour: Some(Window { percent: five_hour, resets_at: Some(NOW + 3600) }),
            weekly: Some(Window { percent: weekly, resets_at: Some(NOW + 86_400) }),
            models: Vec::new(),
        }
    }

    fn fetched(usage: Usage) -> ServiceState {
        ServiceState::default().apply(NOW - 60, Outcome::Fetched(usage))
    }

    fn row(state: &ServiceState, toggles: Toggles, style: NumberStyle) -> RowView {
        row_view(ServiceId::Claude, state, toggles, style, NOW).unwrap()
    }

    #[test]
    fn level_boundaries() {
        assert_eq!(level(0.0), Level::Low);
        assert_eq!(level(59.99), Level::Low);
        assert_eq!(level(60.0), Level::Mid);
        assert_eq!(level(89.99), Level::Mid);
        assert_eq!(level(90.0), Level::High);
        assert_eq!(level(130.0), Level::High);
    }

    #[test]
    fn shown_percent_floors_and_caps() {
        assert_eq!(shown_percent(0.0), 0);
        assert_eq!(shown_percent(99.9), 99);
        assert_eq!(shown_percent(100.0), 100);
        assert_eq!(shown_percent(998.9), 998);
        assert_eq!(shown_percent(999.0), 999);
        assert_eq!(shown_percent(1e12), 999);
    }

    #[test]
    fn fills_clamp_and_skip_unusable_values() {
        let state = fetched(usage(130.0, -5.0));
        let view = row(&state, Toggles::ALL, NumberStyle::Both);
        assert_eq!(view.bars[0].fill, Some(Fill { fraction: 1.0, level: Level::High }));
        assert_eq!(view.bars[1].fill, Some(Fill { fraction: 0.0, level: Level::Low }));
        assert_eq!(view.number, "130/0");

        let state = fetched(usage(f64::NAN, f64::INFINITY));
        let view = row(&state, Toggles::ALL, NumberStyle::Both);
        assert_eq!(view.bars[0].fill, None);
        assert_eq!(view.bars[1].fill, None);
        assert_eq!(view.number, "--/--");
        assert_eq!(view.freshness, Freshness::Missing);
    }

    #[test]
    fn number_styles() {
        let state = fetched(usage(17.4, 59.0));
        assert_eq!(row(&state, Toggles::ALL, NumberStyle::First).number, "17%");
        assert_eq!(row(&state, Toggles::ALL, NumberStyle::Both).number, "17/59");
        let weekly_only = Toggles { five_hour: false, weekly: true };
        assert_eq!(row(&state, weekly_only, NumberStyle::First).number, "59%");
        assert_eq!(row(&state, weekly_only, NumberStyle::Both).number, "59");
        assert_eq!(widest_number(NumberStyle::First), "999%");
        assert_eq!(widest_number(NumberStyle::Both), "999/999");
    }

    #[test]
    fn toggles_choose_bars_and_hide_rows() {
        let state = fetched(usage(17.0, 59.0));
        let five_only = row(&state, Toggles { five_hour: true, weekly: false }, NumberStyle::Both);
        assert_eq!(five_only.bars.len(), 1);
        assert_eq!(five_only.bars[0].kind, WindowKind::FiveHour);
        let none = Toggles { five_hour: false, weekly: false };
        assert_eq!(row_view(ServiceId::Codex, &state, none, NumberStyle::First, NOW), None);
    }

    #[test]
    fn freshness_follows_status() {
        let pending = ServiceState::default();
        let view = row(&pending, Toggles::ALL, NumberStyle::First);
        assert_eq!(view.freshness, Freshness::Missing);
        assert_eq!(view.number, NO_VALUE);
        assert!(view.bars.iter().all(|bar| bar.fill.is_none()));

        assert_eq!(row(&fetched(usage(1.0, 2.0)), Toggles::ALL, NumberStyle::First).freshness, Freshness::Current);

        let failure = Failure::new(FailureKind::Network, "x");
        for outcome in [
            Outcome::RateLimited { retry_after: Some(60) },
            Outcome::Expired,
            Outcome::NeedsLogin,
            Outcome::NoPlan,
            Outcome::Failed(failure.clone()),
        ] {
            let with_last = fetched(usage(1.0, 2.0)).apply(NOW, outcome.clone());
            let view = row(&with_last, Toggles::ALL, NumberStyle::First);
            assert_eq!(view.freshness, Freshness::Stale, "{outcome:?}");
            assert_eq!(view.number, "1%");
            let without_last = ServiceState::default().apply(NOW, outcome.clone());
            assert_eq!(row(&without_last, Toggles::ALL, NumberStyle::First).freshness, Freshness::Missing);
        }
    }

    #[test]
    fn windows_past_their_reset_have_no_value() {
        let mut stale = usage(80.0, 50.0);
        stale.five_hour.as_mut().unwrap().resets_at = Some(NOW);
        let state = fetched(stale).apply(NOW, Outcome::RateLimited { retry_after: None });
        let view = row(&state, Toggles::ALL, NumberStyle::Both);
        assert_eq!(view.bars[0].fill, None);
        assert_eq!(view.number, "--/50");
        assert_eq!(view.freshness, Freshness::Stale);
        // 1秒前ならまだ出す。
        let mut fresh = usage(80.0, 50.0);
        fresh.five_hour.as_mut().unwrap().resets_at = Some(NOW + 1);
        assert_eq!(row(&fetched(fresh), Toggles::ALL, NumberStyle::First).number, "80%");
    }
}
