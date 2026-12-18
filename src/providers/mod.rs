pub mod agy;
pub mod claude_code;
pub mod codex;
pub(crate) mod command;
pub(crate) mod common;
pub mod commandgo;
pub mod copilot;
pub mod gemini;
pub mod generic;
pub mod glm;
pub mod kimi;
pub mod minimax;
pub mod opencode;
pub mod openkodo;

use std::future::Future;
use std::pin::Pin;

use crate::core::config::ProviderConfig;
use crate::core::model::{QuotaSnapshot, QuotaWindow};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 数据源统一接口（便于扩展新来源）
pub trait QuotaProvider: Send + Sync {
    fn id(&self) -> &str;
    fn display_name(&self) -> &str;
    fn poll_interval_secs(&self) -> u64;
    fn fetch(&self) -> BoxFuture<'_, QuotaSnapshot>;
}

/// 根据单个配置构建数据源实例（忽略 enabled 标记，供设置页测试连接复用）
pub fn build_provider(cfg: &ProviderConfig) -> Option<Box<dyn QuotaProvider>> {
    match cfg {
        ProviderConfig::Codex {
            id,
            display_name,
            poll_interval_secs,
            auth_path,
            ..
        } => Some(Box::new(codex::CodexProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            auth_path.clone(),
        ))),
        ProviderConfig::Agy {
            id,
            display_name,
            poll_interval_secs,
            binary,
            show_claude_pool,
            ..
        } => Some(Box::new(agy::AgyProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            binary.clone(),
            *show_claude_pool,
        ))),
        ProviderConfig::OpenCode {
            id,
            display_name,
            poll_interval_secs,
            db_path,
            daily_budget_usd,
            daily_token_budget,
            ..
        } => Some(Box::new(opencode::OpenCodeProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            db_path.clone(),
            *daily_budget_usd,
            *daily_token_budget,
        ))),
        ProviderConfig::Command {
            id,
            display_name,
            poll_interval_secs,
            program,
            args,
            ..
        } => Some(Box::new(generic::CommandProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            program.clone(),
            args.clone(),
        ))),
        ProviderConfig::Http {
            id,
            display_name,
            poll_interval_secs,
            url,
            headers,
            used_percent_path,
            reset_at_path,
            ..
        } => Some(Box::new(generic::HttpProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            url.clone(),
            headers.clone(),
            used_percent_path.clone(),
            reset_at_path.clone(),
        ))),
        ProviderConfig::Glm {
            id,
            display_name,
            poll_interval_secs,
            region,
            api_key,
            base_url,
            ..
        } => Some(Box::new(glm::GlmProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            *region,
            api_key.clone(),
            base_url.clone(),
        ))),
        ProviderConfig::Kimi {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            base_url,
            ..
        } => Some(Box::new(kimi::KimiProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
            base_url.clone(),
        ))),
        ProviderConfig::Minimax {
            id,
            display_name,
            poll_interval_secs,
            region,
            api_key,
            base_url,
            ..
        } => Some(Box::new(minimax::MinimaxProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            *region,
            api_key.clone(),
            base_url.clone(),
        ))),
        ProviderConfig::OpenKodo {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            base_url,
            ..
        } => Some(Box::new(openkodo::OpenKodoProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
            base_url.clone(),
        ))),
        ProviderConfig::CommandGo {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            base_url,
            ..
        } => Some(Box::new(commandgo::CommandGoProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
            base_url.clone(),
        ))),
        ProviderConfig::ClaudeCode {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            ..
        } => Some(Box::new(claude_code::ClaudeCodeProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
        ))),
        ProviderConfig::Copilot {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            ..
        } => Some(Box::new(copilot::CopilotProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
        ))),
        ProviderConfig::Gemini {
            id,
            display_name,
            poll_interval_secs,
            api_key,
            ..
        } => Some(Box::new(gemini::GeminiProvider::new(
            id.clone(),
            display_name.clone(),
            *poll_interval_secs,
            api_key.clone(),
        ))),
    }
}

/// 根据配置构建已启用的数据源实例
pub fn build_providers(configs: &[ProviderConfig]) -> Vec<Box<dyn QuotaProvider>> {
    let mut out: Vec<Box<dyn QuotaProvider>> = Vec::new();
    for cfg in configs {
        if !cfg.enabled() {
            continue;
        }
        if let Some(provider) = build_provider(cfg) {
            out.push(provider);
        }
    }
    out
}

