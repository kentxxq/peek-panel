use std::path::PathBuf;

use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow};
use crate::providers::common::{
    build_client, finalize_snapshot, get_first_f64, get_first_str, get_first_timestamp,
    request_json, value_as_f64,
};
use crate::providers::{BoxFuture, QuotaProvider, resolve_secret_value};

const DEFAULT_USAGE_URL: &str =
    "https://cloudcode-pa.googleapis.com/v1internal:retrieveUserQuota";
const DEFAULT_REFRESH_URL: &str = "https://oauth2.googleapis.com/token";

pub struct GeminiProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    api_key: Option<String>,
    client: reqwest::Client,
    usage_url: String,
    refresh_url: String,
    credentials_path: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct GeminiCredentials {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expiry_date_ms: Option<i64>,
    pub client_id: Option<String>,
    pub client_secret: Option<String>,
}

impl GeminiProvider {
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
            refresh_url: DEFAULT_REFRESH_URL.to_string(),
            credentials_path: None,
        }
    }

    #[cfg(test)]
    pub(crate) fn with_urls(mut self, usage_url: String, refresh_url: String) -> Self {
        self.usage_url = usage_url;
        self.refresh_url = refresh_url;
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
            _ => self.read_local_token().await,
        }
    }

    async fn read_local_token(&self) -> Option<String> {
        let path = self
            .credentials_path
            .clone()
            .or_else(default_credentials_path)?;
        let raw = tokio::fs::read_to_string(path).await.ok()?;
        let creds = parse_gemini_credentials(&raw)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let expired = creds
            .expiry_date_ms
            .is_some_and(|expiry| expiry <= now_ms);
        if expired
            && let Some(refresh_token) = creds.refresh_token.as_deref()
        {
            let client_id = creds
                .client_id
                .clone()
                .or_else(|| env_non_empty("GEMINI_OAUTH_CLIENT_ID"));
            let client_secret = creds
                .client_secret
                .clone()
                .or_else(|| env_non_empty("GEMINI_OAUTH_CLIENT_SECRET"));
            if let (Some(client_id), Some(client_secret)) = (client_id, client_secret)
                && let Some(refreshed) = self
                    .refresh_access_token(refresh_token, &client_id, &client_secret)
                    .await
            {
                return Some(refreshed);
            }
        }
        let token = creds.access_token.trim();
        if token.is_empty() {
            None
        } else {
            Some(token.to_string())
        }
    }

    async fn refresh_access_token(
        &self,
        refresh_token: &str,
        client_id: &str,
        client_secret: &str,
    ) -> Option<String> {
        let body = format!(
            "client_id={}&client_secret={}&refresh_token={}&grant_type=refresh_token",
            percent_encode_form(client_id),
            percent_encode_form(client_secret),
            percent_encode_form(refresh_token),
        );
        let response = self
            .client
            .post(&self.refresh_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .header("Accept", "application/json")
            .body(body)
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let json: Value = response.json().await.ok()?;
        json.get("access_token")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(str::to_string)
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
            .post(&self.usage_url)
            .bearer_auth(token)
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .body("{}")
            .send()
            .await;
        let body = match request_json(response).await {
            Ok(body) => body,
            Err(status) => return QuotaSnapshot::error(&self.id, &self.display_name, status),
        };
        parse_gemini_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for GeminiProvider {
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

fn percent_encode_form(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{:02X}", byte));
        }
    }
    out
}

fn default_credentials_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".gemini").join("oauth_creds.json"))
}

