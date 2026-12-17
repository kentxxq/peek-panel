use std::path::PathBuf;
use std::time::Duration;

use chrono::{Local, TimeZone};
use reqwest::{Client, StatusCode};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;

use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow, format_plan_tag};
use crate::providers::command::{self, CommandError};
use crate::providers::{
    BoxFuture, QuotaProvider, format_error_chain, parse_timestamp, summarize_stderr,
};

const DEFAULT_ORIGIN: &str = "https://opencode.ai";

pub struct OpenCodeProvider {
    id: String,
    display_name: String,
    poll_interval_secs: u64,
    db_path: Option<String>,
    daily_budget_usd: f64,
    daily_token_budget: u64,
    client: Client,
}

#[derive(Clone, Debug)]
struct OpenCodeCredential {
    token: String,
    org_id: Option<String>,
    origin: String,
    expires_ms: Option<i64>,
}

#[allow(clippy::large_enum_variant)]
enum GoFetchResult {
    Ok(QuotaSnapshot),
    RateLimited,
    Unauthorized,
    NotSubscribed,
    Error(String),
}

impl OpenCodeProvider {
    pub fn new(
        id: String,
        display_name: String,
        poll_interval_secs: u64,
        db_path: Option<String>,
        daily_budget_usd: Option<f64>,
        daily_token_budget: Option<u64>,
    ) -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(12))
            .user_agent(format!("peek-panel/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| Client::new());

        Self {
            id,
            display_name,
            poll_interval_secs,
            db_path,
            daily_budget_usd: daily_budget_usd.unwrap_or(20.0).max(0.01),
            daily_token_budget: daily_token_budget.unwrap_or(5_000_000).max(100_000),
            client,
        }
    }

    fn resolve_db_path(&self) -> Option<PathBuf> {
        resolve_opencode_db_path(self.db_path.as_deref())
    }

    async fn fetch_inner(&self) -> QuotaSnapshot {
        let db_path = self.resolve_db_path();

        // 1. 尝试从本地 opencode.db 读取活跃 OpenCode 凭据并直连官方 Go 额度接口
        let cred = if let Some(path) = db_path.clone() {
            tokio::task::spawn_blocking(move || read_active_credential(&path))
                .await
                .ok()
                .flatten()
        } else {
            None
        };

        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut last_err: Option<String> = None;

        if let Some(c) = cred {
            let expired = c.expires_ms.is_some_and(|exp| now_ms + 30_000 >= exp);
            if !expired {
                match self.fetch_go_direct(&c).await {
                    GoFetchResult::Ok(snap) => return snap,
                    GoFetchResult::RateLimited => {
                        return QuotaSnapshot::error(
                            &self.id,
                            &self.display_name,
                            ProviderStatus::RateLimited,
                        );
                    }
                    GoFetchResult::Unauthorized => {}
                    GoFetchResult::NotSubscribed => {
                        return self.fetch_local_sqlite_fallback(db_path).await;
                    }
                    GoFetchResult::Error(msg) => {
                        last_err = Some(msg);
                    }
                }
            }
        }

        // 2. token 过期、直连失败或未在 sqlite 找到凭据时，回退调用 `opencode api experimental.usage.limits`
        match self.fetch_go_via_cli().await {
            GoFetchResult::Ok(snap) => snap,
            GoFetchResult::RateLimited => {
                QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::RateLimited)
            }
            GoFetchResult::NotSubscribed => self.fetch_local_sqlite_fallback(db_path).await,
            GoFetchResult::Unauthorized => {
                QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing)
            }
            GoFetchResult::Error(cli_err) => {
                if let Some(direct_err) = last_err {
                    return QuotaSnapshot::error(
                        &self.id,
                        &self.display_name,
                        ProviderStatus::Error(
                            crate::tr!(
                                "provider.opencode.direct_and_cli_failed",
                                direct = direct_err,
                                cli = cli_err
                            )
                            .into_owned(),
                        ),
                    );
                }
                if db_path.is_some() {
                    let mut snap = self.fetch_local_sqlite_fallback(db_path).await;
                    if let ProviderStatus::Error(msg) = &snap.status {
                        snap.status = ProviderStatus::Error(
                            crate::tr!(
                                "provider.opencode.cli_and_sqlite_failed",
                                cli = cli_err,
                                sqlite = msg.clone()
                            )
                            .into_owned(),
                        );
                    }
                    return snap;
                }
                QuotaSnapshot::error(
                    &self.id,
                    &self.display_name,
                    ProviderStatus::Error(
                        crate::tr!("provider.opencode.cli_failed", cli = cli_err).into_owned(),
                    ),
                )
            }
        }
    }

    async fn fetch_go_direct(&self, cred: &OpenCodeCredential) -> GoFetchResult {
        let url = format!("{}/zen/go/v1/usage", cred.origin);
        let mut req = self
            .client
            .get(&url)
            .bearer_auth(&cred.token)
            .header("Accept", "application/json");
        if let Some(org) = &cred.org_id {
            req = req.header("x-opencode-org-id", org);
        }

        let resp = match req.send().await {
            Ok(r) => r,
            Err(err) => {
                return GoFetchResult::Error(
                    crate::tr!(
                        "provider.request_failed",
                        error = format_error_chain(&err)
                    )
                    .into_owned(),
                );
            }
        };

        match resp.status() {
            StatusCode::TOO_MANY_REQUESTS => return GoFetchResult::RateLimited,
            StatusCode::UNAUTHORIZED => return GoFetchResult::Unauthorized,
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND => return GoFetchResult::NotSubscribed,
            s if !s.is_success() => {
                return GoFetchResult::Error(format!("HTTP {}", s.as_u16()));
            }
            _ => {}
        }

        let body = match resp.json::<Value>().await {
            Ok(body) => body,
            Err(err) => {
                return GoFetchResult::Error(
                    crate::tr!(
                        "provider.response_json_failed",
                        error = format_error_chain(&err)
                    )
                    .into_owned(),
                );
            }
        };

        let Some(usage) = body.get("usage") else {
            return GoFetchResult::NotSubscribed;
        };

        match parse_go_usage(&self.id, &self.display_name, &body, usage) {
            Some(snap) => GoFetchResult::Ok(snap),
            None => GoFetchResult::NotSubscribed,
        }
    }

    async fn fetch_go_via_cli(&self) -> GoFetchResult {
        let output = match command::run_silent_command(
            "opencode",
            &["api", "experimental.usage.limits"],
            Duration::from_secs(12),
        )
        .await
        {
            Ok(out) => out,
            Err(CommandError::Spawn(err)) => {
                return GoFetchResult::Error(
                    crate::tr!("provider.opencode.spawn_failed", error = err).into_owned(),
                );
            }
            Err(CommandError::Timeout) => {
                return GoFetchResult::Error(
                    crate::tr!("provider.opencode.timeout").into_owned(),
                );
            }
        };

        if !output.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("401") || stderr.to_lowercase().contains("unauthorized") {
                return GoFetchResult::Unauthorized;
            }
            let stderr_summary = summarize_stderr(&output.stderr);
            let reason = if stderr_summary.is_empty() {
                crate::tr!(
                    "provider.opencode.exit_code",
                    code = format!("{:?}", output.exit_code)
                )
                .into_owned()
            } else {
                crate::tr!(
                    "provider.opencode.exit_code_stderr",
                    code = format!("{:?}", output.exit_code),
                    stderr = stderr_summary
                )
                .into_owned()
            };
            return GoFetchResult::Error(reason);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let Ok(body) = serde_json::from_str::<Value>(&stdout) else {
            return GoFetchResult::Error(
                crate::tr!("provider.opencode.non_json").into_owned(),
            );
        };

        let Some(go) = body.pointer("/data/go").filter(|v| !v.is_null()) else {
            return GoFetchResult::NotSubscribed;
        };

        match parse_go_usage(&self.id, &self.display_name, &body, go) {
            Some(snap) => GoFetchResult::Ok(snap),
            None => GoFetchResult::NotSubscribed,
        }
    }

    async fn fetch_local_sqlite_fallback(&self, db_path: Option<PathBuf>) -> QuotaSnapshot {
        let Some(path) = db_path else {
            return QuotaSnapshot::error(&self.id, &self.display_name, ProviderStatus::AuthMissing);
        };
        let id = self.id.clone();
        let display_name = self.display_name.clone();
        let budget = self.daily_budget_usd;
        let tok_budget = self.daily_token_budget;

        tokio::task::spawn_blocking(move || {
            query_local_sqlite(&path, &id, &display_name, budget, tok_budget)
        })
        .await
        .unwrap_or_else(|e| {
            QuotaSnapshot::error(
                &self.id,
                &self.display_name,
                ProviderStatus::Error(
                    crate::tr!("provider.local_query_failed", error = e.to_string())
                        .into_owned(),
                ),
            )
        })
    }
}

