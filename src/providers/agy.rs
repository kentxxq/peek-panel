use std::time::Duration;

use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::command::{self, CommandError};
use crate::providers::{BoxFuture, QuotaProvider, parse_timestamp, summarize_stderr};

pub struct AgyProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    binary: String,
    show_claude_pool: bool,
}

impl AgyProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        binary: Option<String>,
        show_claude_pool: bool,
    ) -> Self {
        Self {
            id,
            display_name,
            poll_interval_secs,
            binary: binary.unwrap_or_else(|| "agy".to_string()),
            show_claude_pool,
        }
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let output = match command::run_silent_command(
            &self.binary,
            &["usage", "--json"],
            Duration::from_secs(20),
        )
        .await
        {
            Ok(out) => out,
            Err(CommandError::Timeout) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(crate::tr!("provider.agy.timeout").into_owned()),
                );
            }
            Err(CommandError::Spawn(err)) => {
                return QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!("provider.agy.spawn_failed", error = err).into_owned(),
                    ),
                );
            }
        };

        if !output.success() {
            let stderr_lower = String::from_utf8_lossy(&output.stderr).to_lowercase();
            let status = if stderr_lower.contains("login") || stderr_lower.contains("auth") {
                ProviderStatus::AuthMissing
            } else {
                let stderr_summary = summarize_stderr(&output.stderr);
                ProviderStatus::Error(if stderr_summary.is_empty() {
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
                })
            };
            return QuotaSnapshot::error(&self.id, &self.display_name, status);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let Ok(json) = serde_json::from_str::<Value>(stdout.trim()) else {
            return QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(crate::tr!("provider.agy.non_json").into_owned()),
            );
        };

        parse_agy_usage(&self.id, &self.display_name, &json, self.show_claude_pool)
    }
}

impl QuotaProvider for AgyProvider {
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

fn parse_agy_usage(
    id: &str,
    display_name: &str,
    json: &Value,
    show_claude_pool: bool,
) -> QuotaSnapshot {
    let mut windows = Vec::new();
    let mut used_standard_groups = false;

    // 优先解析官方 agy usage --json 标准路径：command.data.groups[].buckets[]
    if let Some(groups) = json.pointer("/command/data/groups").and_then(Value::as_array) {
        used_standard_groups = !groups.is_empty();
        for group in groups {
            let raw_group_name = group.get("name").and_then(Value::as_str).unwrap_or("");
            if !show_claude_pool && is_claude_pool_text(raw_group_name) {
                continue;
            }
            let group_name = if raw_group_name.is_empty() {
                "Model".to_string()
            } else {
                short_group_name(raw_group_name)
            };

            if let Some(buckets) = group.get("buckets").and_then(Value::as_array) {
                for (idx, bucket) in buckets.iter().enumerate() {
                    if let Some(mut w) = parse_bucket(idx, bucket) {
                        let raw_win = bucket.get("window").and_then(Value::as_str);
                        let win_tag = raw_win
                            .map(short_window_tag)
                            .unwrap_or_else(|| w.label.clone());
                        if w.window_minutes.is_none() {
                            w.window_minutes = raw_win
                                .and_then(infer_window_minutes)
                                .or_else(|| infer_window_minutes(&w.label));
                        }
                        w.label = format!("{group_name} · {win_tag}");
                        windows.push(w);
                    }
                }
            }
        }
    }

    // 兼容其他扁平格式（models / quotas / buckets）
    if !used_standard_groups && windows.is_empty() {
        let list = json
            .as_array()
            .or_else(|| json.get("models").and_then(Value::as_array))
            .or_else(|| json.get("quotas").and_then(Value::as_array))
            .or_else(|| json.get("buckets").and_then(Value::as_array));

        if let Some(items) = list {
            for (idx, item) in items.iter().enumerate() {
                if let Some(mut w) = parse_bucket(idx, item) {
                    if !show_claude_pool
                        && (is_claude_pool_text(&w.id) || is_claude_pool_text(&w.label))
                    {
                        continue;
                    }
                    if w.window_minutes.is_none() {
                        let raw_win = item.get("window").and_then(Value::as_str);
                        w.window_minutes = raw_win
                            .and_then(infer_window_minutes)
                            .or_else(|| infer_window_minutes(&w.id))
                            .or_else(|| infer_window_minutes(&w.label));
                    }
                    windows.push(w);
                }
            }
        }
    }

    // 选取已用比例最高（最紧张）的桶作为主显示指标；全部过滤时保持 None
    let primary = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        .cloned();

    let plan = ["plan", "plan_type", "tier", "subscription_tier"]
        .iter()
        .find_map(|key| {
            json.pointer(&format!("/command/data/{key}"))
                .or_else(|| json.get(*key))
                .and_then(Value::as_str)
                .and_then(format_plan_tag)
        });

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

fn is_claude_pool_text(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    lower.contains("claude") || lower.contains("gpt")
}

fn infer_window_minutes(raw: &str) -> Option<u32> {
    let lower = raw.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "5h" | "five_hour") || lower.contains("5h") {
        Some(300)
    } else if matches!(lower.as_str(), "weekly" | "7d") || lower.contains("7d") {
        Some(10_080)
    } else {
        None
    }
}

fn short_group_name(raw: &str) -> String {
    let lower = raw.to_lowercase();
    if lower.contains("gemini") {
        "Gemini".to_string()
    } else if lower.contains("claude") || lower.contains("gpt") {
        "Claude/GPT".to_string()
    } else {
        raw.chars().take(14).collect()
    }
}

fn short_window_tag(raw: &str) -> String {
    match raw.to_lowercase().as_str() {
        "weekly" | "7d" => "7d".to_string(),
        "5h" | "five_hour" => "5h".to_string(),
        other => other.to_string(),
    }
}

fn parse_bucket(idx: usize, item: &Value) -> Option<QuotaWindow> {
    let obj = item.as_object()?;
    let bucket_id = obj
        .get("id")
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| format!("bucket-{idx}"));