/// 展开错误及其 source 链为单行可读文本，便于日志定位 DNS/连接/TLS/代理/超时等底层原因
pub(crate) fn format_error_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![err.to_string()];
    let mut source = err.source();
    while let Some(cause) = source {
        let text = cause.to_string();
        if !text.is_empty() && !parts.iter().any(|part| part == &text) {
            parts.push(text);
        }
        source = cause.source();
    }
    parts.join(" <- ")
}

/// 将 stderr 压缩为单行摘要（折叠空白、截断并做基础凭据脱敏），用于错误文本与日志
pub(crate) fn summarize_stderr(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let redacted = redact_sensitive_text(&collapsed);
    let mut out: String = redacted.chars().take(200).collect();
    if redacted.chars().count() > 200 {
        out.push_str("...");
    }
    out
}

/// 解析明文或 `$ENV_VAR` / `${ENV_VAR}` 环境变量占位后的凭据；空值或变量缺失返回 None
pub fn resolve_secret_value(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let env_name = if let Some(inner) = trimmed.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
        Some(inner.trim())
    } else if let Some(rest) = trimmed.strip_prefix('$') {
        Some(rest.trim())
    } else {
        None
    };
    if let Some(name) = env_name {
        let valid = !name.is_empty()
            && name
                .chars()
                .enumerate()
                .all(|(i, c)| c == '_' || c.is_ascii_alphanumeric() && (i > 0 || !c.is_ascii_digit()))
            && !name.chars().next().is_some_and(|c| c.is_ascii_digit());
        if valid {
            return std::env::var(name)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty());
        }
    }
    Some(trimmed.to_string())
}

const SENSITIVE_TOKEN_PREFIXES: &[&str] = &[
    "sk-",
    "sk-ant-",
    "ok_live_",
    "user_",
    "gho_",
    "ghu_",
    "ghp_",
    "github_pat_",
    "ghs_",
    "ghr_",
    "ghc_",
];

/// 对错误文本与日志中的常见凭据形态做脱敏（Bearer 头、key=value、已知 Token 前缀）
pub fn redact_sensitive_text(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut redact_next = false;
    for token in text.split_whitespace() {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        let trimmed = token.trim_matches(|c: char| {
            matches!(c, '"' | '\'' | ',' | ';' | '(' | ')' | '[' | ']' | '{' | '}')
        });
        if trimmed.eq_ignore_ascii_case("bearer")
            || trimmed
                .strip_suffix(':')
                .is_some_and(|s| s.eq_ignore_ascii_case("bearer"))
        {
            out.push(token.to_string());
            redact_next = true;
            continue;
        }
        if let Some((key, _value)) = token.split_once('=') {
            let lower_key = key.to_ascii_lowercase();
            if lower_key.contains("token")
                || lower_key.contains("secret")
                || lower_key.contains("password")
                || lower_key.contains("authorization")
                || lower_key.contains("api_key")
                || lower_key.contains("apikey")
                || lower_key.contains("credential")
                || lower_key.ends_with("key")
            {
                out.push(format!("{key}=[REDACTED]"));
                continue;
            }
        }
        let lower = trimmed.to_ascii_lowercase();
        if SENSITIVE_TOKEN_PREFIXES.iter().any(|prefix| {
            lower.starts_with(prefix) && trimmed.len() > prefix.len() + 2
        }) {
            out.push("[REDACTED]".to_string());
            continue;
        }
        out.push(token.to_string());
    }
    out.join(" ")
}

fn window_order_rank(window: &QuotaWindow) -> u8 {
    match window.window_minutes {
        Some(300) => return 0,
        Some(10_080) => return 1,
        Some(43_200) => return 2,
        _ => {}
    }
    let id = window.id.to_ascii_lowercase();
    let label = window.label.to_ascii_lowercase();
    let contains_any = |text: &str, needles: &[&str]| needles.iter().any(|n| text.contains(n));
    if contains_any(&id, &["5h", "five_hour", "five-hour", "hour", "rolling"])
        || contains_any(&label, &["5h", "5小时", "hour", "5-hour"])
    {
        0
    } else if contains_any(&id, &["7d", "week", "seven_day", "seven-day"])
        || contains_any(&label, &["7d", "week", "seven_day", "7天", "周"])
    {
        1
    } else if contains_any(&id, &["month", "30d", "monthly"])
        || contains_any(&label, &["month", "30天", "月"])
    {
        2
    } else {
        3
    }
}

