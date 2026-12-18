use serde_json::Value;

use crate::core::config::ProviderRegion;
use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::common::{
    build_client, finalize_snapshot, get_first_f64, get_first_str, get_first_timestamp,
    percent_from_counts, request_json, value_as_f64,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const CN_BASE_URL: &str = "https://api.minimaxi.com";
const GLOBAL_BASE_URL: &str = "https://api.minimax.io";
const CN_USAGE_PATH: &str = "/v1/api/openplatform/coding_plan/remains";
const GLOBAL_USAGE_PATH: &str = "/v1/token_plan/remains";

pub struct MinimaxProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    region: ProviderRegion,
    api_key: String,
    base_url: Option<String>,
    client: reqwest::Client,
}

impl MinimaxProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        region: ProviderRegion,
        api_key: String,
        base_url: Option<String>,
    ) -> Self {
        Self {
            id,
            display_name,
            poll_interval_secs,
            region,
            api_key,
            base_url,
            client: build_client(),
        }
    }

    fn endpoint(&self) -> String {
        let custom = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let Some(custom) = custom {
            if url_has_path(custom) {
                return custom.to_string();
            }
            let path = match self.region {
                ProviderRegion::Cn => CN_USAGE_PATH,
                ProviderRegion::Global => GLOBAL_USAGE_PATH,
            };
            return format!("{}{path}", custom.trim_end_matches('/'));
        }
        match self.region {
            ProviderRegion::Cn => format!("{CN_BASE_URL}{CN_USAGE_PATH}"),
            ProviderRegion::Global => format!("{GLOBAL_BASE_URL}{GLOBAL_USAGE_PATH}"),
        }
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
        parse_minimax_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for MinimaxProvider {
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

fn url_has_path(url: &str) -> bool {
    if let Some(pos) = url.find("://") {
        let rest = &url[pos + 3..];
        if let Some(slash) = rest.find('/') {
            return !rest[slash..].trim_matches('/').is_empty();
        }
        false
    } else {
        url.contains('/')
    }
}

fn percent_field(obj: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| obj.get(*key).and_then(value_as_f64))
}

fn used_percent_for_scope(row: &Value, weekly: bool) -> Option<f32> {
    let prefixes = if weekly {
        ["current_weekly", "weekly"]
    } else {
        ["current_interval", "interval"]
    };
    let status_keys = if weekly {
        ["current_weekly_status", "weekly_status"]
    } else {
        ["current_interval_status", "interval_status"]
    };
    if get_first_f64(row, &status_keys) == Some(3.0) {
        return None;
    }
    // 直接已用百分比（新接口 / 兼容字段）
    let mut used_percent_keys = Vec::new();
    for prefix in prefixes {
        used_percent_keys.push(format!("{prefix}_used_percent"));
        used_percent_keys.push(format!("{prefix}_usedPercent"));
    }
    let used_percent_keys: Vec<&str> = used_percent_keys.iter().map(String::as_str).collect();
    if let Some(v) = percent_field(row, &used_percent_keys)
        .or_else(|| get_first_f64(row, &["used_percent", "usedPercent", "percentage"]))
    {
        return Some(v.clamp(0.0, 100.0) as f32);
    }
    let mut remaining_percent_keys = Vec::new();
    for prefix in prefixes {
        remaining_percent_keys.push(format!("{prefix}_remaining_percent"));
        remaining_percent_keys.push(format!("{prefix}_remainingPercent"));
    }
    let remaining_percent_keys: Vec<&str> =
        remaining_percent_keys.iter().map(String::as_str).collect();
    if let Some(v) = percent_field(row, &remaining_percent_keys) {
        return Some((100.0 - v).clamp(0.0, 100.0) as f32);
    }
    let mut total_keys = Vec::new();
    let mut used_keys = Vec::new();
    let mut remaining_keys = Vec::new();
    let mut legacy_remaining_keys = Vec::new();
    for prefix in prefixes {
        total_keys.push(format!("{prefix}_total_count"));
        used_keys.push(format!("{prefix}_used_count"));
        remaining_keys.push(format!("{prefix}_remaining_count"));
        remaining_keys.push(format!("{prefix}_remains_count"));
        legacy_remaining_keys.push(format!("{prefix}_usage_count"));
    }
    let join = |v: Vec<String>| -> Vec<String> { v };
    let mut total_keys = join(total_keys);
    let mut used_keys = join(used_keys);
    let mut remaining_keys = join(remaining_keys);
    let legacy_remaining_keys = join(legacy_remaining_keys);
    total_keys.push("total".to_string());
    used_keys.push("used".to_string());
    remaining_keys.push("remaining".to_string());
    let total = get_first_f64(row, &refs(&total_keys));
    let used = get_first_f64(row, &refs(&used_keys));
    let remaining = get_first_f64(row, &refs(&remaining_keys))
        .or_else(|| get_first_f64(row, &refs(&legacy_remaining_keys)));
    percent_from_counts(used, total, remaining)
}

fn refs(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

fn reset_from_scope(row: &Value, weekly: bool, now: i64) -> Option<i64> {
    let end_keys: &[&str] = if weekly {
        &[
            "weekly_end_time",
            "current_weekly_end_time",
            "current_weekly_endTime",
        ]
    } else {
        &["end_time", "endTime", "current_interval_end_time"]
    };
    if let Some(ts) = get_first_timestamp(row, end_keys) {
        return Some(ts);
    }
    let remains_keys: &[&str] = if weekly {
        &[
            "weekly_remains_time",
            "current_weekly_remains_time",
            "current_weekly_remaining_time",
        ]
    } else {
        &["remains_time", "remaining_time", "current_interval_remains_time"]
    };
    let remains = get_first_f64(row, remains_keys)?;
    let secs = if remains > 100_000.0 {
        (remains / 1000.0) as i64
    } else {
        remains as i64
    };
    Some(now + secs.max(0))
}

pub(crate) fn parse_minimax_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let root = body.get("data").unwrap_or(body);
    if let Some(status_code) = body.pointer("/base_resp/status_code").and_then(Value::as_i64)
        && status_code != 0
    {
        let status = if status_code == 1004 {
            ProviderStatus::AuthMissing
        } else {
            let msg = body
                .pointer("/base_resp/status_msg")
                .and_then(Value::as_str)
                .unwrap_or("request failed");
            ProviderStatus::Error(msg.to_string())
        };
        return QuotaSnapshot::error(id, display_name, status);
    }
    let now = chrono::Utc::now().timestamp();
    let row = root
        .get("model_remains")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter()
                .find(|row| {
                    get_first_str(row, &["model_name", "modelName"]) == Some("general")
                })
                .or_else(|| rows.first())
        })
        .unwrap_or(root);
    let mut windows = Vec::new();
    if let Some(used) = used_percent_for_scope(row, false) {
        let reset_at = reset_from_scope(row, false, now);
        windows.push(
            QuotaWindow::from_used_percent(
                "5h",
                crate::tr!("window.five_hour").into_owned(),
                used,
                reset_at,
                None,
            )
            .with_window_minutes(Some(300)),
        );
    }
    if let Some(used) = used_percent_for_scope(row, true) {
        let reset_at = reset_from_scope(row, true, now);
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
    let plan = get_first_str(
        root,
        &[
            "current_subscribe_title",
            "plan",
            "plan_name",
            "planName",
            "current_plan",
        ],
    )
    .or_else(|| {
        get_first_str(
            row,
            &[
                "current_subscribe_title",
                "plan",
                "plan_name",
                "planName",
                "current_plan",
            ],
        )
    })
    .and_then(format_plan_tag);
    finalize_snapshot(id, display_name, windows, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_legacy_count_fields_treating_usage_count_as_remaining() {
        let body = json!({
            "base_resp": {"status_code": 0, "status_msg": ""},
            "model_remains": [{
                "model_name": "MiniMax-M2.7",
                "end_time": 1_792_000_000_000_i64,
                "current_interval_total_count": 200,
                "current_interval_usage_count": 187,
                "current_weekly_total_count": 1000,
                "current_weekly_usage_count": 900,
                "weekly_end_time": 1_792_500_000_000_i64
            }]
        });
        let snap = parse_minimax_usage("minimax", "MiniMax", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d"]);
        assert!((snap.windows[0].used_percent - 6.5).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 10.0).abs() < 0.01);
        assert_eq!(snap.windows[0].reset_at, Some(1_792_000_000));
    }

    #[test]
    fn parses_remaining_percent_and_explicit_used_fields() {
        let body = json!({
            "model_remains": [{
                "model_name": "general",
                "current_interval_remaining_percent": "92%",
                "current_weekly_used_percent": 19,
                "end_time": 1_792_000_000_000_i64
            }]
        });
        let snap = parse_minimax_usage("minimax", "MiniMax", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert!((snap.windows[0].used_percent - 8.0).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 19.0).abs() < 0.01);
    }

    #[test]
    fn minimax_missing_model_remains_returns_error() {
        let snap = parse_minimax_usage("minimax", "MiniMax", &json!({"model_remains": []}));
        assert!(matches!(snap.status, ProviderStatus::Error(_)));
    }
}
