use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::common::{
    build_client, finalize_snapshot, get_first_f64, get_first_str, get_first_timestamp,
    request_json, value_as_f64,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const DEFAULT_BASE_URL: &str = "https://api.commandcode.ai";
const USAGE_PATH: &str = "/alpha/billing/credits";

pub struct CommandGoProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: Option<String>,
    base_url: Option<String>,
    client: reqwest::Client,
}

impl CommandGoProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        api_key: Option<String>,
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

    async fn resolve_token(&self) -> Option<String> {
        match self.api_key.as_deref() {
            Some(raw) if !raw.trim().is_empty() => resolve_secret_value(raw),
            _ => {
                let path = local_auth_path()?;
                tokio::fs::read_to_string(path)
                    .await
                    .ok()
                    .and_then(|raw| parse_commandgo_auth_token(&raw))
            }
        }
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let Some(token) = self.resolve_token().await else {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::AuthMissing,
            );
        };
        let response = self
            .client
            .get(self.endpoint())
            .bearer_auth(token)
            .header("Accept", "application/json")
            .send()
            .await;
        let body = match request_json(response).await {
            Ok(body) => body,
            Err(status) => return QuotaSnapshot::error(&self.id, &self.display_name, status),
        };
        parse_commandgo_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for CommandGoProvider {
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

fn local_auth_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(std::path::PathBuf::from(home).join(".commandcode").join("auth.json"))
}

fn find_token_recursive(value: &Value, depth: u8) -> Option<String> {
    if depth > 4 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                let lower = key.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "apikey" | "api_key" | "key" | "token" | "access_token" | "accesstoken" | "oauth_token"
                ) && let Some(text) = item.as_str()
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            map.values().find_map(|item| find_token_recursive(item, depth + 1))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_token_recursive(item, depth + 1)),
        _ => None,
    }
}

pub(crate) fn parse_commandgo_auth_token(raw: &str) -> Option<String> {
    let json: Value = serde_json::from_str(raw).ok()?;
    find_token_recursive(&json, 0)
}

fn commandgo_used_percent(node: &Value) -> Option<f32> {
    if !node.is_object() {
        return None;
    }
    if let Some(pct) = get_first_f64(
        node,
        &[
            "usedPercent",
            "used_percent",
            "used_pct",
            "usedPct",
            "percent",
            "percentage",
        ],
    ) {
        return Some(pct.clamp(0.0, 100.0) as f32);
    }
    let used = get_first_f64(node, &["used"])?;
    let cap = get_first_f64(node, &["cap", "limit", "total"]);
    let pct = match cap {
        Some(cap) if cap > 0.0 => used / cap * 100.0,
        _ if used <= 1.0 => used * 100.0,
        _ => used,
    };
    Some(pct.clamp(0.0, 100.0) as f32)
}

fn format_credits_subtitle(credits: f64) -> String {
    format!("${credits:.2}")
}

pub(crate) fn parse_commandgo_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let mut windows: Vec<QuotaWindow> = Vec::new();
    if let Some(limits) = body.get("windowLimits").filter(|v| v.is_object()) {
        for (key, win_id, label, minutes) in [
            (
                "fiveHour",
                "5h",
                crate::tr!("window.five_hour").into_owned(),
                300,
            ),
            (
                "weekly",
                "7d",
                crate::tr!("window.seven_day").into_owned(),
                10_080,
            ),
        ] {
            let Some(entry) = limits.get(key) else {
                continue;
            };
            let Some(used) = commandgo_used_percent(entry) else {
                continue;
            };
            let reset_at = get_first_timestamp(entry, &["resetAt", "reset_at", "resetTime"]);
            windows.push(
                QuotaWindow::from_used_percent(win_id, label, used, reset_at, None)
                    .with_window_minutes(Some(minutes)),
            );
        }
    }
    let credits_subtitle = body
        .pointer("/credits/monthlyCredits")
        .and_then(value_as_f64)
        .map(format_credits_subtitle);
    if let Some(subtitle) = credits_subtitle {
        let target = windows
            .iter()
            .position(|w| w.id == "5h")
            .or_else(|| (!windows.is_empty()).then_some(0));
        if let Some(index) = target {
            windows[index].subtitle = Some(subtitle);
        }
    }
    let plan = get_first_str(body, &["plan", "tier"])
        .or_else(|| body.pointer("/credits").and_then(|c| get_first_str(c, &["plan", "tier"])))
        .and_then(format_plan_tag);
    finalize_snapshot(id, display_name, windows, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_commandgo_credits_response() {
        let body = json!({
            "credits": {"monthlyCredits": 5.22, "purchasedCredits": 0, "freeCredits": 0},
            "windowLimits": {
                "fiveHour": {"used": 2.5, "cap": 10, "resetAt": 1_780_000_000_000_i64},
                "weekly": {"used": 15, "cap": 50, "resetAt": "2026-12-25T00:00:00Z"}
            }
        });
        let snap = parse_commandgo_usage("commandgo", "Command Code", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d"]);
        assert!((snap.windows[0].used_percent - 25.0).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 30.0).abs() < 0.01);
        assert_eq!(snap.windows[0].subtitle.as_deref(), Some("$5.22"));
    }

    #[test]
    fn commandgo_supports_ratio_used_and_missing_fields() {
        let ratio = parse_commandgo_usage(
            "commandgo",
            "Command Code",
            &json!({"windowLimits": {"fiveHour": {"used": 0.25, "cap": 1}}}),
        );
        assert_eq!(ratio.status, ProviderStatus::Ok);
        assert!((ratio.windows[0].used_percent - 25.0).abs() < 0.01);
        let empty = parse_commandgo_usage("commandgo", "Command Code", &json!({}));
        assert!(matches!(empty.status, ProviderStatus::Error(_)));
    }

    #[test]
    fn parses_local_auth_json_and_reports_missing_token() {
        let token = parse_commandgo_auth_token(r#"{"apiKey":"fake_key","user":{"id":"u"}}"#);
        assert_eq!(token.as_deref(), Some("fake_key"));
        assert!(parse_commandgo_auth_token("{}").is_none());
        assert!(parse_commandgo_auth_token("not json").is_none());
    }
}
