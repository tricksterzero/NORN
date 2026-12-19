//! 模擬の取得。実際の問い合わせを送らずに、表示を確かめるための値を返す。
//! 取得のたびに使用率が進み、緑・黄・赤と 100% を超える値を順に通る。

use crate::poller::{ServiceId, Source};
use crate::state::Outcome;
use crate::usage::{ModelWindow, Usage, Window};

/// 使用率を折り返す値（100% を超える値も出すため 100 より大きくする）。
const WRAP: u32 = 130;
const HOUR_SECS: i64 = 60 * 60;

pub struct MockSource {
    service: ServiceId,
    /// これまでに取得した回数。
    count: u32,
}

impl MockSource {
    pub fn new(service: ServiceId) -> Self {
        Self { service, count: 0 }
    }
}

impl Source for MockSource {
    fn fetch(&mut self, now: i64) -> Outcome {
        let outcome = mock_outcome(self.service, self.count, now);
        self.count = self.count.saturating_add(1);
        outcome
    }
}

/// `count` 回目の取得の模擬の結果。Muse Code は、値の無い表示を確かめるため要ログインにする。
pub fn mock_outcome(service: ServiceId, count: u32, now: i64) -> Outcome {
    let percent = |start: u32, step: u32| {
        let wrap = u64::from(WRAP);
        let value = (u64::from(start) + u64::from(step) * u64::from(count) % wrap) % wrap;
        value as f64
    };
    match service {
        ServiceId::Claude => Outcome::Fetched(Usage {
            five_hour: Some(Window { percent: percent(17, 13), resets_at: Some(now + 3 * HOUR_SECS) }),
            weekly: Some(Window { percent: percent(59, 3), resets_at: Some(now + 3 * 24 * HOUR_SECS) }),
            models: vec![ModelWindow {
                model: "Fable".to_string(),
                window: Window { percent: percent(0, 1), resets_at: Some(now + 3 * 24 * HOUR_SECS) },
            }],
        }),
        ServiceId::Codex => Outcome::Fetched(Usage {
            five_hour: Some(Window { percent: percent(85, 11), resets_at: Some(now + HOUR_SECS) }),
            weekly: Some(Window { percent: percent(2, 5), resets_at: Some(now + 6 * 24 * HOUR_SECS) }),
            models: Vec::new(),
        }),
        ServiceId::Muse => Outcome::NeedsLogin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn five_hour(outcome: &Outcome) -> f64 {
        let Outcome::Fetched(usage) = outcome else { panic!("{outcome:?}") };
        usage.five_hour.as_ref().unwrap().percent
    }

    #[test]
    fn percent_advances_and_wraps_past_100() {
        assert_eq!(five_hour(&mock_outcome(ServiceId::Claude, 0, 0)), 17.0);
        assert_eq!(five_hour(&mock_outcome(ServiceId::Claude, 1, 0)), 30.0);
        // 17 + 13 * 9 = 134 → 4（130 で折り返す）。途中で 100 を超える値（17 + 13 * 7 = 108）を通る。
        assert_eq!(five_hour(&mock_outcome(ServiceId::Claude, 7, 0)), 108.0);
        assert_eq!(five_hour(&mock_outcome(ServiceId::Claude, 9, 0)), 4.0);
        assert_eq!(five_hour(&mock_outcome(ServiceId::Codex, 0, 0)), 85.0);
    }

    #[test]
    fn large_count_does_not_overflow() {
        let value = five_hour(&mock_outcome(ServiceId::Claude, u32::MAX, 0));
        assert!((0.0..f64::from(WRAP)).contains(&value), "{value}");
    }

    #[test]
    fn resets_follow_now_and_muse_needs_login() {
        let Outcome::Fetched(usage) = mock_outcome(ServiceId::Codex, 0, 1000) else { panic!() };
        assert_eq!(usage.five_hour.unwrap().resets_at, Some(1000 + HOUR_SECS));
        assert_eq!(mock_outcome(ServiceId::Muse, 5, 0), Outcome::NeedsLogin);
    }

    #[test]
    fn source_counts_fetches() {
        let mut source = MockSource::new(ServiceId::Claude);
        assert_eq!(five_hour(&source.fetch(0)), 17.0);
        assert_eq!(five_hour(&source.fetch(0)), 30.0);
    }
}
