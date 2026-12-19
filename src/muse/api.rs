//! `usage/read`・`usage/refresh` の結果の解釈。

use serde_json::Value;

use crate::usage::{Usage, Window};

/// 結果が伝えている使用量の有無。
#[derive(Debug, Clone, PartialEq)]
pub enum UsageAnswer {
    /// `usage` が読めた。
    Usage(Usage),
    /// `usage` が無い（ホストがまだ観測していない、またはプランに枠が無い）。
    /// `subscription_active` は `usage/refresh` の `subscriptionActive`（`usage/read` には無い）。
    Absent { subscription_active: Option<bool> },
    /// 結果がオブジェクトでない、または `usage` の形が読めない。
    Malformed,
}

/// `usage/read`・`usage/refresh` の `result` を解釈する。
pub fn parse_answer(result: &Value) -> UsageAnswer {
    let Some(object) = result.as_object() else { return UsageAnswer::Malformed };
    match object.get("usage") {
        None | Some(Value::Null) => {
            UsageAnswer::Absent { subscription_active: object.get("subscriptionActive").and_then(Value::as_bool) }
        }
        Some(usage) => parse_subscription_usage(usage).map_or(UsageAnswer::Malformed, UsageAnswer::Usage),
    }
}

/// `SubscriptionUsage` を解釈する。`window` を5時間枠、`weekly` を週間枠とする。どちらも読めなければ `None`。
fn parse_subscription_usage(usage: &Value) -> Option<Usage> {
    let object = usage.as_object()?;
    let five_hour = object.get("window").and_then(window);
    let weekly = object.get("weekly").and_then(window);
    (five_hour.is_some() || weekly.is_some()).then_some(Usage { five_hour, weekly, models: Vec::new() })
}

/// `usedPercent`（整数。100 を超えうる）と `resetsAtMs`（エポックのミリ秒）を読む。使用率が無ければ `None`。
fn window(block: &Value) -> Option<Window> {
    let percent = block.get("usedPercent")?.as_f64()?;
    let resets_at = block.get("resetsAtMs").and_then(Value::as_i64).map(|ms| ms.div_euclid(1000));
    Some(Window { percent, resets_at })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_window_and_weekly() {
        // 項目名だけをスキーマに合わせた架空の値。
        let result = json!({"usage": {
            "observedAtMs": 1_900_000_000_000_i64,
            "tier": "everyday",
            "window": {"usedPercent": 140, "resetsAtMs": 1_900_000_001_999_i64, "windowDurationMins": 300},
            "weekly": {"usedPercent": 7, "resetsAtMs": 1_900_500_000_000_i64},
        }});
        assert_eq!(
            parse_answer(&result),
            UsageAnswer::Usage(Usage {
                five_hour: Some(Window { percent: 140.0, resets_at: Some(1_900_000_001) }),
                weekly: Some(Window { percent: 7.0, resets_at: Some(1_900_500_000) }),
                models: Vec::new(),
            })
        );
    }

    #[test]
    fn one_block_is_enough_and_missing_reset_is_none() {
        let result = json!({"usage": {"weekly": {"usedPercent": 3}}});
        let UsageAnswer::Usage(usage) = parse_answer(&result) else { panic!() };
        assert_eq!(usage.five_hour, None);
        assert_eq!(usage.weekly, Some(Window { percent: 3.0, resets_at: None }));
    }

    #[test]
    fn absent_usage_carries_subscription_flag() {
        assert_eq!(parse_answer(&json!({})), UsageAnswer::Absent { subscription_active: None });
        assert_eq!(
            parse_answer(&json!({"subscriptionActive": false})),
            UsageAnswer::Absent { subscription_active: Some(false) }
        );
        assert_eq!(
            parse_answer(&json!({"usage": null, "subscriptionActive": true})),
            UsageAnswer::Absent { subscription_active: Some(true) }
        );
    }

    #[test]
    fn malformed_results() {
        assert_eq!(parse_answer(&json!("text")), UsageAnswer::Malformed);
        assert_eq!(parse_answer(&json!({"usage": {"window": {"resetsAtMs": 1}}})), UsageAnswer::Malformed);
        assert_eq!(parse_answer(&json!({"usage": []})), UsageAnswer::Malformed);
    }
}
