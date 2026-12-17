use std::path::PathBuf;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::{BoxFuture, QuotaProvider, format_error_chain, parse_timestamp};

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

pub struct CodexProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    auth_path: Option<String>,
    client: reqwest::Client,
}

impl CodexProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        auth_path: Option<String>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent("peek-panel/0.1")
            .build()
            .unwrap_or_default();
        Self {
            id,
            display_name,
            poll_interval_secs,
            auth_path,
            client,
        }
    }

    fn resolve_auth_path(&self) -> Option<PathBuf> {
        if let Some(custom) = &self.auth_path {
            return Some(PathBuf::from(custom));
        }
        let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
        Some(PathBuf::from(home).join(".codex").join("auth.json"))
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let Some(path) = self.resolve_auth_path() else {
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing);
        };
        let Ok(raw) = tokio::fs::read_to_string(&path).await else {
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing);
        };
        let json = match serde_json::from_str::<Value>(&raw) {
            Ok(json) => json,
            Err(err) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!("provider.codex.parse_failed", error = err.to_string())
                            .into_owned(),
                    ),
                );
            }
        };

        // 兼容不同版本 ~/.codex/auth.json 的字段结构
        let access_token = json
            .pointer("/tokens/access_token")
            .and_then(Value::as_str)
            .or_else(|| json.get("access_token").and_then(Value::as_str));

        let account_id = json
            .pointer("/tokens/account_id")
            .and_then(Value::as_str)
            .or_else(|| json.get("account_id").and_then(Value::as_str));

        let Some(token) = access_token else {
            // 若仅有 API Key，则回退展示本地配置提示
            if json
                .get("OPENAI_API_KEY")
                .and_then(Value::as_str)
                .is_some_and(|k| !k.is_empty())
            {
                return QuotaSnapshot {
                    provider_id: self.id.clone(),
                    display_name: self.display_name.clone(),
                    status: ProviderStatus::Ok,
                    primary: Some(QuotaWindow::from_used_percent(
                        "api-key",
                        crate::tr!("window.api_key_mode").into_owned(),
                        0.0,
                        None,
                        Some(crate::tr!("window.api_key_subtitle").into_owned()),
                    )),
                    windows: Vec::new(),
                    plan: None,
                    updated_at: chrono::Utc::now().timestamp(),
                };
            }
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing);
        };

        let mut req = self.client.get(CODEX_USAGE_URL).bearer_auth(token);
        if let Some(acc) = account_id {
            req = req.header("ChatGPT-Account-Id", acc);
        }

        let resp = match req.send().await {
            Ok(r) => r,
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

        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::RateLimited);
        }
        if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing);
        }
        if !resp.status().is_success() {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(format!("HTTP {}", resp.status().as_u16())),
            );
        }

        let body = match resp.json::<Value>().await {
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

        parse_codex_usage(&self.id, &self.display_name, &body)
    }
}

impl QuotaProvider for CodexProvider {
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

fn parse_codex_usage(id: &str, display_name: &str, body: &Value) -> QuotaSnapshot {
    let mut windows = Vec::new();

    if let Some(rl) = body.get("rate_limit") {
        if let Some(w) = parse_window(
            "5h",
            &crate::tr!("window.five_hour"),
            rl.get("primary_window"),
        ) {
            windows.push(w.with_window_minutes(Some(300)));
        }
        if let Some(w) = parse_window(
            "7d",
            &crate::tr!("window.seven_day"),
            rl.get("secondary_window"),
        ) {
            windows.push(w.with_window_minutes(Some(10_080)));
        }
    }

    if let Some(rl) = body.get("code_review_rate_limit")
        && let Some(w) = parse_window("review", "Code Review", rl.get("primary_window"))
    {
        windows.push(w);
    }

    let plan = body
        .get("plan_type")
        .and_then(Value::as_str)
        .and_then(format_plan_tag);

    let primary = windows.first().cloned();
    QuotaSnapshot {
        provider_id: id.to_string(),
        display_name: display_name.to_string(),
        status: ProviderStatus::Ok,
        primary,
        windows,
        plan,
        updated_at: chrono::Utc::now().timestamp(),
    }
}

fn parse_window(id: &str, label: &str, node: Option<&Value>) -> Option<QuotaWindow> {
    let obj = node?;
    let used = obj
        .get("used_percent")
        .and_then(Value::as_f64)
        .or_else(|| {
            obj.get("usedPercent")
                .and_then(Value::as_f64)
        })? as f32;

    let reset_at = obj
        .get("reset_at")
        .and_then(parse_timestamp)
        .or_else(|| {
            obj.get("reset_after_seconds")
                .and_then(Value::as_i64)
                .map(|secs| chrono::Utc::now().timestamp() + secs)
        });

    Some(QuotaWindow::from_used_percent(id, label, used, reset_at, None))
}
