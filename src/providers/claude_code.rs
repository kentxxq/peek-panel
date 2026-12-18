use std::path::PathBuf;
use std::sync::Mutex;

use reqwest::StatusCode;
use reqwest::header::HeaderMap;
use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow};
use crate::providers::common::{
    build_client, classify_status, finalize_snapshot, get_first_f64, get_first_timestamp,
};
use crate::providers::{BoxFuture, QuotaProvider, format_error_chain, resolve_secret_value};

const DEFAULT_USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const MIN_COOLDOWN_SECS: i64 = 300;

pub struct ClaudeCodeProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: Option<String>,
    client: reqwest::Client,
    usage_url: String,
    credentials_path: Option<PathBuf>,
    state: Mutex<ClaudeFetchState>,
}

#[derive(Default)]
struct ClaudeFetchState {
    gate: ClaudeRateGate,
    last_ok: Option<QuotaSnapshot>,
}

#[derive(Default)]
struct ClaudeRateGate {
    cooldown_until: Option<i64>,
}

impl ClaudeRateGate {
    fn is_cooling_down(&self, now: i64) -> bool {
        self.cooldown_until.is_some_and(|until| now < until)
    }

    fn record_rate_limit(&mut self, now: i64, retry_after_secs: Option<i64>) {
        let cooldown = retry_after_secs.unwrap_or(0).max(MIN_COOLDOWN_SECS);
        self.cooldown_until = Some(now.saturating_add(cooldown));
    }

    fn record_success(&mut self) {
        self.cooldown_until = None;
    }
}

impl ClaudeCodeProvider {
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
            credentials_path: None,
            state: Mutex::new(ClaudeFetchState::default()),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_usage_url(mut self, url: String) -> Self {
        self.usage_url = url;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_credentials_path(mut self, path: PathBuf) -> Self {
        self.credentials_path = Some(path);
        self
    }

    async fn resolve_token(&self) -> Option<String> {
        match self.api_key.as_deref() {
            Some(raw) if !raw.trim().is_empty() => resolve_secret_value(raw),
            _ => self.read_local_credentials().await,
        }
    }

    async fn read_local_credentials(&self) -> Option<String> {
        let path = self
            .credentials_path
            .clone()
            .or_else(default_credentials_path);
        if let Some(path) = path
            && let Ok(raw) = tokio::fs::read_to_string(&path).await
            && let Some(token) = parse_claude_credentials_token(&raw)
        {
            return Some(token);
        }
        if self.credentials_path.is_some() {
            return None;
        }
        read_keychain_token().await
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let now = chrono::Utc::now().timestamp();
        {
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.gate.is_cooling_down(now) {
                if let Some(snapshot) = state.last_ok.clone() {
                    return snapshot;
                }
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::RateLimited,
                );
            }
        }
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
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("User-Agent", "claude-cli/2.1.0 (external, cli)")
            .send()
            .await;
        let response = match response {
            Ok(response) => response,
            Err(err) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!(
                            "provider.request_failed",
                            error = format_error_chain(&err)
                        )
                        .into_owned(),
                    ),
                );
            }
        };
        let status = response.status();
        if status == StatusCode::TOO_MANY_REQUESTS {
            let retry_after = parse_retry_after_header(response.headers(), now);
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.gate.record_rate_limit(now, retry_after);
            if let Some(snapshot) = state.last_ok.clone() {
                return snapshot;
            }
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::RateLimited,
            );
        }
        if let Err(status) = classify_status(status) {
            return QuotaSnapshot::error(&self.id, &self.display_name, status);
        }
        let body = match response.json::<Value>().await {
            Ok(body) => body,
            Err(err) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!(
                            "provider.response_json_failed",
                            error = format_error_chain(&err)
                        )
                        .into_owned(),
                    ),
                );
            }
        };
        let snapshot = parse_claude_usage(&self.id, &self.display_name, &body);
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if snapshot.status == ProviderStatus::Ok {
            state.gate.record_success();
            state.last_ok = Some(snapshot.clone());
        }
        snapshot
    }
}

impl QuotaProvider for ClaudeCodeProvider {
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

fn default_credentials_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".claude").join(".credentials.json"))
}

