//! 取得の状態を文字列にする（1回取得の出力と常駐のログで使う）。

use crate::poller::ServiceId;
use crate::state::{ServiceState, Status};
use crate::usage::Window;

fn describe_window(name: &str, window: &Window, now: i64) -> String {
    let reset = match window.resets_at {
        Some(at) if at <= now => "reset time passed".to_string(),
        Some(at) => format!("resets in {} min", (at - now) / 60),
        None => "no reset time".to_string(),
    };
    format!("  {name}: {:.1}% ({reset})", window.percent)
}

/// 1つのサービスの状態と、最後に取れた値の枠。
pub fn describe(state: &ServiceState, now: i64) -> String {
    let mut lines = vec![match &state.status {
        Status::Failed(failure) => format!("  status: {:?}: {}", failure.kind, failure.detail),
        other => format!("  status: {other:?}"),
    }];
    if let Some(reading) = &state.last {
        let usage = &reading.usage;
        if let Some(window) = &usage.five_hour {
            lines.push(describe_window("5-hour", window, now));
        }
        if let Some(window) = &usage.weekly {
            lines.push(describe_window("weekly", window, now));
        }
        for model in &usage.models {
            lines.push(describe_window(&format!("weekly ({})", model.model), &model.window, now));
        }
    }
    lines.join("\n")
}

/// 全てのサービスの状態。
pub fn describe_all(states: &[(ServiceId, ServiceState)], now: i64) -> String {
    states.iter().map(|(id, state)| format!("{id:?}:\n{}", describe(state, now))).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Outcome;
    use crate::usage::Usage;

    #[test]
    fn describes_status_and_windows() {
        let usage = Usage {
            five_hour: Some(Window { percent: 12.0, resets_at: Some(3600 + 59) }),
            weekly: Some(Window { percent: 105.0, resets_at: None }),
            models: Vec::new(),
        };
        let state = ServiceState::default().apply(0, Outcome::Fetched(usage));
        assert_eq!(
            describe_all(&[(ServiceId::Codex, state)], 0),
            "Codex:\n  status: Ok\n  5-hour: 12.0% (resets in 60 min)\n  weekly: 105.0% (no reset time)"
        );
        // リセット時刻を過ぎた枠と、残り1分未満の枠を書き分ける。
        let state = ServiceState::default().apply(
            0,
            Outcome::Fetched(Usage {
                five_hour: Some(Window { percent: 1.0, resets_at: Some(100) }),
                ..Usage::default()
            }),
        );
        assert!(describe(&state, 41).contains("(resets in 0 min)"));
        assert!(describe(&state, 99).contains("(resets in 0 min)"));
        assert!(describe(&state, 100).contains("(reset time passed)"));
        assert!(describe(&state, 1000).contains("(reset time passed)"));
    }
}