impl QuotaProvider for OpenCodeProvider {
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

/// 解析 OpenCode Go 三个额度窗口（5h 滚动 / 每周 / 每月）
fn parse_go_usage(
    id: &str,
    display_name: &str,
    body: &Value,
    go: &Value,
) -> Option<QuotaSnapshot> {
    let mut windows = Vec::with_capacity(3);
    let mut any_limited = false;

    let labels = [
        crate::tr!("window.five_hour").into_owned(),
        crate::tr!("window.weekly_quota").into_owned(),
        crate::tr!("window.monthly_quota").into_owned(),
    ];
    for (key, win_id, label, window_minutes) in [
        ("rolling", "5h", labels[0].as_str(), Some(300_u32)),
        ("weekly", "weekly", labels[1].as_str(), Some(10_080_u32)),
        ("monthly", "monthly", labels[2].as_str(), Some(43_200_u32)),
    ] {
        let Some(meter) = go.get(key) else {
            continue;
        };
        let Some(percent) = meter.get("percent").and_then(Value::as_f64) else {
            continue;
        };
        let limited = meter
            .get("limited")
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || meter
                .get("status")
                .and_then(Value::as_str)
                .is_some_and(|s| s.eq_ignore_ascii_case("rate-limited"));
        if limited {
            any_limited = true;
        }
        let reset_at = meter.get("resetsAt").and_then(parse_timestamp);
        let subtitle = if limited {
            Some(crate::tr!("common.rate_limited_subtitle").into_owned())
        } else {
            None
        };
        windows.push(
            QuotaWindow::from_used_percent(win_id, label, percent as f32, reset_at, subtitle)
                .with_window_minutes(window_minutes),
        );
    }

    if windows.is_empty() {
        return None;
    }

    // 任务栏选取已用比例最高的窗口（均为 0% 时取 5h 窗口）
    let primary = windows
        .iter()
        .max_by(|a, b| a.used_percent.total_cmp(&b.used_percent))
        .filter(|w| w.used_percent > 0.0)
        .or_else(|| windows.first())
        .cloned();

    // 优先读取官方细分套餐字段，缺省按 Go 套餐展示
    let plan = ["plan", "plan_type", "tier"]
        .iter()
        .find_map(|key| {
            go.get(*key)
                .or_else(|| body.get(*key))
                .or_else(|| body.get("data").and_then(|data| data.get(*key)))
                .and_then(Value::as_str)
                .and_then(format_plan_tag)
        })
        .or_else(|| Some("Go".to_string()));

    QuotaSnapshot {
        provider_id: id.to_string(),
        display_name: display_name.to_string(),
        status: if any_limited {
            ProviderStatus::RateLimited
        } else {
            ProviderStatus::Ok
        },
        primary,
        windows,
        plan,
        updated_at: chrono::Utc::now().timestamp(),
    }
    .into()
}

fn read_active_credential(db_path: &PathBuf) -> Option<OpenCodeCredential> {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    let _ = conn.busy_timeout(Duration::from_millis(800));

    let raw: String = conn
        .query_row(
            "SELECT value FROM credential WHERE integration_id = 'opencode' AND active = 1 ORDER BY time_updated DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .ok()?;

    let v: Value = serde_json::from_str(&raw).ok()?;
    let cred_type = v.get("type").and_then(Value::as_str).unwrap_or("");
    let token = if cred_type == "oauth" {
        v.get("access").and_then(Value::as_str)
    } else {
        v.get("key")
            .and_then(Value::as_str)
            .or_else(|| v.get("access").and_then(Value::as_str))
    }?
    .to_string();

    if token.is_empty() {
        return None;
    }

    let expires_ms = v.get("expires").and_then(Value::as_i64);
    let org_id = v
        .pointer("/metadata/orgID")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    let server = v
        .pointer("/metadata/server")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_ORIGIN);
    let origin = extract_origin(server);

    Some(OpenCodeCredential {
        token,
        org_id,
        origin,
        expires_ms,
    })
}

fn extract_origin(server: &str) -> String {
    let trimmed = server.trim();
    if let Some(scheme_pos) = trimmed.find("://") {
        let rest_start = scheme_pos + 3;
        if let Some(slash_offset) = trimmed[rest_start..].find('/') {
            return trimmed[..rest_start + slash_offset].to_string();
        }
        return trimmed.to_string();
    }
    DEFAULT_ORIGIN.to_string()
}

fn resolve_opencode_db_path(custom: Option<&str>) -> Option<PathBuf> {
    if let Some(c) = custom {
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    let mut candidates = Vec::new();
    // Windows / Unix 通用优先路径：~/.local/share/opencode/opencode.db
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        candidates.push(
            PathBuf::from(&home)
                .join(".local")
                .join("share")
                .join("opencode")
                .join("opencode.db"),
        );
        candidates.push(
            PathBuf::from(&home)
                .join("Library")
                .join("Application Support")
                .join("opencode")
                .join("opencode.db"),
        );
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        candidates.push(PathBuf::from(local).join("opencode").join("opencode.db"));
    }
    if let Some(roaming) = std::env::var_os("APPDATA") {
        candidates.push(PathBuf::from(roaming).join("opencode").join("opencode.db"));
    }
    candidates.into_iter().find(|p| p.exists())
}

fn query_local_sqlite(
    db_path: &PathBuf,
    id: &str,
    display_name: &str,
    daily_budget_usd: f64,
    daily_token_budget: u64,
) -> QuotaSnapshot {
    let conn = match Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(err) => {
            return QuotaSnapshot::error(
                id,
                display_name,
                ProviderStatus::Error(
                    crate::tr!("provider.opencode.db_open_failed", error = err.to_string())
                        .into_owned(),
                ),
            );
        }
    };
    let _ = conn.busy_timeout(Duration::from_millis(800));