pub(crate) fn parse_claude_credentials_token(raw: &str) -> Option<String> {
    let json: Value = serde_json::from_str(raw).ok()?;
    let token = json
        .pointer("/claudeAiOauth/accessToken")
        .and_then(Value::as_str)
        .or_else(|| {
            json.pointer("/claudeAiOauth/access_token")
                .and_then(Value::as_str)
        })
        .or_else(|| json.get("access_token").and_then(Value::as_str))
        .or_else(|| json.get("accessToken").and_then(Value::as_str))?;
    let trimmed = token.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(target_os = "macos")]
async fn read_keychain_token() -> Option<String> {
    let output = crate::providers::command::run_silent_command(
        "security",
        &[
            "find-generic-password",
            "-s",
            "Claude Code-credentials",
            "-w",
        ],
        std::time::Duration::from_secs(8),
    )
    .await
    .ok()?;
    if !output.success() {
        return None;
    }
    parse_claude_credentials_token(&String::from_utf8_lossy(&output.stdout))
}

#[cfg(not(target_os = "macos"))]
async fn read_keychain_token() -> Option<String> {
    None
}

pub(crate) fn parse_retry_after_header(headers: &HeaderMap, now: i64) -> Option<i64> {
    let raw = headers.get("retry-after")?.to_str().ok()?;
    parse_retry_after_value(raw, now)
}

