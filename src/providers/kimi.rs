use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::common::{
    build_client, extract_used_percent, finalize_snapshot, get_first_f64, get_first_str,
    get_first_timestamp, request_json, value_as_f64,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const DEFAULT_BASE_URL: &str = "https://api.kimi.com";
const USAGE_PATH: &str = "/coding/v1/usages";

pub struct KimiProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: String,
    base_url: Option<String>,
    client: reqwest::Client,
}

impl KimiProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        api_key: String,
        base_url: Option<String>,
    ) -> Self {
        Self {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            base_url,
            client: build_client(),
        }
    }

    fn endpoint(&self) -> String {
        let base = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(DEFAULT_BASE_URL);
        format!("{}{USAGE_PATH}", base.trim_end_matches('/'))
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let Some(api_key) = resolve_secret_value(&self.api_key) else {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::AuthMissing,
            );
        };
        let response = self
            .client
            .get(self.endpoint())
            .bearer_auth(api_key)
            .header("Accept", "application/json")
            .send()
            .await;
        let body = match request_json(response).await {
            Ok(body) => body,
            Err(status) => return QuotaSnapshot::error(&self.id, &self.display_name, status),
        };
        parse_kimi_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for KimiProvider {
    fn id(&self) -> &str {
        &self.id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn poll_interval_secs(&self) -> u64 {
        self.poll_interval_secs
    }

    fn fetch(&self) -> BoxFuture<'_, QuotaSnapshot> {
        Box::pin(self.fetch_inner())
    }
}

fn window_minutes_from(entry: &Value) -> Option<f64> {
    let window = entry.get("window").unwrap_or(entry);
    let duration = get_first_f64(window, &["duration", "minutes"])?;
    let unit = get_first_str(window, &["timeUnit", "time_unit", "unit"])
        .unwrap_or("TIME_UNIT_MINUTE")
        .to_ascii_lowercase();
    if unit.contains("millisecond") {
        Some(duration / 60_000.0)
    } else if unit.contains("second") {
        Some(duration / 60.0)
    } else if unit.contains("hour") {
        Some(duration * 60.0)
    } else if unit.contains("day") {
        Some(duration * 1_440.0)
    } else {
        Some(duration)
    }
}

fn window_meta_for_minutes(minutes: f64) -> (String, String, u32) {
    if (minutes - 300.0).abs() < 1.0 {
        (
            "5h".to_string(),
            crate::tr!("window.five_hour").into_owned(),
            300,
        )
    } else if (minutes - 10_080.0).abs() < 1.0 {
        (
            "7d".to_string(),
            crate::tr!("window.seven_day").into_owned(),
            10_080,
        )
    } else if (minutes - 43_200.0).abs() < 1.0 {
        (
            "monthly".to_string(),
            crate::tr!("window.monthly_quota").into_owned(),
            43_200,
        )
    } else if (minutes / 60.0).fract().abs() < 0.01 {
        let hours = (minutes / 60.0).round() as u32;
        (format!("{hours}h"), format!("{hours}h"), hours * 60)
    } else {
        let rounded = minutes.round().max(1.0) as u32;
        (format!("{rounded}m"), format!("{rounded}m"), rounded)
    }
}

fn parse_window_from_entry(entry: &Value) -> Option<QuotaWindow> {
    let detail = entry.get("detail").unwrap_or(entry);
    let minutes = window_minutes_from(entry).unwrap_or(300.0);
    let used = extract_used_percent(detail)?;
    let reset_at = get_first_timestamp(
        detail,
        &[
            "resetTime",
            "reset_time",
            "resetAt",
            "resets_at",
            "reset_at",
        ],
    )
    .or_else(|| {
        get_first_timestamp(
            entry,
            &[
                "resetTime",
                "reset_time",
                "resetAt",
                "resets_at",
                "reset_at",
            ],
        )
    });
    let (id, label, window_minutes) = window_meta_for_minutes(minutes);
    Some(
        QuotaWindow::from_used_percent(id, label, used, reset_at, None)
            .with_window_minutes(Some(window_minutes)),
    )
}

fn parse_ratio_pool(entry: &Value, id: &str, label: String, minutes: u32) -> Option<QuotaWindow> {
    let ratio = get_first_f64(entry, &["used_ratio", "usedRatio"])
        .or_else(|| entry.get("used_ratio").and_then(value_as_f64))?;
    let used = if ratio <= 1.0 { ratio * 100.0 } else { ratio } as f32;
    let reset_at = get_first_timestamp(entry, &["reset_time", "resetTime", "reset_at", "resets_at"]);
    Some(
        QuotaWindow::from_used_percent(id, label, used, reset_at, None)
            .with_window_minutes(Some(minutes)),
    )
}

