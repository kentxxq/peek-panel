use std::time::Duration;

use reqwest::StatusCode;
use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow};
use crate::providers::{QuotaProvider, format_http_error, parse_timestamp, sort_quota_windows};

pub(crate) const DEFAULT_USER_AGENT: &str = concat!("peek-panel/", env!("CARGO_PKG_VERSION"));

pub(crate) fn build_client() -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(DEFAULT_USER_AGENT)
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

/// 统一 HTTP 状态分类：401/403 -> AuthMissing，429 -> RateLimited，其他非 2xx -> Error
pub(crate) fn classify_status(status: StatusCode) -> Result<(), ProviderStatus> {
    if status.is_success() {
        Ok(())
    } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        Err(ProviderStatus::AuthMissing)
    } else if status == StatusCode::TOO_MANY_REQUESTS {
        Err(ProviderStatus::RateLimited)
    } else {
        Err(ProviderStatus::Error(format!("HTTP {}", status.as_u16())))
    }
}

pub(crate) fn error_snapshot(provider: &dyn QuotaProvider, status: ProviderStatus) -> QuotaSnapshot {
    QuotaSnapshot::error(provider.id(), provider.display_name(), status)
}

pub(crate) fn bearer_get(client: &reqwest::Client, url: &str, token: &str) -> reqwest::RequestBuilder {
    client.get(url).bearer_auth(token).header("Accept", "application/json")
}

pub(crate) fn request_error(err: reqwest::Error) -> String {
    crate::tr!("provider.request_failed", error = format_http_error(err)).into_owned()
}

pub(crate) async fn decode_json(response: reqwest::Response) -> Result<Value, String> {
    response.json().await.map_err(|err| {
        crate::tr!("provider.response_json_failed", error = format_http_error(err)).into_owned()
    })
}

pub(crate) async fn request_json(
    response: Result<reqwest::Response, String>,
) -> Result<Value, ProviderStatus> {
    let response = response.map_err(ProviderStatus::Error)?;
    classify_status(response.status())?;
    decode_json(response).await.map_err(ProviderStatus::Error)
}

pub(crate) async fn fetch_usage(
    provider: &dyn QuotaProvider,
    request: reqwest::RequestBuilder,
    parse: fn(&str, &str, &Value) -> QuotaSnapshot,
) -> QuotaSnapshot {
    let response = request.send().await.map_err(request_error);
    match request_json(response).await {
        Ok(body) => parse(provider.id(), provider.display_name(), &body),
        Err(status) => error_snapshot(provider, status),
    }
}

pub(crate) fn no_quota_data_status() -> ProviderStatus {
    ProviderStatus::Error(crate::tr!("provider.no_quota_data").into_owned())
}

pub(crate) fn finalize_snapshot(
    id: &str,
    display_name: &str,
    mut windows: Vec<QuotaWindow>,
    plan: Option<String>,
) -> QuotaSnapshot {
    if windows.is_empty() {
        return QuotaSnapshot::error(id, display_name, no_quota_data_status());
    }
    sort_quota_windows(&mut windows);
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

/// 将数字、数字字符串或带 `%` 的字符串解析为 f64
pub(crate) fn value_as_f64(value: &Value) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    if let Some(s) = value.as_str() {
        let trimmed = s.trim().trim_end_matches('%').trim().replace(',', "");
        if let Ok(n) = trimmed.parse::<f64>() {
            return Some(n);
        }
    }
    None
}

pub(crate) fn get_first_f64(obj: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(value_as_f64))
}

pub(crate) fn get_first_str<'a>(obj: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

pub(crate) fn get_first_timestamp(obj: &Value, keys: &[&str]) -> Option<i64> {
    keys.iter()
        .find_map(|key| obj.get(*key).and_then(parse_timestamp))
}