    let now_local = Local::now();
    let today_start_ms = Local
        .from_local_datetime(
            &now_local
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .unwrap_or_default(),
        )
        .single()
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(0);
    let week_start_ms = today_start_ms - 6 * 86_400_000;

    let (today_tokens, today_cost, week_tokens, week_cost) =
        aggregate_session_v2(&conn, today_start_ms, week_start_ms)
            .unwrap_or_else(|| aggregate_legacy_message(&conn, today_start_ms, week_start_ms));

    let today_pct = calc_usage_percent(today_cost, daily_budget_usd, today_tokens, daily_token_budget);
    let week_pct = calc_usage_percent(
        week_cost,
        daily_budget_usd * 7.0,
        week_tokens,
        daily_token_budget * 7,
    );

    let today_sub = format_usage_subtitle(today_tokens, today_cost);
    let week_sub = format_usage_subtitle(week_tokens, week_cost);

    let today_win = QuotaWindow::from_used_percent(
        "today",
        crate::tr!("window.today_usage").into_owned(),
        today_pct,
        None,
        Some(today_sub),
    );
    let week_win = QuotaWindow::from_used_percent(
        "7d",
        crate::tr!("window.seven_day_usage").into_owned(),
        week_pct,
        None,
        Some(week_sub),
    );

