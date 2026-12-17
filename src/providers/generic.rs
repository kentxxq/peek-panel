use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::command::{self, CommandError};
use crate::providers::{
    BoxFuture, QuotaProvider, format_error_chain, parse_timestamp, summarize_stderr,
};

/// 通用命令行脚本数据源（支持零代码接入自定义指标）
pub struct CommandProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    program: String,
    args: Vec<String>,
}

impl CommandProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        program: String,
        args: Vec<String>,
    ) -> Self {
        Self {
            id,
            display_name,
            poll_interval_secs,
            program,
            args,
        }
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let arg_refs: Vec<&str> = self.args.iter().map(String::as_str).collect();
        let output = match command::run_silent_command(
            &self.program,
            &arg_refs,
            Duration::from_secs(15),
        )
        .await
        {
            Ok(o) => o,
            Err(CommandError::Spawn(err)) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!("provider.command.spawn_failed", error = err).into_owned(),
                    ),
                );
            }
            Err(CommandError::Timeout) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!("provider.command.timeout").into_owned(),
                    ),
                );
            }
        };

        if !output.success() {
            let stderr_summary = summarize_stderr(&output.stderr);
            let reason = if stderr_summary.is_empty() {
                crate::tr!(
                    "provider.exit_code",
                    code = format!("{:?}", output.exit_code)
                )
                .into_owned()
            } else {
                crate::tr!(
                    "provider.exit_code_stderr",
                    code = format!("{:?}", output.exit_code),
                    stderr = stderr_summary
                )
                .into_owned()
            };
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(reason),
            );
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim();

        // 优先尝试完整 QuotaSnapshot JSON
        if let Ok(mut snap) = serde_json::from_str::<QuotaSnapshot>(trimmed) {
            snap.provider_id = self.id.clone();
            snap.updated_at = chrono::Utc::now().timestamp();
            return snap;
        }

        // 回退支持简版 JSON: { "used_percent": 42.5, "label": "...", "reset_at": ..., "subtitle": "..." }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(
                    crate::tr!("provider.command.invalid_json").into_owned(),
                ),
            );
        };

        let used = v
            .get("used_percent")
            .and_then(Value::as_f64)
            .unwrap_or(0.0) as f32;
        let label = v
            .get("label")
            .and_then(Value::as_str)
            .unwrap_or(&self.display_name)
            .to_string();
        let reset_at = v.get("reset_at").and_then(parse_timestamp);
        let subtitle = v
            .get("subtitle")
            .and_then(Value::as_str)
            .map(|s| s.to_string());
        let plan = v
            .get("plan")
            .or_else(|| v.get("plan_type"))
            .and_then(Value::as_str)
            .and_then(format_plan_tag);

        let win = QuotaWindow::from_used_percent("main", label, used, reset_at, subtitle);
        QuotaSnapshot {
            provider_id: self.id.clone(),
            display_name: self.display_name.clone(),
            status: ProviderStatus::Ok,
            primary: Some(win.clone()),
            windows: vec![win],
            plan,
            updated_at: chrono::Utc::now().timestamp(),
        }
    }
}

impl QuotaProvider for CommandProvider {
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

/// 通用 HTTP JSON 数据源
pub struct HttpProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    url: String,
    headers: HashMap<String, String>,
    used_percent_path: String,
    reset_at_path: Option<String>,
    client: reqwest::Client,
}

impl HttpProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        url: String,
        headers: HashMap<String, String>,
        used_percent_path: String,
        reset_at_path: Option<String>,
    ) -> Self {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_default();
        Self {
            id,
            display_name,
            poll_interval_secs,
            url,
            headers,
            used_percent_path,
            reset_at_path,
            client,
        }
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let mut req = self.client.get(&self.url);
        for (k, v) in &self.headers {
            req = req.header(k, v);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!(
                            "provider.http.failed",
                            error = format_error_chain(&err)
                        )
                        .into_owned(),
                    ),
                );
            }
        };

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

        let Some(used) = lookup_dot_path(&body, &self.used_percent_path).and_then(Value::as_f64)
        else {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(
                    crate::tr!(
                        "provider.http.field_missing",
                        path = self.used_percent_path.clone()
                    )
                    .into_owned(),
                ),
            );
        };

        let reset_at = self
            .reset_at_path
            .as_deref()
            .and_then(|p| lookup_dot_path(&body, p))
            .and_then(parse_timestamp);

        let win = QuotaWindow::from_used_percent("http", &self.display_name, used as f32, reset_at, None);
        QuotaSnapshot {
            provider_id: self.id.clone(),
            display_name: self.display_name.clone(),
            status: ProviderStatus::Ok,
            primary: Some(win.clone()),
            windows: vec![win],
            plan: None,
            updated_at: chrono::Utc::now().timestamp(),
        }
    }
}

impl QuotaProvider for HttpProvider {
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

fn lookup_dot_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for seg in path.split('.') {
        if seg.is_empty() {
            continue;
        }
        cur = cur.get(seg)?;
    }
    Some(cur)
}