fn format_kimi_plan(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let stripped = if trimmed.len() > 6 && trimmed[..6].eq_ignore_ascii_case("LEVEL_") {
        &trimmed[6..]
    } else {
        trimmed
    };
    format_plan_tag(stripped)
}

pub(crate) fn parse_kimi_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let mut windows: Vec<QuotaWindow> = Vec::new();
    if let Some(limits) = body.get("limits").and_then(Value::as_array) {
        for entry in limits {
            if let Some(window) = parse_window_from_entry(entry)
                && !windows.iter().any(|w| w.id == window.id)
            {
                windows.push(window);
            }
        }
    }
    if let Some(usage) = body.get("usage").filter(|v| v.is_object())
        && let Some(used) = extract_used_percent(usage)
    {
        let reset_at = get_first_timestamp(
            usage,
            &[
                "resetTime",
                "reset_time",
                "resetAt",
                "resets_at",
                "reset_at",
            ],
        );
        if !windows.iter().any(|w| w.window_minutes == Some(10_080)) {
            windows.push(
                QuotaWindow::from_used_percent(
                    "7d",
                    crate::tr!("window.seven_day").into_owned(),
                    used,
                    reset_at,
                    None,
                )
                .with_window_minutes(Some(10_080)),
            );
        }
    }
    if let Some(usages) = body.get("usages").filter(|v| v.is_object()) {
        if let Some(pool) = usages.get("limit_5h")
            && !windows.iter().any(|w| w.window_minutes == Some(300))
            && let Some(window) = parse_ratio_pool(
                pool,
                "5h",
                crate::tr!("window.five_hour").into_owned(),
                300,
            )
        {
            windows.push(window);
        }
        if let Some(pool) = usages.get("limit_7d")
            && !windows.iter().any(|w| w.window_minutes == Some(10_080))
            && let Some(window) = parse_ratio_pool(
                pool,
                "7d",
                crate::tr!("window.seven_day").into_owned(),
                10_080,
            )
        {
            windows.push(window);
        }
        if let Some(pool) = usages.get("limit_month_total")
            && !windows.iter().any(|w| w.window_minutes == Some(43_200))
            && let Some(window) = parse_ratio_pool(
                pool,
                "monthly",
                crate::tr!("window.monthly_quota").into_owned(),
                43_200,
            )
        {
            windows.push(window);
        }
    }
    let plan = body
        .pointer("/user/membership/level")
        .and_then(Value::as_str)
        .and_then(format_kimi_plan);
    finalize_snapshot(id, display_name, windows, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_kimi_limits_and_weekly_usage() {
        let body = json!({
            "limits": [{
                "window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"},
                "detail": {
                    "limit": "100",
                    "used": "25",
                    "remaining": "75",
                    "resetTime": "2026-09-11T16:39:34.389610Z"
                }
            }],
            "usage": {
                "limit": "2048",
                "used": "214",
                "remaining": "1834",
                "resetTime": "2026-01-09T15:23:13.716839300Z"
            },
            "user": {"membership": {"level": "LEVEL_ADVANCED"}}
        });
        let snap = parse_kimi_usage("kimi", "Kimi", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.plan.as_deref(), Some("Advanced"));
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d"]);
        assert!((snap.windows[0].used_percent - 25.0).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 10.45).abs() < 0.1);
        assert!(snap.windows[0].reset_at.is_some());
    }

    #[test]
    fn parses_new_usages_ratio_shape_and_monthly_window() {
        let body = json!({
            "limits": [{
                "window": {"duration": 300, "timeUnit": "TIME_UNIT_MINUTE"},
                "detail": {"limit": "100", "used": "7", "remaining": "93"}
            }],
            "usages": {
                "limit_5h": {"used_ratio": 0, "reset_time": "2026-12-08T20:00:09Z"},
                "limit_month_total": {"used_ratio": 0.0795, "reset_time": "2027-01-08T00:00:00Z"},
                "limit_month_code": {"used_ratio": 0, "reset_time": "2027-01-08T00:00:00Z"}
            }
        });
        let snap = parse_kimi_usage("kimi", "Kimi", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "monthly"]);
        assert!((snap.windows[0].used_percent - 7.0).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 7.95).abs() < 0.05);
    }

    #[test]
    fn kimi_missing_data_returns_error() {
        let snap = parse_kimi_usage("kimi", "Kimi", &json!({"limits": []}));
        assert!(matches!(snap.status, ProviderStatus::Error(_)));
    }
}