    QuotaSnapshot {
        provider_id: id.to_string(),
        display_name: display_name.to_string(),
        status: ProviderStatus::Ok,
        primary: Some(today_win.clone()),
        windows: vec![today_win, week_win],
        plan: None,
        updated_at: chrono::Utc::now().timestamp(),
    }
}

/// 查询新版 OpenCode `session_v2` 预聚合表（极速 < 1ms）
fn aggregate_session_v2(
    conn: &Connection,
    today_start_ms: i64,
    week_start_ms: i64,
) -> Option<(u64, f64, u64, f64)> {
    let sql = "
        SELECT
            COALESCE(SUM(CASE WHEN time_updated >= ?1 THEN tokens_input + tokens_output + tokens_reasoning + tokens_cache_read + tokens_cache_write ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN time_updated >= ?1 THEN cost ELSE 0.0 END), 0.0),
            COALESCE(SUM(tokens_input + tokens_output + tokens_reasoning + tokens_cache_read + tokens_cache_write), 0),
            COALESCE(SUM(cost), 0.0)
        FROM session_v2
        WHERE time_updated >= ?2
    ";
    let mut stmt = conn.prepare(sql).ok()?;
    stmt.query_row([today_start_ms, week_start_ms], |row| {
        let t_tok: i64 = row.get(0)?;
        let t_cost: f64 = row.get(1)?;
        let w_tok: i64 = row.get(2)?;
        let w_cost: f64 = row.get(3)?;
        Ok((t_tok.max(0) as u64, t_cost, w_tok.max(0) as u64, w_cost))
    })
    .ok()
}