/// 从常见字段形态提取已用百分比（0..=100）：直接百分比、剩余百分比、remainingFraction、计数比例
pub(crate) fn extract_used_percent(obj: &Value) -> Option<f32> {
    if let Some(v) = get_first_f64(
        obj,
        &[
            "used_percent",
            "usedPercent",
            "used_percentage",
            "usedPercentage",
            "usage_percent",
            "usagePercent",
            "used_pct",
            "usedPct",
            "percentage",
            "percent",
        ],
    ) {
        return Some(v.clamp(0.0, 100.0) as f32);
    }
    if let Some(v) = get_first_f64(
        obj,
        &[
            "remaining_percent",
            "remainingPercent",
            "remaining_percentage",
            "remainingPercentage",
            "percent_remaining",
            "percentRemaining",
        ],
    ) {
        return Some((100.0 - v).clamp(0.0, 100.0) as f32);
    }
    if let Some(v) = get_first_f64(obj, &["remainingFraction", "remaining_fraction"]) {
        let fraction = if v > 1.0 { v / 100.0 } else { v };
        return Some(((1.0 - fraction) * 100.0).clamp(0.0, 100.0) as f32);
    }
    if let Some(v) = get_first_f64(
        obj,
        &["used_ratio", "usedRatio", "used_fraction", "usedFraction"],
    ) {
        let fraction = if v > 1.0 { v / 100.0 } else { v };
        return Some((fraction * 100.0).clamp(0.0, 100.0) as f32);
    }
    let used = get_first_f64(
        obj,
        &[
            "used",
            "used_count",
            "usedCount",
            "currentValue",
            "current_value",
            "current_interval_used_count",
            "current_weekly_used_count",
        ],
    );
    let total = get_first_f64(
        obj,
        &[
            "limit",
            "total",
            "total_count",
            "totalCount",
            "cap",
            "quota",
            "usage",
            "current_interval_total_count",
            "current_weekly_total_count",
        ],
    );
    let remaining = get_first_f64(
        obj,
        &[
            "remaining",
            "remaining_count",
            "remainingCount",
            "left",
            "current_interval_remaining_count",
            "current_interval_remains_count",
        ],
    );
    percent_from_counts(used, total, remaining)
}

pub(crate) fn percent_from_counts(
    used: Option<f64>,
    total: Option<f64>,
    remaining: Option<f64>,
) -> Option<f32> {
    if let Some(total) = total
        && total > 0.0
    {
        if let Some(used) = used {
            return Some((used / total * 100.0).clamp(0.0, 100.0) as f32);
        }
        if let Some(remaining) = remaining {
            return Some(((total - remaining) / total * 100.0).clamp(0.0, 100.0) as f32);
        }
    }
    if let (Some(used), Some(remaining)) = (used, remaining) {
        let sum = used + remaining;
        if sum > 0.0 {
            return Some((used / sum * 100.0).clamp(0.0, 100.0) as f32);
        }
    }
    None
}

#[cfg(test)]
pub(crate) async fn spawn_mock_server(
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: &'static str,
) -> (String, tokio::task::JoinHandle<usize>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock server");
    let addr = listener.local_addr().expect("local addr");
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept connection");
        let mut buf = [0u8; 4096];
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            socket.read(&mut buf),
        )
        .await;
        let reason = StatusCode::from_u16(status)
            .ok()
            .and_then(|s| s.canonical_reason())
            .unwrap_or("Mock");
        let mut response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (key, value) in headers {
            response.push_str(&format!("{key}: {value}\r\n"));
        }
        response.push_str("\r\n");
        response.push_str(body);
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
        1usize
    });
    (format!("http://{addr}"), handle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_auth_rate_limit_and_generic_http_errors() {
        assert!(classify_status(StatusCode::OK).is_ok());
        assert_eq!(
            classify_status(StatusCode::UNAUTHORIZED),
            Err(ProviderStatus::AuthMissing)
        );
        assert_eq!(
            classify_status(StatusCode::FORBIDDEN),
            Err(ProviderStatus::AuthMissing)
        );
        assert_eq!(
            classify_status(StatusCode::TOO_MANY_REQUESTS),
            Err(ProviderStatus::RateLimited)
        );
        assert!(matches!(
            classify_status(StatusCode::INTERNAL_SERVER_ERROR),
            Err(ProviderStatus::Error(_))
        ));
    }
}