pub(crate) fn parse_retry_after_value(raw: &str, now: i64) -> Option<i64> {
    let trimmed = raw.trim();
    if let Ok(secs) = trimmed.parse::<i64>() {
        return Some(secs.max(0));
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(trimmed) {
        return Some((dt.timestamp() - now).max(0));
    }
    None
}

fn parse_claude_window(
    node: Option<&Value>,
    win_id: &str,
    label: String,
    minutes: u32,
) -> Option<QuotaWindow> {
    let node = node.filter(|v| v.is_object())?;
    let used = get_first_f64(node, &["utilization", "used_percent", "percent"])?;
    let reset_at = get_first_timestamp(node, &["resets_at", "resetsAt", "reset_at", "resetAt"]);
    Some(
        QuotaWindow::from_used_percent(win_id, label, used as f32, reset_at, None)
            .with_window_minutes(Some(minutes)),
    )
}

pub(crate) fn parse_claude_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let mut windows = Vec::new();
    if let Some(w) = parse_claude_window(
        body.get("five_hour"),
        "5h",
        crate::tr!("window.five_hour").into_owned(),
        300,
    ) {
        windows.push(w);
    }
    if let Some(w) = parse_claude_window(
        body.get("seven_day"),
        "7d",
        crate::tr!("window.seven_day").into_owned(),
        10_080,
    ) {
        windows.push(w);
    }
    if let Some(w) = parse_claude_window(
        body.get("seven_day_opus"),
        "7d-opus",
        crate::tr!("window.seven_day_opus").into_owned(),
        10_080,
    ) {
        windows.push(w);
    }
    if let Some(w) = parse_claude_window(
        body.get("seven_day_sonnet"),
        "7d-sonnet",
        crate::tr!("window.seven_day_sonnet").into_owned(),
        10_080,
    ) {
        windows.push(w);
    }
    finalize_snapshot(id, display_name, windows, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_typical_claude_usage_with_optional_model_windows() {
        let body = json!({
            "five_hour": {"utilization": 23.5, "resets_at": "2026-12-18T20:00:00Z"},
            "seven_day": {"utilization": 40.0, "resets_at": "2026-12-24T00:00:00Z"},
            "seven_day_opus": null,
            "seven_day_sonnet": {"utilization": 12.0, "resets_at": "2026-12-24T00:00:00Z"}
        });
        let snap = parse_claude_usage("claude", "Claude Code", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d", "7d-sonnet"]);
        assert!((snap.windows[0].used_percent - 23.5).abs() < 0.01);
        assert!(snap.windows[0].reset_at.is_some());
    }

    #[test]
    fn claude_missing_data_returns_error() {
        let snap = parse_claude_usage("claude", "Claude Code", &json!({}));
        assert!(matches!(snap.status, ProviderStatus::Error(_)));
    }

    #[test]
    fn parses_local_credentials_shapes() {
        let nested = r#"{"claudeAiOauth":{"accessToken":"fake_key"}}"#;
        assert_eq!(
            parse_claude_credentials_token(nested).as_deref(),
            Some("fake_key")
        );
        let flat = r#"{"access_token":"fake_key"}"#;
        assert_eq!(
            parse_claude_credentials_token(flat).as_deref(),
            Some("fake_key")
        );
        assert!(parse_claude_credentials_token("{}").is_none());
    }

    #[test]
    fn rate_gate_uses_retry_after_or_default_300_seconds() {
        let mut gate = ClaudeRateGate::default();
        assert!(!gate.is_cooling_down(1_000));
        gate.record_rate_limit(1_000, None);
        assert!(gate.is_cooling_down(1_299));
        assert!(!gate.is_cooling_down(1_300));
        gate.record_rate_limit(1_000, Some(60));
        assert!(gate.is_cooling_down(1_299));
        gate.record_rate_limit(1_000, Some(600));
        assert!(gate.is_cooling_down(1_599));
        assert!(!gate.is_cooling_down(1_600));
        gate.record_success();
        assert!(!gate.is_cooling_down(1_001));
    }

    #[test]
    fn parses_retry_after_seconds_and_http_date() {
        assert_eq!(parse_retry_after_value("120", 0), Some(120));
        assert_eq!(parse_retry_after_value("0", 0), Some(0));
        assert_eq!(
            parse_retry_after_value("Thu, 01 Jan 1970 00:10:00 GMT", 0),
            Some(600)
        );
        assert_eq!(parse_retry_after_value("invalid", 0), None);
    }

    #[tokio::test]
    async fn rate_gate_keeps_last_snapshot_during_cooldown() {
        let provider = ClaudeCodeProvider::new(
            "claude".to_string(),
            "Claude Code".to_string(),
            600,
            Some("$MISSING_CLAUDE_ENV".to_string()),
        );
        let last = parse_claude_usage(
            "claude",
            "Claude Code",
            &json!({"five_hour": {"utilization": 10.0}}),
        );
        {
            let mut state = provider.state.lock().unwrap();
            state.last_ok = Some(last.clone());
            state
                .gate
                .record_rate_limit(chrono::Utc::now().timestamp(), None);
        }
        let snap = provider.fetch().await;
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
    }

    #[tokio::test]
    async fn claude_429_uses_retry_after_cooldown_and_skips_next_http_call() {
        use crate::providers::common::spawn_mock_server;

        let (url, handle) = spawn_mock_server(
            429,
            vec![("Retry-After", "600".to_string())],
            "{}",
        )
        .await;
        let provider = ClaudeCodeProvider::new(
            "claude".to_string(),
            "Claude Code".to_string(),
            600,
            Some("fake_key".to_string()),
        )
        .with_usage_url(url);
        let first = provider.fetch().await;
        assert_eq!(first.status, ProviderStatus::RateLimited);
        let now = chrono::Utc::now().timestamp();
        {
            let state = provider.state.lock().unwrap();
            let until = state.gate.cooldown_until.expect("cooldown recorded");
            assert!(until >= now + 590, "cooldown until {until}, now {now}");
        }
        let second = provider.fetch().await;
        assert_eq!(second.status, ProviderStatus::RateLimited);
        assert_eq!(handle.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn claude_reads_local_credentials_file_and_fetches_usage() {
        use crate::providers::common::spawn_mock_server;

        let (url, handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"five_hour":{"utilization":10.0,"resets_at":"2026-12-18T20:00:00Z"}}"#,
        )
        .await;
        let path = std::env::temp_dir().join(format!(
            "peek-panel-ai-claude-creds-{}.json",
            std::process::id()
        ));
        tokio::fs::write(&path, r#"{"claudeAiOauth":{"accessToken":"fake_key"}}"#)
            .await
            .unwrap();
        let provider = ClaudeCodeProvider::new(
            "claude".to_string(),
            "Claude Code".to_string(),
            600,
            None,
        )
        .with_usage_url(url)
        .with_credentials_path(path.clone());
        let snap = provider.fetch().await;
        let _ = tokio::fs::remove_file(&path).await;
        let count = handle.await.unwrap();
        assert_eq!(count, 1);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
    }
}