fn env_non_empty(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn parse_optional_string(json: &Value, key: &str) -> Option<String> {
    json.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

pub(crate) fn parse_gemini_credentials(raw: &str) -> Option<GeminiCredentials> {
    let json: Value = serde_json::from_str(raw).ok()?;
    let access_token = json
        .get("access_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let refresh_token = parse_optional_string(&json, "refresh_token");
    let expiry_date_ms = json.get("expiry_date").and_then(value_as_f64).map(|v| v as i64);
    let client_id = parse_optional_string(&json, "client_id");
    let client_secret = parse_optional_string(&json, "client_secret");
    if access_token.is_empty() && refresh_token.is_none() {
        return None;
    }
    Some(GeminiCredentials {
        access_token,
        refresh_token,
        expiry_date_ms,
        client_id,
        client_secret,
    })
}

fn bucket_window_meta(
    model: &str,
    index: usize,
) -> (String, String, Option<u32>) {
    let lower = model.to_ascii_lowercase();
    let contains_any = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    if contains_any(&["5h", "five_hour", "five-hour", "hour", "rolling"]) {
        (
            "5h".to_string(),
            crate::tr!("window.five_hour").into_owned(),
            Some(300),
        )
    } else if contains_any(&["7d", "week", "seven_day", "seven-day"]) {
        (
            "7d".to_string(),
            crate::tr!("window.seven_day").into_owned(),
            Some(10_080),
        )
    } else if contains_any(&["month", "30d", "monthly"]) {
        (
            "monthly".to_string(),
            crate::tr!("window.monthly_quota").into_owned(),
            Some(43_200),
        )
    } else if lower.contains("pro") {
        ("gemini-pro".to_string(), "Pro".to_string(), None)
    } else if lower.contains("flash") {
        ("gemini-flash".to_string(), "Flash".to_string(), None)
    } else if !model.trim().is_empty() {
        let id = lower
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect::<String>();
        (id, model.trim().to_string(), None)
    } else {
        (
            format!("bucket-{index}"),
            format!("Bucket {}", index + 1),
            None,
        )
    }
}

pub(crate) fn parse_gemini_usage(
    id: &str,
    display_name: &str,
    body: &Value,
) -> QuotaSnapshot {
    let root = body
        .get("response")
        .filter(|v| v.is_object())
        .unwrap_or(body);
    let mut buckets: Vec<&Value> = Vec::new();
    if let Some(groups) = root.get("groups").and_then(Value::as_array) {
        for group in groups {
            if let Some(items) = group.get("buckets").and_then(Value::as_array) {
                buckets.extend(items.iter());
            }
        }
    }
    if let Some(items) = root.get("buckets").and_then(Value::as_array) {
        buckets.extend(items.iter());
    }
    let mut windows: Vec<QuotaWindow> = Vec::new();
    for (index, bucket) in buckets.into_iter().enumerate() {
        let Some(remaining_fraction) =
            get_first_f64(bucket, &["remainingFraction", "remaining_fraction"])
        else {
            continue;
        };
        let model = get_first_str(
            bucket,
            &["modelId", "model_id", "model", "name", "displayName", "id"],
        )
        .unwrap_or("");
        let reset_at = get_first_timestamp(
            bucket,
            &["resetTime", "reset_time", "resets_at", "resetAt"],
        );
        let (win_id, label, minutes) = bucket_window_meta(model, index);
        if windows.iter().any(|w| w.id == win_id) {
            continue;
        }
        windows.push(
            QuotaWindow::from_remaining_fraction(
                win_id,
                label,
                remaining_fraction as f32,
                reset_at,
                None,
            )
            .with_window_minutes(minutes),
        );
    }
    finalize_snapshot(id, display_name, windows, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::Mutex;

    static GEMINI_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn parses_typical_gemini_groups_buckets() {
        let body = json!({
            "groups": [{
                "groupId": "core",
                "buckets": [
                    {"modelId": "gemini-2.5-pro", "remainingFraction": 0.75, "resetTime": "2026-12-19T00:00:00Z"},
                    {"modelId": "gemini-2.5-flash", "remainingFraction": 0.5, "resetTime": "2026-12-19T00:00:00Z"}
                ]
            }]
        });
        let snap = parse_gemini_usage("gemini", "Gemini CLI", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 2);
        assert_eq!(snap.windows[0].label, "Pro");
        assert!((snap.windows[0].used_percent - 25.0).abs() < 0.01);
        assert_eq!(snap.windows[1].label, "Flash");
        assert!((snap.windows[1].used_percent - 50.0).abs() < 0.01);
    }

    #[test]
    fn parses_top_level_buckets_and_sorts_hour_week_month() {
        let body = json!({
            "buckets": [
                {"modelId": "monthly", "remainingFraction": 0.9},
                {"modelId": "7d", "remainingFraction": 0.8},
                {"modelId": "5h", "remainingFraction": 0.7},
                {"modelId": "gemini-pro", "remainingFraction": 0.6}
            ]
        });
        let snap = parse_gemini_usage("gemini", "Gemini CLI", &body);
        assert_eq!(snap.status, ProviderStatus::Ok);
        let ids: Vec<_> = snap.windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d", "monthly", "gemini-pro"]);
        assert!((snap.windows[0].used_percent - 30.0).abs() < 0.01);
    }

    #[test]
    fn gemini_missing_buckets_returns_error() {
        let snap = parse_gemini_usage("gemini", "Gemini CLI", &json!({}));
        assert!(matches!(snap.status, ProviderStatus::Error(_)));
    }

    #[test]
    fn parses_local_gemini_credentials() {
        let creds = parse_gemini_credentials(
            r#"{"access_token":"fake_key","refresh_token":"fake_secret","expiry_date":1700000000000,"client_id":"fake_info","client_secret":"fake_secret"}"#,
        )
        .unwrap();
        assert_eq!(creds.access_token, "fake_key");
        assert_eq!(creds.refresh_token.as_deref(), Some("fake_secret"));
        assert_eq!(creds.expiry_date_ms, Some(1_700_000_000_000));
        assert_eq!(creds.client_id.as_deref(), Some("fake_info"));
        assert_eq!(creds.client_secret.as_deref(), Some("fake_secret"));
        let minimal = parse_gemini_credentials(r#"{"access_token":"fake_key"}"#).unwrap();
        assert_eq!(minimal.client_id, None);
        assert_eq!(minimal.client_secret, None);
        assert!(parse_gemini_credentials("{}").is_none());
    }

    #[test]
    fn percent_encodes_refresh_token_form_values() {
        assert_eq!(percent_encode_form("a b/+"), "a%20b%2F%2B");
    }

    #[tokio::test]
    async fn gemini_refreshes_expired_local_credentials_without_writing_back() {
        use crate::providers::common::spawn_mock_server;

        let (usage_url, usage_handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"buckets":[{"modelId":"gemini-pro","remainingFraction":0.75}]}"#,
        )
        .await;
        let (refresh_url, refresh_handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"access_token":"new_fake_token"}"#,
        )
        .await;
        let path = std::env::temp_dir().join(format!(
            "peek-panel-ai-gemini-creds-{}.json",
            std::process::id()
        ));
        let original = r#"{"access_token":"old_fake_token","refresh_token":"fake_refresh","expiry_date":1,"client_id":"fake_info","client_secret":"fake_secret"}"#;
        tokio::fs::write(&path, original).await.unwrap();
        let provider = GeminiProvider::new(
            "gemini".to_string(),
            "Gemini CLI".to_string(),
            300,
            None,
        )
        .with_urls(usage_url, refresh_url)
        .with_credentials_path(path.clone());
        let snap = provider.fetch().await;
        let after = tokio::fs::read_to_string(&path).await.unwrap();
        let _ = tokio::fs::remove_file(&path).await;
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(after, original, "local credential file must stay read-only");
        assert_eq!(usage_handle.await.unwrap(), 1);
        assert_eq!(refresh_handle.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn gemini_skips_refresh_without_client_id_and_client_secret() {
        use crate::providers::common::spawn_mock_server;

        let _guard = GEMINI_ENV_LOCK.lock().unwrap();
        unsafe {
            std::env::remove_var("GEMINI_OAUTH_CLIENT_ID");
            std::env::remove_var("GEMINI_OAUTH_CLIENT_SECRET");
        }
        let (usage_url, usage_handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"buckets":[{"modelId":"gemini-pro","remainingFraction":0.75}]}"#,
        )
        .await;
        let path = std::env::temp_dir().join(format!(
            "peek-panel-ai-gemini-skip-refresh-{}.json",
            std::process::id()
        ));
        let original = r#"{"access_token":"old_fake_token","refresh_token":"fake_refresh","expiry_date":1}"#;
        tokio::fs::write(&path, original).await.unwrap();
        let provider = GeminiProvider::new(
            "gemini".to_string(),
            "Gemini CLI".to_string(),
            300,
            None,
        )
        // 若错误地尝试刷新，会先命中同一 mock 服务的 refresh URL 导致后续 usage 请求失败。
        .with_urls(usage_url.clone(), usage_url)
        .with_credentials_path(path.clone());
        let snap = provider.fetch().await;
        let after = tokio::fs::read_to_string(&path).await.unwrap();
        let _ = tokio::fs::remove_file(&path).await;
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(after, original, "local credential file must stay read-only");
        assert_eq!(usage_handle.await.unwrap(), 1);
    }

    #[tokio::test]
    async fn gemini_uses_env_client_credentials_for_refresh_fallback() {
        use crate::providers::common::spawn_mock_server;

        let _guard = GEMINI_ENV_LOCK.lock().unwrap();
        unsafe {
            std::env::set_var("GEMINI_OAUTH_CLIENT_ID", "fake_info");
            std::env::set_var("GEMINI_OAUTH_CLIENT_SECRET", "fake_secret");
        }
        let (usage_url, usage_handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"buckets":[{"modelId":"gemini-pro","remainingFraction":0.75}]}"#,
        )
        .await;
        let (refresh_url, refresh_handle) = spawn_mock_server(
            200,
            vec![],
            r#"{"access_token":"new_fake_token"}"#,
        )
        .await;
        let path = std::env::temp_dir().join(format!(
            "peek-panel-ai-gemini-env-refresh-{}.json",
            std::process::id()
        ));
        let original = r#"{"access_token":"old_fake_token","refresh_token":"fake_refresh","expiry_date":1}"#;
        tokio::fs::write(&path, original).await.unwrap();
        let provider = GeminiProvider::new(
            "gemini".to_string(),
            "Gemini CLI".to_string(),
            300,
            None,
        )
        .with_urls(usage_url, refresh_url)
        .with_credentials_path(path.clone());
        let snap = provider.fetch().await;
        let after = tokio::fs::read_to_string(&path).await.unwrap();
        let _ = tokio::fs::remove_file(&path).await;
        unsafe {
            std::env::remove_var("GEMINI_OAUTH_CLIENT_ID");
            std::env::remove_var("GEMINI_OAUTH_CLIENT_SECRET");
        }
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(after, original, "local credential file must stay read-only");
        assert_eq!(usage_handle.await.unwrap(), 1);
        assert_eq!(refresh_handle.await.unwrap(), 1);
    }
}
