pub mod agy;
pub mod codex;
pub(crate) mod command;
pub mod generic;
pub mod opencode;

use std::future::Future;
use std::pin::Pin;

use crate::core::config::ProviderConfig;
use crate::core::model::QuotaSnapshot;

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 数据源统一接口（便于扩展新来源）
pub trait QuotaProvider: Send + Sync {
    fn id(&self) -> &str;
    fn display_name(&self) -> &str;
    fn poll_interval_secs(&self) -> u64;
    fn fetch(&self) -> BoxFuture<'_, QuotaSnapshot>;
}

/// 根据配置构建已启用的数据源实例
pub fn build_providers(configs: &[ProviderConfig]) -> Vec<Box<dyn QuotaProvider>> {
    let mut out: Vec<Box<dyn QuotaProvider>> = Vec::new();
    for cfg in configs {
        if !cfg.enabled() {
            continue;
        }
        match cfg {
            ProviderConfig::Codex {
                id,
                display_name,
                poll_interval_secs,
                auth_path,
                ..
            } => out.push(Box::new(codex::CodexProvider::new(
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
            } => out.push(Box::new(agy::AgyProvider::new(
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
            } => out.push(Box::new(opencode::OpenCodeProvider::new(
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
            } => out.push(Box::new(generic::CommandProvider::new(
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
            } => out.push(Box::new(generic::HttpProvider::new(
                id.clone(),
                display_name.clone(),
                *poll_interval_secs,
                url.clone(),
                headers.clone(),
                used_percent_path.clone(),
                reset_at_path.clone(),
            ))),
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

fn redact_sensitive_text(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut redact_next = false;
    for token in text.split_whitespace() {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        if token.eq_ignore_ascii_case("bearer") {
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
                || lower_key.ends_with("key")
            {
                out.push(format!("{key}=[REDACTED]"));
                continue;
            }
        }
        if token.to_ascii_lowercase().starts_with("sk-") && token.len() > 10 {
            out.push("[REDACTED]".to_string());
            continue;
        }
        out.push(token.to_string());
    }
    out.join(" ")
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
    if let Some(s) = value.as_str()
        && let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s)
    {
        return Some(dt.timestamp());
    }
    None
}