    let label = obj
        .get("label")
        .or_else(|| obj.get("display_name"))
        .or_else(|| obj.get("displayName"))
        .or_else(|| obj.get("model"))
        .or_else(|| obj.get("name"))
        .and_then(Value::as_str)
        .map(|s| s.to_string())
        .unwrap_or_else(|| bucket_id.clone());

    let reset_at = obj
        .get("reset_time")
        .or_else(|| obj.get("resetTime"))
        .or_else(|| obj.get("reset_at"))
        .and_then(parse_timestamp);

    if let Some(rem) = obj
        .get("remaining_fraction")
        .or_else(|| obj.get("remainingFraction"))
        .and_then(Value::as_f64)
    {
        return Some(QuotaWindow::from_remaining_fraction(
            bucket_id,
            label,
            rem as f32,
            reset_at,
            None,
        ));
    }

    if let Some(used_pct) = obj
        .get("used_percent")
        .or_else(|| obj.get("usedPercent"))
        .and_then(Value::as_f64)
    {
        return Some(QuotaWindow::from_used_percent(
            bucket_id,
            label,
            used_pct as f32,
            reset_at,
            None,
        ));
    }

    if let Some(rem_pct) = obj
        .get("remaining_percent")
        .or_else(|| obj.get("remainingPercent"))
        .and_then(Value::as_f64)
    {
        return Some(QuotaWindow::from_remaining_fraction(
            bucket_id,
            label,
            (rem_pct / 100.0) as f32,
            reset_at,
            None,
        ));
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_remaining_fraction_as_used_percent_without_remaining_subtitle() {
        let reset_at = 1_900_000_000_i64;
        let body = json!({
            "command": {
                "data": {
                    "groups": [{
                        "name": "Gemini",
                        "buckets": [{
                            "id": "gemini-pro",
                            "window": "5h",
                            "remainingFraction": 0.7,
                            "resetTime": reset_at
                        }]
                    }]
                }
            }
        });

        let snap = parse_agy_usage("agy", "Antigravity", &body, true);
        assert_eq!(snap.status, ProviderStatus::Ok);
        assert_eq!(snap.windows.len(), 1);
        let win = &snap.windows[0];
        assert_eq!(win.label, "Gemini · 5h");
        assert_eq!(win.window_minutes, Some(300));
        assert!((win.used_percent - 30.0).abs() < 0.01);
        assert!((win.remaining_percent - 70.0).abs() < 0.01);
        assert_eq!(win.subtitle, None);
        assert_eq!(win.reset_at, Some(reset_at));
        let primary = snap.primary.as_ref().expect("primary window");
        assert!((primary.used_percent - 30.0).abs() < 0.01);
    }

    #[test]
    fn filters_claude_pool_and_preserves_group_order() {
        let body = json!({
            "command": {
                "data": {
                    "groups": [
                        {
                            "name": "Gemini",
                            "buckets": [
                                {"id": "gemini-5h", "window": "5h", "remainingFraction": 0.8},
                                {"id": "gemini-7d", "window": "weekly", "remainingFraction": 0.9}
                            ]
                        },
                        {
                            "name": "Claude/GPT",
                            "buckets": [
                                {"id": "claude-5h", "window": "5h", "remainingFraction": 0.4},
                                {"id": "gpt-7d", "window": "weekly", "remainingFraction": 0.5}
                            ]
                        }
                    ]
                }
            }
        });

        let filtered = parse_agy_usage("agy", "Antigravity", &body, false);
        let labels: Vec<_> = filtered.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(labels, vec!["Gemini · 5h", "Gemini · 7d"]);
        assert!(filtered.windows.iter().all(|w| w.subtitle.is_none()));

        let all = parse_agy_usage("agy", "Antigravity", &body, true);
        let labels: Vec<_> = all.windows.iter().map(|w| w.label.as_str()).collect();
        assert_eq!(
            labels,
            vec!["Gemini · 5h", "Gemini · 7d", "Claude/GPT · 5h", "Claude/GPT · 7d"]
        );
        assert!(all.windows.iter().all(|w| w.subtitle.is_none()));
    }
}
