//! `GET /api/oauth/usage` の要求の中身と、応答の解釈。

use serde_json::Value;

use crate::time::parse_rfc3339;
use crate::usage::{ModelWindow, Usage, Window};

pub const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
pub const BETA_HEADER: (&str, &str) = ("anthropic-beta", "oauth-2025-04-20");

/// 応答の本文を解釈する。知らない項目は無視し、一部の形が違ってもほかの部分は読む。
/// 本文が JSON のオブジェクトでなければ `None`。
pub fn parse_usage(body: &[u8]) -> Option<Usage> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let object = value.as_object()?;
    Some(Usage {
        five_hour: object.get("five_hour").and_then(window),
        weekly: object.get("seven_day").and_then(window),
        models: object.get("limits").map(model_windows).unwrap_or_default(),
    })
}

/// `{ "utilization": 12.0, "resets_at": "..." }` を読む。`utilization` が数でなければ `None`。
fn window(value: &Value) -> Option<Window> {
    let percent = value.get("utilization")?.as_f64()?;
    let resets_at = value.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339);
    Some(Window { percent, resets_at })
}

/// `limits[]` のうち、モデルを指定した週間枠（`group` が `weekly` で `scope.model.display_name` がある要素）。
fn model_windows(limits: &Value) -> Vec<ModelWindow> {
    let Some(items) = limits.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|item| item.get("group").and_then(Value::as_str) == Some("weekly"))
        .filter_map(|item| {
            let model = item.get("scope")?.get("model")?.get("display_name")?.as_str()?;
            if model.is_empty() {
                return None;
            }
            // percent が無い・null の枠は 0% として扱う（数以外の値なら、その枠だけ読まない）。
            let percent = match item.get("percent") {
                None | Some(Value::Null) => 0.0,
                Some(value) => value.as_f64()?,
            };
            let resets_at = item.get("resets_at").and_then(Value::as_str).and_then(parse_rfc3339);
            Some(ModelWindow { model: model.to_string(), window: Window { percent, resets_at } })
        })
        .collect()
}

/// `Retry-After` の値を秒として読む。秒の整数でなければ `None`。
pub fn parse_retry_after(value: Option<&str>) -> Option<u64> {
    value?.trim().parse::<u64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    // 項目名だけを実際の応答に合わせた架空の値。
    const SAMPLE: &str = r#"{
        "five_hour": {"utilization": 12.5, "resets_at": "2030-01-01T05:00:00.123+00:00", "locked_reason": null},
        "seven_day": {"utilization": 40.0, "resets_at": "2030-01-05T00:00:00+00:00"},
        "seven_day_opus": null,
        "some_new_quota": {"utilization": 1.0, "resets_at": null},
        "extra_usage": {"is_enabled": false},
        "limits": [
            {"kind": "session", "group": "session", "percent": 12, "resets_at": "2030-01-01T05:00:00+00:00", "scope": null},
            {"kind": "weekly_all", "group": "weekly", "percent": 40, "resets_at": "2030-01-05T00:00:00+00:00", "scope": null},
            {"kind": "weekly_model", "group": "weekly", "percent": 7, "resets_at": "2030-01-05T00:00:00+00:00",
             "scope": {"model": {"display_name": "Modelname"}}}
        ]
    }"#;

    #[test]
    fn parses_windows_and_model_limits() {
        let usage = parse_usage(SAMPLE.as_bytes()).unwrap();
        assert_eq!(usage.five_hour, Some(Window { percent: 12.5, resets_at: Some(1_893_474_000) }));
        assert_eq!(usage.weekly, Some(Window { percent: 40.0, resets_at: Some(1_893_801_600) }));
        assert_eq!(
            usage.models,
            vec![ModelWindow {
                model: "Modelname".into(),
                window: Window { percent: 7.0, resets_at: Some(1_893_801_600) }
            }]
        );
    }

    #[test]
    fn null_windows_and_reset_times() {
        let usage = parse_usage(br#"{"five_hour": null, "seven_day": {"utilization": 3, "resets_at": null}}"#).unwrap();
        assert_eq!(usage.five_hour, None);
        assert_eq!(usage.weekly, Some(Window { percent: 3.0, resets_at: None }));
        assert!(usage.models.is_empty());
    }

    #[test]
    fn unexpected_limits_shape_does_not_hide_windows() {
        for limits in [
            r#""limits": {"weekly": 1}"#,
            r#""limits": [1, "x", null, {"group": "weekly", "scope": "model"}, {"group": "weekly", "percent": "7", "scope": {"model": {"display_name": "M"}}}]"#,
        ] {
            let body = format!(r#"{{"five_hour": {{"utilization": 50}}, {limits}}}"#);
            let usage = parse_usage(body.as_bytes()).unwrap();
            assert_eq!(usage.five_hour, Some(Window { percent: 50.0, resets_at: None }), "{limits}");
            assert!(usage.models.is_empty(), "{limits}");
        }
    }

    #[test]
    fn model_limit_without_percent_is_zero() {
        let body = br#"{"limits": [
            {"group": "weekly", "percent": null, "resets_at": null, "scope": {"model": {"display_name": "A"}}},
            {"group": "weekly", "scope": {"model": {"display_name": "B"}}}
        ]}"#;
        let models = parse_usage(body).unwrap().models;
        assert_eq!(models.len(), 2);
        assert!(models.iter().all(|m| m.window == Window { percent: 0.0, resets_at: None }));
    }

    #[test]
    fn non_object_body() {
        assert_eq!(parse_usage(b"[]"), None);
        assert_eq!(parse_usage(b"<html>"), None);
        assert_eq!(parse_usage(b"{}"), Some(Usage::default()));
    }

    #[test]
    fn retry_after_seconds_only() {
        assert_eq!(parse_retry_after(Some("120")), Some(120));
        assert_eq!(parse_retry_after(Some(" 0 ")), Some(0));
        assert_eq!(parse_retry_after(Some("Wed, 21 Oct 2026 07:28:00 GMT")), None);
        assert_eq!(parse_retry_after(Some("-5")), None);
        assert_eq!(parse_retry_after(None), None);
    }
}
