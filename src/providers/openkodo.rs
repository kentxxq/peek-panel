use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::common::{
    build_client, finalize_snapshot, get_first_f64, get_first_str, get_first_timestamp,
    request_json,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const DEFAULT_BASE_URL: &str = "https://openkodo.ai";
const USAGE_PATH: &str = "/api/plugin/usage";

pub struct OpenKodoProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: String,
    base_url: Option<String>,
    client: reqwest::Client,
}

impl OpenKodoProvider {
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
        parse_openkodo_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for OpenKodoProvider {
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

pub(crate) fn parse_openkodo_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let root = body.get("data").filter(|v| v.is_object()).unwrap_or(body);
    let mut windows = Vec::new();
    let specs = [
        (
            "window_5h_used_pct",
            "resets_5h_at",
            "5h",
            crate::tr!("window.five_hour").into_owned(),
            300,
        ),
        (
            "window_7d_used_pct",
            "resets_7d_at",
            "7d",
            crate::tr!("window.seven_day").into_owned(),
            10_080,
        ),
        (
            "plan_used_pct",
            "period_end",
            "monthly",
            crate::tr!("window.monthly_quota").into_owned(),
            43_200,
        ),
    ];
    for (pct_key, reset_key, win_id, label, minutes) in specs {
        let Some(used) = get_first_f64(root, &[pct_key]) else {
            continue;
        };
        let reset_at = get_first_timestamp(root, &[reset_key]);
        windows.push(
            QuotaWindow::from_used_percent(win_id, label, used as f32, reset_at, None)
                .with_window_minutes(Some(minutes)),
        );
    }
    let plan = get_first_str(root, &["plan", "tier"])
        .or_else(|| get_first_str(body, &["plan", "tier"]))
        .and_then(format_plan_tag);
    finalize_snapshot(id, display_name, windows, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_openkodo_usage() {
        let body = json!({
            "api_version": 1,
            "plan": "Pro",
            "plan_used_pct": 19.3,
            "window_5h_used_pct": 94.4,
            "window_7d_used_pct": 38.6,
            "resets_5h_at": "2026-11-30T16:11:44Z",
            "resets_7d_at": "2026-12-07T10:02:22Z",
            "period_end": "2026-12-30T10:02:22Z"
        });
        let snap = parse_openkodo_usage("openkodo", "OpenKodo", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.plan.as_deref(), Some("Pro"));
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d", "monthly"]);
        assert!((snap.windows[0].used_percent - 94.4).abs() < 0.05);
        assert!(snap.windows[0].reset_at.is_some());
    }

    #[test]
    fn openkodo_skips_missing_windows_and_errors_when_empty() {
        let partial = parse_openkodo_usage("openkodo", "OpenKodo", &json!({"window_5h_used_pct": 10}));
        assert_eq!(partial.status, ProviderStatus::Ok);
        assert_eq!(partial.windows.len(), 1);
        let empty = parse_openkodo_usage("openkodo", "OpenKodo", &json!({}));
        assert!(matches!(empty.status, ProviderStatus::Error(_)));
    }
}
