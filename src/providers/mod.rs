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