/// 兼容旧版 OpenCode `message` 表（JSON data 列）
fn aggregate_legacy_message(
    conn: &Connection,
    today_start_ms: i64,
    week_start_ms: i64,
) -> (u64, f64, u64, f64) {
    let mut stmt = match conn
        .prepare("SELECT time_created, data FROM message WHERE time_created >= ?1")
    {
        Ok(s) => s,
        Err(_) => return (0, 0.0, 0, 0.0),
    };

    let rows = match stmt.query_map([week_start_ms], |row| {
        let ts: i64 = row.get(0)?;
        let data: String = row.get(1)?;
        Ok((ts, data))
    }) {
        Ok(r) => r,
        Err(_) => return (0, 0.0, 0, 0.0),
    };

    let mut today_tok = 0_u64;
    let mut today_cost = 0.0_f64;
    let mut week_tok = 0_u64;
    let mut week_cost = 0.0_f64;

    for row in rows.flatten() {
        let (ts, raw) = row;
        let Ok(v) = serde_json::from_str::<Value>(&raw) else {
            continue;
        };
        let cost = v.get("cost").and_then(Value::as_f64).unwrap_or(0.0);
        let tokens = extract_tokens(&v);
        week_tok = week_tok.saturating_add(tokens);
        week_cost += cost;
        if ts >= today_start_ms {
            today_tok = today_tok.saturating_add(tokens);
            today_cost += cost;
        }
    }

    (today_tok, today_cost, week_tok, week_cost)
}

fn calc_usage_percent(cost: f64, cost_budget: f64, tokens: u64, token_budget: u64) -> f32 {
    if cost > 0.0001 {
        ((cost / cost_budget) * 100.0).clamp(0.0, 100.0) as f32
    } else {
        ((tokens as f64 / token_budget as f64) * 100.0).clamp(0.0, 100.0) as f32
    }
}

fn format_usage_subtitle(tokens: u64, cost: f64) -> String {
    if cost > 0.0001 {
        format!("{} tok · ${:.2}", format_compact_tokens(tokens), cost)
    } else {
        format!("{} tok", format_compact_tokens(tokens))
    }
}

fn extract_tokens(v: &Value) -> u64 {
    let Some(t) = v.get("tokens") else {
        return 0;
    };
    let input = t.get("input").and_then(Value::as_u64).unwrap_or(0);
    let output = t.get("output").and_then(Value::as_u64).unwrap_or(0);
    let reasoning = t.get("reasoning").and_then(Value::as_u64).unwrap_or(0);
    let cache_read = t
        .pointer("/cache/read")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write = t
        .pointer("/cache/write")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    input + output + reasoning + cache_read + cache_write
}

fn format_compact_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.0)
    } else {
        tokens.to_string()
    }
}
