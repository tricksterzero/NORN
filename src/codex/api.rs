//! `account/rateLimits/read` の応答の解釈。

use serde_json::Value;

use crate::usage::{ModelWindow, Usage, Window};

const FIVE_HOUR_MINS: i64 = 300;
const WEEKLY_MINS: i64 = 7 * 24 * 60;
/// 既定の枠の ID（`rateLimitsByLimitId` のキー）。
const DEFAULT_LIMIT_ID: &str = "codex";

/// 応答の `result` を解釈する。`rateLimitsByLimitId` の `codex` を優先し、無ければ `rateLimits` を使う。
/// ほかの枠（モデル別）の週間枠は `models` に入れる。`result` がオブジェクトでなければ `None`。
pub fn parse_rate_limits(result: &Value) -> Option<Usage> {
    let object = result.as_object()?;
    let by_id = object.get("rateLimitsByLimitId").and_then(Value::as_object);
    let main = by_id.and_then(|map| map.get(DEFAULT_LIMIT_ID)).or_else(|| object.get("rateLimits"));

    let mut usage = Usage::default();
    if let Some(snapshot) = main {
        for window in windows(snapshot) {
            match window.0 {
                FIVE_HOUR_MINS => usage.five_hour = Some(window.1),
                WEEKLY_MINS => usage.weekly = Some(window.1),
                _ => {}
            }
        }
    }
    if let Some(map) = by_id {
        for (id, snapshot) in map {
            if id == DEFAULT_LIMIT_ID {
                continue;
            }
            let Some(weekly) = windows(snapshot).into_iter().find(|w| w.0 == WEEKLY_MINS) else { continue };
            let name = snapshot.get("limitName").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(id);
            usage.models.push(ModelWindow { model: name.to_string(), window: weekly.1 });
        }
    }
    Some(usage)
}

/// 枠（`primary`・`secondary`）の長さ（分）と使用率。長さか使用率の無いものは除く。
fn windows(snapshot: &Value) -> Vec<(i64, Window)> {
    ["primary", "secondary"]
        .iter()
        .filter_map(|key| {
            let window = snapshot.get(key)?;
            let minutes = window.get("windowDurationMins")?.as_i64()?;
            let percent = window.get("usedPercent")?.as_f64()?;
            let resets_at = window.get("resetsAt").and_then(Value::as_i64);
            Some((minutes, Window { percent, resets_at }))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn prefers_codex_bucket_and_collects_models() {
        // 項目名だけを実際の応答に合わせた架空の値。
        let result = json!({
            "rateLimits": {
                "primary": {"usedPercent": 99, "windowDurationMins": 300, "resetsAt": 1},
            },
            "rateLimitsByLimitId": {
                "codex": {
                    "limitId": "codex",
                    "primary": {"usedPercent": 25, "windowDurationMins": 300, "resetsAt": 1_900_000_000},
                    "secondary": {"usedPercent": 60, "windowDurationMins": 10080, "resetsAt": 1_900_500_000},
                    "credits": null,
                },
                "other_model": {
                    "limitName": "Other Model",
                    "primary": {"usedPercent": 1, "windowDurationMins": 300, "resetsAt": null},
                    "secondary": {"usedPercent": 5, "windowDurationMins": 10080, "resetsAt": null},
                },
                "no_weekly": {"primary": {"usedPercent": 1, "windowDurationMins": 300}},
            },
        });
        let usage = parse_rate_limits(&result).unwrap();
        assert_eq!(usage.five_hour, Some(Window { percent: 25.0, resets_at: Some(1_900_000_000) }));
        assert_eq!(usage.weekly, Some(Window { percent: 60.0, resets_at: Some(1_900_500_000) }));
        assert_eq!(
            usage.models,
            vec![ModelWindow { model: "Other Model".into(), window: Window { percent: 5.0, resets_at: None } }]
        );
    }

    #[test]
    fn falls_back_to_single_bucket() {
        let result = json!({
            "rateLimits": {
                "primary": {"usedPercent": 10, "windowDurationMins": 10080, "resetsAt": 5},
                "secondary": null,
            },
            "rateLimitsByLimitId": null,
        });
        let usage = parse_rate_limits(&result).unwrap();
        assert_eq!(usage.five_hour, None);
        assert_eq!(usage.weekly, Some(Window { percent: 10.0, resets_at: Some(5) }));
    }

    #[test]
    fn unknown_durations_and_missing_fields_are_ignored() {
        let result = json!({
            "rateLimits": {
                "primary": {"usedPercent": 10, "windowDurationMins": 60},
                "secondary": {"usedPercent": 10},
            },
        });
        assert_eq!(parse_rate_limits(&result), Some(Usage::default()));
        assert_eq!(parse_rate_limits(&json!([])), None);
    }

    #[test]
    fn model_without_name_uses_id() {
        let result = json!({
            "rateLimits": {},
            "rateLimitsByLimitId": {
                "spark": {"secondary": {"usedPercent": 3, "windowDurationMins": 10080}},
            },
        });
        assert_eq!(parse_rate_limits(&result).unwrap().models[0].model, "spark");
    }
}