/// 统一窗口展示顺序：小时（5h）→ 周 → 月，其余类型保持原有相对顺序
pub fn sort_quota_windows(windows: &mut Vec<QuotaWindow>) {
    windows.sort_by_key(window_order_rank);
}

/// 解析常见 ISO8601 或 Unix 时间戳字段
pub(crate) fn parse_timestamp(value: &serde_json::Value) -> Option<i64> {
    if let Some(ts) = value.as_i64() {
        // 毫秒时间戳归一化为秒
        return Some(if ts > 10_000_000_000 { ts / 1000 } else { ts });
    }
    if let Some(ts) = value.as_f64() {
        let secs = if ts > 10_000_000_000.0 {
            ts / 1000.0
        } else {
            ts
        };
        return Some(secs as i64);
    }
    if let Some(raw) = value.as_str() {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Ok(secs) = s.parse::<i64>() {
            return Some(if secs > 10_000_000_000 { secs / 1000 } else { secs });
        }
        if let Ok(secs) = s.parse::<f64>() {
            let normalized = if secs > 10_000_000_000.0 {
                secs / 1000.0
            } else {
                secs
            };
            return Some(normalized as i64);
        }
        if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
            return Some(dt.timestamp());
        }
        for fmt in [
            "%Y-%m-%dT%H:%M:%S%.f%:z",
            "%Y-%m-%d %H:%M:%S%.f%:z",
            "%Y-%m-%dT%H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S%.f",
            "%Y-%m-%d %H:%M:%S",
        ] {
            if let Ok(dt) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
                return Some(dt.and_utc().timestamp());
            }
        }
        if let Ok(date) = chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d")
            && let Some(dt) = date.and_hms_opt(0, 0, 0)
        {
            return Some(dt.and_utc().timestamp());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::{ProviderStatus, QuotaWindow};

    #[test]
    fn resolve_secret_value_expands_env_placeholders() {
        let name = "PEEK_PANEL_TEST_SECRET_TOKEN";
        unsafe {
            std::env::set_var(name, "fake_key");
        }
        assert_eq!(
            resolve_secret_value("$PEEK_PANEL_TEST_SECRET_TOKEN").as_deref(),
            Some("fake_key")
        );
        assert_eq!(
            resolve_secret_value("${PEEK_PANEL_TEST_SECRET_TOKEN}").as_deref(),
            Some("fake_key")
        );
        assert_eq!(
            resolve_secret_value("  literal_key  ").as_deref(),
            Some("literal_key")
        );
        assert_eq!(resolve_secret_value(""), None);
        assert_eq!(resolve_secret_value("   "), None);
        assert_eq!(resolve_secret_value("$PEEK_PANEL_TEST_UNSET_TOKEN_XYZ"), None);
        unsafe {
            std::env::remove_var(name);
        }
    }

    #[test]
    fn redact_covers_known_token_prefixes_and_bearer() {
        let samples = [
            "sk-1234567890",
            "sk-ant-1234567890",
            "ok_live_1234567890",
            "user_1234567890",
            "gho_1234567890",
            "ghu_1234567890",
            "ghp_1234567890",
            "github_pat_1234567890",
        ];
        for sample in samples {
            let redacted = redact_sensitive_text(&format!("failed {sample} request"));
            assert!(!redacted.contains(sample), "not redacted: {sample}");
            assert!(redacted.contains("[REDACTED]"));
        }
        let bearer = redact_sensitive_text("Authorization: Bearer fake_secret_value");
        assert!(!bearer.contains("fake_secret_value"));
        let kv = redact_sensitive_text("api_key=fake_secret_value");
        assert!(!kv.contains("fake_secret_value"));
        assert_eq!(redact_sensitive_text("normal text"), "normal text");
    }

    #[test]
    fn sorts_windows_as_hour_week_month_stably() {
        let mut windows = vec![
            QuotaWindow::from_used_percent("monthly", "Monthly", 10.0, None, None),
            QuotaWindow::from_used_percent("gemini-pro", "Pro", 20.0, None, None),
            QuotaWindow::from_used_percent("7d", "7d", 30.0, None, None),
            QuotaWindow::from_used_percent("5h", "5h", 40.0, None, None),
        ];
        sort_quota_windows(&mut windows);
        let ids: Vec<_> = windows.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["5h", "7d", "monthly", "gemini-pro"]);

        let mut legacy = vec![
            QuotaWindow::from_used_percent("week", "Weekly", 1.0, None, None),
            QuotaWindow::from_used_percent("rolling", "5h", 2.0, None, None),
            QuotaWindow::from_used_percent("month", "Monthly", 3.0, None, None),
        ];
        sort_quota_windows(&mut legacy);
        let ids: Vec<_> = legacy.iter().map(|w| w.id.as_str()).collect();
        assert_eq!(ids, vec!["rolling", "week", "month"]);
    }

    #[test]
    fn parses_iso_and_numeric_timestamps() {
        assert_eq!(
            parse_timestamp(&serde_json::json!(1_700_000_000_i64)),
            Some(1_700_000_000)
        );
        assert_eq!(
            parse_timestamp(&serde_json::json!(1_700_000_000_000_i64)),
            Some(1_700_000_000)
        );
        assert_eq!(
            parse_timestamp(&serde_json::json!("1700000000000")),
            Some(1_700_000_000)
        );
        assert_eq!(
            parse_timestamp(&serde_json::json!("__unused__")),
            None
        );
        assert!(parse_timestamp(&serde_json::json!("2026-12-18T20:00:00Z")).is_some());
        assert!(parse_timestamp(&serde_json::json!("2026-12-18")).is_some());
    }

    #[tokio::test]
    async fn new_providers_report_auth_missing_without_credentials() {
        use crate::core::config::{ProviderConfig, ProviderRegion};

        let configs = vec![
            ProviderConfig::Glm {
                id: "glm".to_string(),
                display_name: "GLM".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                region: ProviderRegion::Cn,
                api_key: "$PEEK_PANEL_MISSING_GLM".to_string(),
                base_url: None,
            },
            ProviderConfig::Kimi {
                id: "kimi".to_string(),
                display_name: "Kimi".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                api_key: "$PEEK_PANEL_MISSING_KIMI".to_string(),
                base_url: None,
            },
            ProviderConfig::Minimax {
                id: "minimax".to_string(),
                display_name: "MiniMax".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                region: ProviderRegion::Cn,
                api_key: "$PEEK_PANEL_MISSING_MINIMAX".to_string(),
                base_url: None,
            },
            ProviderConfig::OpenKodo {
                id: "openkodo".to_string(),
                display_name: "OpenKodo".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                api_key: "$PEEK_PANEL_MISSING_OPENKODO".to_string(),
                base_url: None,
            },
            ProviderConfig::CommandGo {
                id: "commandgo".to_string(),
                display_name: "Command Code".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                api_key: Some("$PEEK_PANEL_MISSING_COMMANDGO".to_string()),
                base_url: None,
            },
            ProviderConfig::ClaudeCode {
                id: "claude_code".to_string(),
                display_name: "Claude Code".to_string(),
                enabled: true,
                poll_interval_secs: 600,
                api_key: Some("$PEEK_PANEL_MISSING_CLAUDE".to_string()),
            },
            ProviderConfig::Copilot {
                id: "copilot".to_string(),
                display_name: "GitHub Copilot".to_string(),
                enabled: true,
                poll_interval_secs: 300,
                api_key: Some("$PEEK_PANEL_MISSING_COPILOT".to_string()),
            },
            ProviderConfig::Gemini {
                id: "gemini".to_string(),
                display_name: "Gemini CLI".to_string(),
                enabled: true,
                poll_interval_secs: 300,
                api_key: Some("$PEEK_PANEL_MISSING_GEMINI".to_string()),
            },
        ];
        for config in configs {
            let provider = build_provider(&config).expect("provider built");
            let snapshot = provider.fetch().await;
            assert_eq!(
                snapshot.status,
                ProviderStatus::AuthMissing,
                "provider {}",
                config.id()
            );
        }
    }
}
