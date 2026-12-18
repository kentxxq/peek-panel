use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::command::{self, CommandError};
use crate::providers::common::{
    build_client, finalize_snapshot, get_first_f64, get_first_str, get_first_timestamp,
    request_json,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const DEFAULT_USAGE_URL: &str = "https://api.github.com/copilot_internal/user";

pub struct CopilotProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: Option<String>,
    client: reqwest::Client,
    usage_url: String,
    credential_paths: Option<Vec<PathBuf>>,
}

impl CopilotProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        api_key: Option<String>,
    ) -> Self {
        Self {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            client: build_client(),
            usage_url: DEFAULT_USAGE_URL.to_string(),
            credential_paths: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_usage_url(mut self, url: String) -> Self {
        self.usage_url = url;
        self
    }

    async fn resolve_token(&self) -> Option<String> {
        match self.api_key.as_deref() {
            Some(raw) if !raw.trim().is_empty() => resolve_secret_value(raw),
            _ => self.read_local_token().await,
        }
    }

    async fn read_local_token(&self) -> Option<String> {
        if let Some(token) = read_gh_auth_token().await {
            return Some(token);
        }
        let candidates = self
            .credential_paths
            .clone()
            .unwrap_or_else(default_copilot_credential_paths);
        read_first_copilot_token(&candidates).await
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
            .get(&self.usage_url)
            .bearer_auth(token)
            .header("Accept", "application/json")
            .header("Editor-Version", "vscode/1.100.0")
            .header("X-GitHub-Api-Version", "2022-11-28")
            .send()
            .await;
        let body = match request_json(response).await {
            Ok(body) => body,
            Err(status) => return QuotaSnapshot::error(&self.id, &self.display_name, status),
        };
        parse_copilot_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for CopilotProvider {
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

async fn read_gh_auth_token() -> Option<String> {
    match command::run_silent_command("gh", &["auth", "token"], Duration::from_secs(8)).await {
        Ok(output) if output.success() => {
            let text = String::from_utf8_lossy(&output.stdout);
            let token = text.trim();
            if token.is_empty() {
                None
            } else {
                Some(token.to_string())
            }
        }
        Ok(_) | Err(CommandError::Spawn(_) | CommandError::Timeout) => None,
    }
}

fn editor_storage_roots() -> Vec<PathBuf> {
    let editors = ["Code", "Code - Insiders", "Cursor", "VSCodium"];
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA") {
        for editor in editors {
            roots.push(PathBuf::from(&appdata).join(editor).join("User").join("globalStorage"));
        }
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        for editor in editors {
            roots.push(
                PathBuf::from(&home)
                    .join("Library")
                    .join("Application Support")
                    .join(editor)
                    .join("User")
                    .join("globalStorage"),
            );
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    if let Some(home) = std::env::var_os("HOME") {
        for editor in editors {
            roots.push(
                PathBuf::from(&home)
                    .join(".config")
                    .join(editor)
                    .join("User")
                    .join("globalStorage"),
            );
        }
    }
    roots
}

fn default_copilot_credential_paths() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for root in editor_storage_roots() {
        for ext in ["github.copilot", "github.copilot-chat"] {
            for file in ["hosts.json", "apps.json"] {
                paths.push(root.join(ext).join(file));
            }
        }
    }
    paths
}

fn find_local_token_recursive(value: &Value, depth: u8) -> Option<String> {
    if depth > 5 {
        return None;
    }
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                let lower = key.to_ascii_lowercase();
                if matches!(
                    lower.as_str(),
                    "oauth_token" | "access_token" | "accesstoken" | "token"
                ) && let Some(text) = item.as_str()
                {
                    let trimmed = text.trim();
                    if !trimmed.is_empty() {
                        return Some(trimmed.to_string());
                    }
                }
            }
            map.values()
                .find_map(|item| find_local_token_recursive(item, depth + 1))
        }
        Value::Array(items) => items
            .iter()
            .find_map(|item| find_local_token_recursive(item, depth + 1)),
        _ => None,
    }
}

pub(crate) fn parse_copilot_local_token(raw: &str) -> Option<String> {
    let json: Value = serde_json::from_str(raw).ok()?;
    find_local_token_recursive(&json, 0)
}

async fn read_first_copilot_token(paths: &[PathBuf]) -> Option<String> {
    for path in paths {
        if let Ok(raw) = tokio::fs::read_to_string(path).await
            && let Some(token) = parse_copilot_local_token(&raw)
        {
            return Some(token);
        }
    }
    None
}

pub(crate) fn parse_copilot_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let mut windows = Vec::new();
    if let Some(quota) = body.pointer("/quota_snapshots/premium_interactions")
        && quota.is_object()
    {
        let used = if let Some(percent_remaining) =
            get_first_f64(quota, &["percent_remaining", "percentRemaining"])
        {
            Some((100.0 - percent_remaining).clamp(0.0, 100.0) as f32)
        } else {
            let entitlement = get_first_f64(quota, &["entitlement"]);
            let remaining = get_first_f64(quota, &["remaining"]);
            match (entitlement, remaining) {
                (Some(entitlement), Some(remaining)) if entitlement > 0.0 => {
                    Some(((1.0 - remaining / entitlement) * 100.0).clamp(0.0, 100.0) as f32)
                }
                _ => None,
            }
        };
        if let Some(used) = used {
            let reset_at = get_first_timestamp(
                body,
                &["quota_reset_date_utc", "quota_reset_date"],
            );
            windows.push(QuotaWindow::from_used_percent(
                "premium",
                crate::tr!("window.premium_interactions").into_owned(),
                used,
                reset_at,
                None,
            ));
        }
    }
    let plan = get_first_str(body, &["copilot_plan"])
        .or_else(|| get_first_str(body, &["plan"]))
        .and_then(format_plan_tag);
    finalize_snapshot(id, display_name, windows, plan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_copilot_quota_response() {
        let body = json!({
            "copilot_plan": "individual",
            "quota_reset_date_utc": "2026-12-31T00:00:00Z",
            "quota_reset_date": "2026-12-31",
            "quota_snapshots": {
                "premium_interactions": {
                    "percent_remaining": 75.0,
                    "entitlement": 300,
                    "remaining": 225
                }
            }
        });
        let snap = parse_copilot_usage("copilot", "GitHub Copilot", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.plan.as_deref(), Some("Individual"));
        assert_eq!(snap.windows.len(), 1);
        assert!((snap.windows[0].used_percent - 25.0).abs() < 0.01);
        assert!(snap.windows[0].reset_at.is_some());
    }

    #[test]
    fn copilot_falls_back_to_entitlement_and_handles_missing_fields() {
        let snap = parse_copilot_usage(
            "copilot",
            "GitHub Copilot",
            &json!({
                "quota_snapshots": {
                    "premium_interactions": {"entitlement": 100, "remaining": 40}
                }
            }),
        );
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert!((snap.windows[0].used_percent - 60.0).abs() < 0.01);
        let empty = parse_copilot_usage("copilot", "GitHub Copilot", &json!({}));
        assert!(matches!(empty.status, ProviderStatus::Error(_)));
    }

    #[test]
    fn parses_local_hosts_json_token() {
        let raw = r#"{"github.com":{"oauth_token":"ghu_fake_info","user":"tester"}}"#;
        assert_eq!(
            parse_copilot_local_token(raw).as_deref(),
            Some("ghu_fake_info")
        );
        assert!(parse_copilot_local_token("{}").is_none());
    }

    #[tokio::test]
    async fn copilot_http_success_and_status_mapping() {
        use crate::providers::common::spawn_mock_server;

        let (url, handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"copilot_plan":"free","quota_snapshots":{"premium_interactions":{"percent_remaining":90}}}"#,
        )
        .await;
        let provider = CopilotProvider::new(
            "copilot".to_string(),
            "GitHub Copilot".to_string(),
            300,
            Some("fake_key".to_string()),
        )
        .with_usage_url(url);
        let snap = provider.fetch().await;
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.plan.as_deref(), Some("Free"));
        let _ = handle.await;

        for (status, expected) in [
            (401, ProviderStatus::AuthMissing),
            (403, ProviderStatus::AuthMissing),
            (429, ProviderStatus::RateLimited),
        ] {
            let (url, handle) = spawn_mock_server(status, vec![], "{}").await;
            let provider = CopilotProvider::new(
                "copilot".to_string(),
                "GitHub Copilot".to_string(),
                300,
                Some("fake_key".to_string()),
            )
            .with_usage_url(url);
            let snap = provider.fetch().await;
            assert_eq!(snap.status, expected, "status {status}");
            let _ = handle.await;
        }
    }
}
