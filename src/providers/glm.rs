use serde_json::Value;

use crate::core::config::ProviderRegion;
use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::common::{
    build_client, extract_used_percent, finalize_snapshot, get_first_str, get_first_timestamp,
    request_json,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const CN_BASE_URL: &str = "https://open.bigmodel.cn";
const GLOBAL_BASE_URL: &str = "https://api.z.ai";
const USAGE_PATH: &str = "/api/monitor/usage/quota/limit";

pub struct GlmProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    region: ProviderRegion,
    api_key: String,
    base_url: Option<String>,
    client: reqwest::Client,
}

impl GlmProvider {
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
        let base = self
            .base_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(match self.region {
                ProviderRegion::Cn => CN_BASE_URL,
                ProviderRegion::Global => GLOBAL_BASE_URL,
            });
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
        parse_glm_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for GlmProvider {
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

pub(crate) fn parse_glm_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    if body.get("success").and_then(Value::as_bool) == Some(false) {
        let msg = body
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("request failed");
        return QuotaSnapshot::error(
            id,
            display_name,
            ProviderStatus::Error(msg.to_string()),
        );
    }
    let data = body.get("data").unwrap_or(body);
    let mut windows = Vec::new();
    if let Some(limits) = data
        .get("limits")
        .or_else(|| body.get("limits"))
        .and_then(Value::as_array)
    {
        for limit in limits {
            let Some(kind) = classify_glm_limit(limit) else {
                continue;
            };
            let Some(used) = extract_used_percent(limit) else {
                continue;
            };
            let reset_at = get_first_timestamp(
                limit,
                &[
                    "nextResetTime",
                    "next_reset_time",
                    "resetTime",
                    "reset_at",
                    "resetAt",
                ],
            );
            let (win_id, label, minutes) = match kind {
                GlmLimitKind::FiveHour => (
                    "5h",
                    crate::tr!("window.five_hour").into_owned(),
                    300,
                ),
                GlmLimitKind::Weekly => (
                    "7d",
                    crate::tr!("window.seven_day").into_owned(),
                    10_080,
                ),
                GlmLimitKind::Monthly => (
                    "monthly",
                    crate::tr!("window.monthly_quota").into_owned(),
                    43_200,
                ),
            };
            if windows.iter().any(|w: &QuotaWindow| w.id == win_id) {
                continue;
            }
            windows.push(
                QuotaWindow::from_used_percent(win_id, label, used, reset_at, None)
                    .with_window_minutes(Some(minutes)),
            );
        }
    }
    let plan = get_first_str(data, &["level"])
        .or_else(|| get_first_str(data, &["plan", "plan_type", "planName", "packageName"]))
        .or_else(|| {
            get_first_str(
                body,
                &["level", "plan", "plan_type", "planName", "packageName"],
            )
        })
        .and_then(format_plan_tag);
    finalize_snapshot(id, display_name, windows, plan)
}

enum GlmLimitKind {
    FiveHour,
    Weekly,
    Monthly,
}

fn classify_glm_limit(limit: &Value) -> Option<GlmLimitKind> {
    let text = [
        get_first_str(limit, &["type"]),
        get_first_str(limit, &["name", "window", "period", "description"]),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
    .to_ascii_lowercase();
    if text.contains("5h")
        || text.contains("hour")
        || text.contains("小时")
        || text.contains("rolling")
    {
        return Some(GlmLimitKind::FiveHour);
    }
    if text.contains("week") || text.contains("7d") || text.contains("周") {
        return Some(GlmLimitKind::Weekly);
    }
    if text.contains("month") || text.contains("30d") || text.contains("月") {
        return Some(GlmLimitKind::Monthly);
    }
    let unit = limit.get("unit").and_then(Value::as_i64);
    let number = limit.get("number").and_then(Value::as_i64);
    match unit {
        Some(6) => return Some(GlmLimitKind::Weekly),
        Some(5) => return Some(GlmLimitKind::Monthly),
        Some(3) if number == Some(5) || number.is_none() => {
            return Some(GlmLimitKind::FiveHour);
        }
        _ => {}
    }
    let type_lower = get_first_str(limit, &["type"])
        .unwrap_or("")
        .to_ascii_lowercase();
    if type_lower.contains("time") {
        return Some(GlmLimitKind::Monthly);
    }
    if type_lower.contains("token") || type_lower.contains("credit") {
        return Some(GlmLimitKind::FiveHour);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_glm_limits_in_order() {
        let body = json!({
            "success": true,
            "data": {
                "level": "pro",
                "limits": [
                    {
                        "type": "CREDIT_LIMIT",
                        "unit": 6,
                        "number": 1,
                        "percentage": 13,
                        "nextResetTime": 1758400000000_i64
                    },
                    {
                        "type": "CREDIT_LIMIT",
                        "unit": 3,
                        "number": 5,
                        "percentage": 42,
                        "nextResetTime": 1758000000000_i64
                    },
                    {
                        "type": "TIME_LIMIT",
                        "unit": 5,
                        "number": 1,
                        "usage": 500,
                        "currentValue": 25,
                        "nextResetTime": 1758600000000_i64
                    }
                ]
            }
        });
        let snap = parse_glm_usage("glm", "GLM", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.plan.as_deref(), Some("Pro"));
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d", "monthly"]);
        assert!((snap.windows[0].used_percent - 42.0).abs() < 0.01);
        assert!((snap.windows[1].used_percent - 13.0).abs() < 0.01);
        assert!((snap.windows[2].used_percent - 5.0).abs() < 0.01);
        assert_eq!(snap.windows[0].reset_at, Some(1_758_000_000));
    }

    #[test]
    fn glm_missing_fields_and_business_error_are_handled() {
        let snap = parse_glm_usage("glm", "GLM", &json!({"data": {"limits": []}}));
        assert!(matches!(snap.status, ProviderStatus::Error(_)));
        let failed = parse_glm_usage(
            "glm",
            "GLM",
            &json!({"success": false, "msg": "invalid key"}),
        );
        assert_eq!(
            failed.status,
            ProviderStatus::Error("invalid key".to_string())
        );
    }

    #[test]
    fn glm_classifies_legacy_token_and_time_limits() {
        assert!(matches!(
            classify_glm_limit(&json!({"type": "TOKENS_LIMIT", "unit": 3, "number": 5})),
            Some(GlmLimitKind::FiveHour)
        ));
        assert!(matches!(
            classify_glm_limit(&json!({"type": "TOKENS_LIMIT", "unit": 6, "number": 1})),
            Some(GlmLimitKind::Weekly)
        ));
        assert!(matches!(
            classify_glm_limit(&json!({"type": "TIME_LIMIT", "percentage": 7})),
            Some(GlmLimitKind::Monthly)
        ));
    }

    #[tokio::test]
    async fn glm_http_success_and_auth_rate_limit_status_mapping() {
        use crate::providers::common::spawn_mock_server;

        let (url, handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"success":true,"data":{"level":"pro","limits":[{"type":"CREDIT_LIMIT","unit":3,"number":5,"percentage":42}]}}"#,
        )
        .await;
        let provider = GlmProvider::new(
            "glm".to_string(),
            "GLM".to_string(),
            180,
            ProviderRegion::Cn,
            "fake_key".to_string(),
            Some(url),
        );
        let snap = provider.fetch().await;
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
        let _ = handle.await;

        for (status, expected) in [
            (401, ProviderStatus::AuthMissing),
            (403, ProviderStatus::AuthMissing),
            (429, ProviderStatus::RateLimited),
        ] {
            let (url, handle) = spawn_mock_server(status, vec![], "{}").await;
            let provider = GlmProvider::new(
                "glm".to_string(),
                "GLM".to_string(),
                180,
                ProviderRegion::Cn,
                "fake_key".to_string(),
                Some(url),
            );
            let snap = provider.fetch().await;
            assert_eq!(snap.status, expected, "status {status}");
            let _ = handle.await;
        }
    }
}
