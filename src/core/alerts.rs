//! 主动提醒（告警）引擎：Token 额度与行情阈值/短时变化检测、冷却去重与文案格式化。
//!
//! 告警引擎只做纯状态计算，不直接触碰系统通知；后台调度循环把产生的事件写入
//! `SnapshotStore` 队列，由 GPUI 常驻通知宿主统一投递跨平台系统通知。

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use chrono::Utc;
use serde::{Deserialize, Deserializer, Serialize};
use tokio::sync::watch;

use super::logging;
use super::market::{MarketConfig, Quote};
use super::model::{ProviderStatus, QuotaSnapshot};
use super::scheduler::SnapshotStore;

/// 告警配置（`[alerts]`），所有条件与总开关默认关闭以兼容旧配置。
///
/// 旧配置缺少 `token_alerts_enabled` / `market_alerts_enabled` 时：
/// 对应类别任一子开关已开启则自动视为总开关开启，否则默认关闭；
/// 显式写入的总开关值始终优先（例如显式 `false` 会抑制对应类别子项）。
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AlertConfig {
    /// Token 额度主动提醒总开关（关闭时保留子项配置但不触发 Token 告警）
    pub token_alerts_enabled: bool,
    /// Token 额度：使用比例百分比阈值
    pub token_threshold_enabled: bool,
    pub token_threshold_percent: f64,
    /// Token 额度：短时间使用率增长幅度
    pub token_delta_enabled: bool,
    pub token_delta_percent: f64,
    pub token_delta_window_secs: u64,
    /// 行情主动提醒总开关（关闭时保留子项配置但不触发行情告警）
    pub market_alerts_enabled: bool,
    /// 行情：涨跌百分比阈值
    pub market_change_enabled: bool,
    pub market_change_percent: f64,
    /// 行情：短时间价格变化（急拉/急跌）
    pub market_move_enabled: bool,
    pub market_move_percent: f64,
    pub market_move_window_secs: u64,
    /// 同一标的同一类告警的冷却时间（秒）
    pub cooldown_secs: u64,
}

impl Default for AlertConfig {
    fn default() -> Self {
        Self {
            token_alerts_enabled: false,
            token_threshold_enabled: false,
            token_threshold_percent: 85.0,
            token_delta_enabled: false,
            token_delta_percent: 10.0,
            token_delta_window_secs: 60,
            market_alerts_enabled: false,
            market_change_enabled: false,
            market_change_percent: 5.0,
            market_move_enabled: false,
            market_move_percent: 2.0,
            market_move_window_secs: 60,
            cooldown_secs: 300,
        }
    }
}

/// 反序列化辅助：区分“旧配置未写总开关”与“显式关闭总开关”
#[derive(Deserialize)]
#[serde(default)]
struct AlertConfigRaw {
    token_alerts_enabled: Option<bool>,
    token_threshold_enabled: bool,
    token_threshold_percent: f64,
    token_delta_enabled: bool,
    token_delta_percent: f64,
    token_delta_window_secs: u64,
    market_alerts_enabled: Option<bool>,
    market_change_enabled: bool,
    market_change_percent: f64,
    market_move_enabled: bool,
    market_move_percent: f64,
    market_move_window_secs: u64,
    cooldown_secs: u64,
}

impl Default for AlertConfigRaw {
    fn default() -> Self {
        let base = AlertConfig::default();
        Self {
            token_alerts_enabled: None,
            token_threshold_enabled: base.token_threshold_enabled,
            token_threshold_percent: base.token_threshold_percent,
            token_delta_enabled: base.token_delta_enabled,
            token_delta_percent: base.token_delta_percent,
            token_delta_window_secs: base.token_delta_window_secs,
            market_alerts_enabled: None,
            market_change_enabled: base.market_change_enabled,
            market_change_percent: base.market_change_percent,
            market_move_enabled: base.market_move_enabled,
            market_move_percent: base.market_move_percent,
            market_move_window_secs: base.market_move_window_secs,
            cooldown_secs: base.cooldown_secs,
        }
    }
}

impl<'de> Deserialize<'de> for AlertConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = AlertConfigRaw::deserialize(deserializer)?;
        let token_alerts_enabled = raw
            .token_alerts_enabled
            .unwrap_or(raw.token_threshold_enabled || raw.token_delta_enabled);
        let market_alerts_enabled = raw
            .market_alerts_enabled
            .unwrap_or(raw.market_change_enabled || raw.market_move_enabled);
        Ok(Self {
            token_alerts_enabled,
            token_threshold_enabled: raw.token_threshold_enabled,
            token_threshold_percent: raw.token_threshold_percent,
            token_delta_enabled: raw.token_delta_enabled,
            token_delta_percent: raw.token_delta_percent,
            token_delta_window_secs: raw.token_delta_window_secs,
            market_alerts_enabled,
            market_change_enabled: raw.market_change_enabled,
            market_change_percent: raw.market_change_percent,
            market_move_enabled: raw.market_move_enabled,
            market_move_percent: raw.market_move_percent,
            market_move_window_secs: raw.market_move_window_secs,
            cooldown_secs: raw.cooldown_secs,
        })
    }
}

impl AlertConfig {
    /// 规范化阈值与时间窗口，避免手改配置产生非法值
    pub fn clamped(&self) -> Self {
        Self {
            token_threshold_percent: if self.token_threshold_percent.is_finite() {
                self.token_threshold_percent.clamp(1.0, 100.0)
            } else {
                85.0
            },
            token_delta_percent: if self.token_delta_percent.is_finite() {
                self.token_delta_percent.clamp(0.5, 100.0)
            } else {
                10.0
            },
            token_delta_window_secs: self.token_delta_window_secs.clamp(10, 3600),
            market_change_percent: if self.market_change_percent.is_finite() {
                self.market_change_percent.clamp(0.1, 100.0)
            } else {
                5.0
            },
            market_move_percent: if self.market_move_percent.is_finite() {
                self.market_move_percent.clamp(0.1, 100.0)
            } else {
                2.0
            },
            market_move_window_secs: self.market_move_window_secs.clamp(10, 3600),
            cooldown_secs: self.cooldown_secs.clamp(10, 86400),
            ..self.clone()
        }
    }

    /// 对应类别的总开关开启且至少一个子项开启时才实际生效
    pub fn token_alerts_active(&self) -> bool {
        self.token_alerts_enabled && (self.token_threshold_enabled || self.token_delta_enabled)
    }

    pub fn market_alerts_active(&self) -> bool {
        self.market_alerts_enabled && (self.market_change_enabled || self.market_move_enabled)
    }

    pub fn any_enabled(&self) -> bool {
        self.token_alerts_active() || self.market_alerts_active()
    }
}

/// 告警事件（结构化载荷，文案由当前语言格式化）
#[derive(Clone, Debug, PartialEq)]
pub enum AlertEvent {
    TokenThreshold {
        provider: String,
        window: String,
        used_percent: f64,
        threshold: f64,
    },
    TokenDelta {
        provider: String,
        window: String,
        delta_percent: f64,
        from_percent: f64,
        to_percent: f64,
        window_secs: u64,
    },
    MarketChange {
        name: String,
        symbol: String,
        change_percent: f64,
        threshold: f64,
        up: bool,
    },
    MarketMove {
        name: String,
        symbol: String,
        move_percent: f64,
        threshold: f64,
        window_secs: u64,
        up: bool,
    },
}

impl AlertEvent {
    /// 生成系统通知标题与正文（按当前语言）
    pub fn format(&self) -> (String, String) {
        match self {
            Self::TokenThreshold {
                provider,
                window,
                used_percent,
                threshold,
            } => (
                crate::tr!("alerts.token_threshold_title", provider = provider.clone())
                    .into_owned(),
                crate::tr!(
                    "alerts.token_threshold_body",
                    window = window.clone(),
                    used = format!("{used_percent:.0}"),
                    threshold = format!("{threshold:.0}")
                )
                .into_owned(),
            ),
            Self::TokenDelta {
                provider,
                window,
                delta_percent,
                from_percent,
                to_percent,
                window_secs,
            } => (
                crate::tr!("alerts.token_delta_title", provider = provider.clone())
                    .into_owned(),
                crate::tr!(
                    "alerts.token_delta_body",
                    window = window.clone(),
                    secs = window_secs.to_string(),
                    delta = format!("{delta_percent:.1}"),
                    from = format!("{from_percent:.1}"),
                    to = format!("{to_percent:.1}")
                )
                .into_owned(),
            ),
            Self::MarketChange {
                name,
                symbol,
                change_percent,
                threshold,
                up,
            } => {
                let direction = if *up {
                    crate::tr!("alerts.direction_up").into_owned()
                } else {
                    crate::tr!("alerts.direction_down").into_owned()
                };
                (
                    crate::tr!("alerts.market_change_title", name = name.clone()).into_owned(),
                    crate::tr!(
                        "alerts.market_change_body",
                        name = name.clone(),
                        symbol = symbol.clone(),
                        direction = direction,
                        change = format!("{:.2}", change_percent.abs()),
                        threshold = format!("{threshold:.2}")
                    )
                    .into_owned(),
                )
            }
            Self::MarketMove {
                name,
                symbol,
                move_percent,
                threshold,
                window_secs,
                up,
            } => {
                let direction = if *up {
                    crate::tr!("alerts.move_up").into_owned()
                } else {
                    crate::tr!("alerts.move_down").into_owned()
                };
                (
                    crate::tr!("alerts.market_move_title", name = name.clone()).into_owned(),
                    crate::tr!(
                        "alerts.market_move_body",
                        name = name.clone(),
                        symbol = symbol.clone(),
                        direction = direction,
                        secs = window_secs.to_string(),
                        change = format!("{:.2}", move_percent.abs()),
                        threshold = format!("{threshold:.2}")
                    )
                    .into_owned(),
                )
            }
        }
    }

    /// 日志单行摘要（不包含凭据等敏感内容）
    pub fn log_summary(&self) -> String {
        match self {
            Self::TokenThreshold {
                provider,
                window,
                used_percent,
                threshold,
            } => format!(
                "alert kind=token_threshold provider={provider} window={window} used={used_percent:.1} threshold={threshold:.1}"
            ),
            Self::TokenDelta {
                provider,
                window,
                delta_percent,
                from_percent,
                to_percent,
                window_secs,
            } => format!(
                "alert kind=token_delta provider={provider} window={window} delta={delta_percent:.1} from={from_percent:.1} to={to_percent:.1} window_secs={window_secs}"
            ),
            Self::MarketChange {
                symbol,
                change_percent,
                threshold,
                up,
                ..
            } => format!(
                "alert kind=market_change symbol={symbol} change={change_percent:.2} threshold={threshold:.2} up={up}"
            ),
            Self::MarketMove {
                symbol,
                move_percent,
                threshold,
                window_secs,
                up,
                ..
            } => format!(
                "alert kind=market_move symbol={symbol} move={move_percent:.2} threshold={threshold:.2} window_secs={window_secs} up={up}"
            ),
        }
    }
}

#[derive(Default)]
struct Track {
    initialized: bool,
    last_seen_ts: i64,
    /// (观察时间戳秒, 数值)：Token 为使用率，行情为价格
    samples: Vec<(i64, f64)>,
    /// 阈值类告警是否处于待触发（已回落到阈值以下）状态
    armed: bool,
}

fn prune_samples(samples: &mut Vec<(i64, f64)>, window_secs: u64, now: i64) {
    let cutoff = now - window_secs as i64;
    samples.retain(|(ts, _)| *ts >= cutoff);
}

/// 主动告警状态机：维护最近数据、短时窗口采样与冷却时间，不依赖网络与 UI。
#[derive(Default)]
pub struct AlertEngine {
    tracks: HashMap<String, Track>,
    cooldowns: HashMap<String, i64>,
}

impl AlertEngine {
    pub fn new() -> Self {
        Self::default()
    }

    /// 配置热重载时清空全部基线与冷却，避免旧阈值状态误报
    pub fn reset(&mut self) {
        self.tracks.clear();
        self.cooldowns.clear();
    }

    fn cooldown_ok(cooldowns: &mut HashMap<String, i64>, key: &str, now: i64, cooldown_secs: u64) -> bool {
        let cooldown = cooldown_secs.max(1) as i64;
        match cooldowns.get(key) {
            Some(&last) if now >= last && now - last < cooldown => false,
            Some(&last) if now < last => false,
            _ => {
                cooldowns.insert(key.to_string(), now);
                true
            }
        }
    }

    fn reset_baseline(track: &mut Track, now: i64, ts: i64, value: f64, armed: bool) {
        track.initialized = true;
        track.last_seen_ts = ts;
        track.samples.clear();
        track.samples.push((now, value));
        track.armed = armed;
    }

    /// 评估当前快照与行情：仅对新到达且有效的数据产出告警事件。
    /// 首次观测只建立基线；数据异常/过期/倒退时重置基线，避免重启和断流后误报。
    pub fn evaluate(
        &mut self,
        config: &AlertConfig,
        now: i64,
        tokens_enabled: bool,
        snapshots: &[QuotaSnapshot],
        market: &MarketConfig,
        quotes: &HashMap<String, Quote>,
    ) -> Vec<AlertEvent> {
        let cfg = config.clamped();
        let mut events = Vec::new();
        self.evaluate_tokens(&cfg, now, tokens_enabled, snapshots, &mut events);
        self.evaluate_market(&cfg, now, market, quotes, &mut events);
        // 清理超过一天的历史冷却记录，避免长运行内存持续增长
        self.cooldowns
            .retain(|_, ts| now >= *ts && now - *ts <= 86_400);
        events
    }

    fn evaluate_tokens(
        &mut self,
        cfg: &AlertConfig,
        now: i64,
        tokens_enabled: bool,
        snapshots: &[QuotaSnapshot],
        events: &mut Vec<AlertEvent>,
    ) {
        let mut active: HashSet<String> = HashSet::new();
        let enabled = tokens_enabled && cfg.token_alerts_enabled
            && (cfg.token_threshold_enabled || cfg.token_delta_enabled);
        if enabled {
            for snap in snapshots {
                if !matches!(snap.status, ProviderStatus::Ok) || snap.updated_at <= 0 {
                    continue;
                }
                for win in &snap.windows {
                    let value = win.used_percent as f64;
                    if !value.is_finite() || !(0.0..=100.0).contains(&value) {
                        continue;
                    }
                    let key = format!("token:{}:{}", snap.provider_id, win.id);
                    active.insert(key.clone());
                    let threshold_armed = value + 1e-9 < cfg.token_threshold_percent;
                    let track = self.tracks.entry(key.clone()).or_default();
                    if !track.initialized || snap.updated_at < track.last_seen_ts {
                        Self::reset_baseline(track, now, snap.updated_at, value, threshold_armed);
                        continue;
                    }
                    if snap.updated_at == track.last_seen_ts {
                        continue;
                    }
                    track.last_seen_ts = snap.updated_at;
                    track.samples.push((now, value));
                    prune_samples(&mut track.samples, cfg.token_delta_window_secs, now);

                    if cfg.token_delta_enabled && track.samples.len() >= 2 {
                        let min = track
                            .samples
                            .iter()
                            .map(|(_, v)| *v)
                            .fold(value, f64::min);
                        let growth = value - min;
                        let cooldown_key = format!("token_delta:{key}");
                        if growth + 1e-9 >= cfg.token_delta_percent
                            && Self::cooldown_ok(&mut self.cooldowns, &cooldown_key, now, cfg.cooldown_secs)
                        {
                            events.push(AlertEvent::TokenDelta {
                                provider: snap.display_name.clone(),
                                window: if win.label.trim().is_empty() {
                                    win.id.clone()
                                } else {
                                    win.label.clone()
                                },
                                delta_percent: growth,
                                from_percent: min,
                                to_percent: value,
                                window_secs: cfg.token_delta_window_secs,
                            });
                        }
                    }

                    if cfg.token_threshold_enabled {
                        if value + 1e-9 >= cfg.token_threshold_percent {
                            if track.armed {
                                let cooldown_key = format!("token_threshold:{key}");
                                if Self::cooldown_ok(&mut self.cooldowns, &cooldown_key, now, cfg.cooldown_secs) {
                                    events.push(AlertEvent::TokenThreshold {
                                        provider: snap.display_name.clone(),
                                        window: if win.label.trim().is_empty() {
                                            win.id.clone()
                                        } else {
                                            win.label.clone()
                                        },
                                        used_percent: value,
                                        threshold: cfg.token_threshold_percent,
                                    });
                                }
                            }
                            track.armed = false;
                        } else {
                            track.armed = true;
                        }
                    }
                }
            }
        }
        self.tracks
            .retain(|key, _| !key.starts_with("token:") || active.contains(key));
    }

    fn evaluate_market(
        &mut self,
        cfg: &AlertConfig,
        now: i64,
        market: &MarketConfig,
        quotes: &HashMap<String, Quote>,
        events: &mut Vec<AlertEvent>,
    ) {
        let mut active: HashSet<String> = HashSet::new();
        let enabled = market.enabled
            && cfg.market_alerts_enabled
            && (cfg.market_change_enabled || cfg.market_move_enabled);
        if enabled {
            for stock in &market.watchlist {
                let Some(quote) = quotes.get(&stock.symbol) else {
                    continue;
                };
                let Some(ts) = quote.usable_timestamp() else {
                    continue;
                };
                let change = quote.change(quote.price);
                if !change.is_finite() {
                    continue;
                }
                let key = format!("market:{}", stock.symbol);
                active.insert(key.clone());
                let price = quote.price;
                let track = self.tracks.entry(key.clone()).or_default();
                if !track.initialized || ts < track.last_seen_ts {
                    Self::reset_baseline(track, now, ts, price, false);
                    continue;
                }
                if ts == track.last_seen_ts {
                    continue;
                }
                track.last_seen_ts = ts;
                track.samples.push((now, price));
                prune_samples(&mut track.samples, cfg.market_move_window_secs, now);
                let name = if stock.name.trim().is_empty() {
                    stock.code().to_string()
                } else {
                    stock.name.clone()
                };

                if cfg.market_change_enabled && change.abs() + 1e-9 >= cfg.market_change_percent {
                    // 行情涨跌以绝对涨跌幅为准，方向可切换（上涨/下跌），由冷却时间控制重复提醒
                    let cooldown_key = format!("market_change:{key}");
                    if Self::cooldown_ok(&mut self.cooldowns, &cooldown_key, now, cfg.cooldown_secs) {
                        events.push(AlertEvent::MarketChange {
                            name: name.clone(),
                            symbol: stock.symbol.clone(),
                            change_percent: change,
                            threshold: cfg.market_change_percent,
                            up: change >= 0.0,
                        });
                    }
                }

                if cfg.market_move_enabled && track.samples.len() >= 2 {
                    let min = track
                        .samples
                        .iter()
                        .map(|(_, v)| *v)
                        .fold(price, f64::min);
                    let max = track
                        .samples
                        .iter()
                        .map(|(_, v)| *v)
                        .fold(price, f64::max);
                    let up_move = if min > 0.0 { (price / min - 1.0) * 100.0 } else { 0.0 };
                    let down_move = if max > 0.0 { (1.0 - price / max) * 100.0 } else { 0.0 };
                    if up_move + 1e-9 >= cfg.market_move_percent {
                        let cooldown_key = format!("market_move:{key}");
                        if Self::cooldown_ok(&mut self.cooldowns, &cooldown_key, now, cfg.cooldown_secs) {
                            events.push(AlertEvent::MarketMove {
                                name: name.clone(),
                                symbol: stock.symbol.clone(),
                                move_percent: up_move,
                                threshold: cfg.market_move_percent,
                                window_secs: cfg.market_move_window_secs,
                                up: true,
                            });
                        }
                    } else if down_move + 1e-9 >= cfg.market_move_percent {
                        let cooldown_key = format!("market_move:{key}");
                        if Self::cooldown_ok(&mut self.cooldowns, &cooldown_key, now, cfg.cooldown_secs) {
                            events.push(AlertEvent::MarketMove {
                                name: name.clone(),
                                symbol: stock.symbol.clone(),
                                move_percent: down_move,
                                threshold: cfg.market_move_percent,
                                window_secs: cfg.market_move_window_secs,
                                up: false,
                            });
                        }
                    }
                }
            }
        }
        self.tracks
            .retain(|key, _| !key.starts_with("market:") || active.contains(key));
    }
}

/// 后台告警轮询：每秒基于最新有效快照评估一次；配置变化时清空基线与冷却后热重载生效
pub async fn run(store: Arc<SnapshotStore>, mut config: watch::Receiver<AlertConfig>) {
    let mut engine = AlertEngine::new();
    loop {
        let cfg = config.borrow_and_update().clone().clamped();
        if cfg.any_enabled() {
            let now = Utc::now().timestamp();
            let snapshots = store.list();
            let market = store.market.borrow().clone();
            let quotes = store.quotes();
            let tokens_enabled = store.tokens_enabled();
            let events = engine.evaluate(&cfg, now, tokens_enabled, &snapshots, &market, &quotes);
            for event in events {
                logging::info(event.log_summary());
                store.push_alert_event(event);
            }
        } else {
            engine.reset();
        }
        tokio::select! {
            _ = config.changed() => {
                engine.reset();
            }
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::market::{Colors, Source, Stock};
    use crate::core::model::QuotaWindow;
    use chrono::NaiveDateTime;

    fn snapshot(updated_at: i64, used_percent: f32) -> QuotaSnapshot {
        QuotaSnapshot {
            provider_id: "codex".to_string(),
            display_name: "Codex".to_string(),
            status: ProviderStatus::Ok,
            primary: None,
            windows: vec![QuotaWindow::from_used_percent(
                "5h",
                "5h",
                used_percent,
                None,
                None,
            )],
            plan: None,
            updated_at,
        }
    }

    fn market_cfg(symbols: &[&str]) -> MarketConfig {
        MarketConfig {
            enabled: true,
            source: Source::Auto,
            refresh_secs: 10,
            color_scheme: Colors::RedUp,
            show_chart: true,
            watchlist: symbols
                .iter()
                .map(|symbol| Stock {
                    symbol: (*symbol).to_string(),
                    name: "Demo".to_string(),
                    taskbar: false,
                })
                .collect(),
        }
    }

    fn quote(price: f64, previous: f64, ts: &str) -> Quote {
        let as_of = NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S").unwrap();
        let minute = ((as_of.format("%H").to_string().parse::<u16>().unwrap() * 60)
            + as_of.format("%M").to_string().parse::<u16>().unwrap()) as u16;
        Quote {
            price,
            previous,
            stale: false,
            as_of: Some(as_of),
            points: Default::default(),
            live: Some(minute),
        }
    }

    fn token_only_cfg() -> AlertConfig {
        AlertConfig {
            token_alerts_enabled: true,
            token_threshold_enabled: true,
            token_threshold_percent: 85.0,
            token_delta_enabled: true,
            token_delta_percent: 10.0,
            token_delta_window_secs: 60,
            cooldown_secs: 300,
            ..Default::default()
        }
    }

    #[test]
    fn token_threshold_first_observation_does_not_fire_and_cooldown_dedups() {
        let mut engine = AlertEngine::new();
        let cfg = AlertConfig {
            token_alerts_enabled: true,
            token_threshold_enabled: true,
            token_threshold_percent: 85.0,
            token_delta_enabled: false,
            cooldown_secs: 300,
            ..Default::default()
        };
        let market = MarketConfig::default();
        // 首次拉取已超过阈值：仅建立基线，不告警
        let events = engine.evaluate(&cfg, 1, true, &[snapshot(10, 92.0)], &market, &HashMap::new());
        assert!(events.is_empty());
        // 相同更新时间重复 tick 不重复产生事件
        let events = engine.evaluate(&cfg, 2, true, &[snapshot(10, 92.0)], &market, &HashMap::new());
        assert!(events.is_empty());
        // 回落后再次越过阈值触发阈值告警（首次数据即高位时不会因持续高位反复触发）
        let events = engine.evaluate(&cfg, 3, true, &[snapshot(20, 70.0)], &market, &HashMap::new());
        assert!(events.is_empty());
        let events = engine.evaluate(&cfg, 4, true, &[snapshot(30, 90.0)], &market, &HashMap::new());
        assert!(matches!(
            events.as_slice(),
            [AlertEvent::TokenThreshold { used_percent, threshold, .. }] if (*used_percent - 90.0).abs() < 1e-6 && (*threshold - 85.0).abs() < 1e-6
        ));
        assert!(events[0].format().1.contains("5h"));
    }

    #[test]
    fn token_delta_triggers_within_window_and_respects_cooldown() {
        let mut engine = AlertEngine::new();
        let cfg = token_config_delta_only();
        let market = MarketConfig::default();
        let mut snap = snapshot(10, 40.0);
        let _ = engine.evaluate(&cfg, 1_000, true, &[snap.clone()], &market, &HashMap::new());
        snap = snapshot(20, 52.0);
        let events = engine.evaluate(&cfg, 1_020, true, &[snap.clone()], &market, &HashMap::new());
        assert!(matches!(
            events.as_slice(),
            [AlertEvent::TokenDelta { delta_percent, from_percent, to_percent, window_secs, .. }]
                if (*delta_percent - 12.0).abs() < 1e-6
                    && (*from_percent - 40.0).abs() < 1e-6
                    && (*to_percent - 52.0).abs() < 1e-6
                    && *window_secs == 60
        ));
        // 冷却期内再次上升不重复告警
        snap = snapshot(30, 70.0);
        let events = engine.evaluate(&cfg, 1_040, true, &[snap.clone()], &market, &HashMap::new());
        assert!(events.is_empty());
        // 窗口外的旧低点被移除后不再因旧基线触发
        snap = snapshot(40, 80.0);
        let events = engine.evaluate(&cfg, 1_100, true, &[snap], &market, &HashMap::new());
        assert!(events.is_empty());
    }

    fn token_config_delta_only() -> AlertConfig {
        AlertConfig {
            token_alerts_enabled: true,
            token_threshold_enabled: false,
            token_delta_enabled: true,
            token_delta_percent: 10.0,
            token_delta_window_secs: 60,
            cooldown_secs: 300,
            ..Default::default()
        }
    }

    #[test]
    fn stale_error_and_disabled_sources_never_fire_and_rebaseline_on_recovery() {
        let mut engine = AlertEngine::new();
        let cfg = token_only_cfg();
        let market = MarketConfig::default();
        let _ = engine.evaluate(&cfg, 1, true, &[snapshot(10, 70.0)], &market, &HashMap::new());
        // 数据源异常（带旧窗口）时清空基线且不告警
        let mut err = snapshot(20, 95.0);
        err.status = ProviderStatus::Error("boom".to_string());
        assert!(engine.evaluate(&cfg, 2, true, &[err], &market, &HashMap::new()).is_empty());
        // 恢复后的首次数据仍是基线，不因异常前后的差值误报
        assert!(engine.evaluate(&cfg, 3, true, &[snapshot(30, 95.0)], &market, &HashMap::new()).is_empty());
        // 总开关关闭不告警并清理基线
        assert!(engine.evaluate(&cfg, 4, false, &[snapshot(40, 99.0)], &market, &HashMap::new()).is_empty());
    }

    #[test]
    fn market_change_distinguishes_up_and_down_and_move_catches_surge() {
        let mut engine = AlertEngine::new();
        let cfg = AlertConfig {
            market_alerts_enabled: true,
            market_change_enabled: true,
            market_change_percent: 5.0,
            market_move_enabled: true,
            market_move_percent: 2.0,
            market_move_window_secs: 60,
            cooldown_secs: 300,
            ..Default::default()
        };
        let market = market_cfg(&["CRYPTO:BTC"]);
        let mut quotes = HashMap::new();
        quotes.insert("CRYPTO:BTC".to_string(), quote(100.0, 100.0, "2026-01-01 10:00:00"));
        assert!(engine.evaluate(&cfg, 100, true, &[], &market, &quotes).is_empty());
        // 第二次报价相对昨收上涨 6%（同时构成短时急涨）
        quotes.insert("CRYPTO:BTC".to_string(), quote(106.0, 100.0, "2026-01-01 10:00:10"));
        let events = engine.evaluate(&cfg, 110, true, &[], &market, &quotes);
        assert!(events.iter().any(|e| matches!(e, AlertEvent::MarketChange { up: true, .. })));
        assert!(events.iter().any(|e| matches!(e, AlertEvent::MarketMove { up: true, .. })));
        // 冷却期内不重复刷屏
        quotes.insert("CRYPTO:BTC".to_string(), quote(112.0, 100.0, "2026-01-01 10:00:20"));
        let events = engine.evaluate(&cfg, 120, true, &[], &market, &quotes);
        assert!(events.is_empty());
        // 中间一次回到平稳价位，冷却结束后下跌超过 5% 触发下跌方向告警与短时急跌
        quotes.insert("CRYPTO:BTC".to_string(), quote(100.0, 100.0, "2026-01-01 10:06:40"));
        assert!(engine.evaluate(&cfg, 400, true, &[], &market, &quotes).is_empty());
        quotes.insert("CRYPTO:BTC".to_string(), quote(90.0, 100.0, "2026-01-01 10:07:00"));
        let events = engine.evaluate(&cfg, 420, true, &[], &market, &quotes);
        assert!(events.iter().any(|e| matches!(
            e,
            AlertEvent::MarketChange { up: false, .. }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            AlertEvent::MarketMove { up: false, .. }
        )));
    }

    #[test]
    fn market_ignores_stale_or_invalid_quotes_and_first_observation() {
        let mut engine = AlertEngine::new();
        let cfg = AlertConfig {
            market_alerts_enabled: true,
            market_change_enabled: true,
            market_change_percent: 1.0,
            cooldown_secs: 60,
            ..Default::default()
        };
        let market = market_cfg(&["SH:600519"]);
        let mut quotes = HashMap::new();
        let mut stale = quote(120.0, 100.0, "2026-01-01 10:00:00");
        stale.stale = true;
        quotes.insert("SH:600519".to_string(), stale);
        assert!(engine.evaluate(&cfg, 1, true, &[], &market, &quotes).is_empty());
        quotes.insert("SH:600519".to_string(), quote(100.5, 100.0, "2026-01-01 10:00:10"));
        // 之前全被跳过，因此这里仍是首次有效基线
        assert!(engine.evaluate(&cfg, 2, true, &[], &market, &quotes).is_empty());
        quotes.insert("SH:600519".to_string(), quote(103.0, 100.0, "2026-01-01 10:00:20"));
        // 已高于阈值但首次基线就在阈值下方，第二次越过触发上涨告警
        let events = engine.evaluate(&cfg, 3, true, &[], &market, &quotes);
        assert!(matches!(
            events.as_slice(),
            [AlertEvent::MarketChange { up: true, .. }]
        ));
    }

    #[test]
    fn disabled_config_produces_no_events() {
        let mut engine = AlertEngine::new();
        let cfg = AlertConfig::default();
        let market = market_cfg(&["CRYPTO:BTC"]);
        let mut quotes = HashMap::new();
        quotes.insert("CRYPTO:BTC".to_string(), quote(200.0, 100.0, "2026-01-01 10:00:00"));
        assert!(engine
            .evaluate(&cfg, 1, true, &[snapshot(10, 99.0)], &market, &quotes)
            .is_empty());
        assert!(!cfg.any_enabled());
    }

    #[test]
    fn master_switches_suppress_alerts_and_preserve_children_until_reenabled() {
        let mut engine = AlertEngine::new();
        let market = market_cfg(&["CRYPTO:BTC"]);
        // 子项开启但 Token 总开关关闭：不触发任何 Token 告警
        let cfg = AlertConfig {
            token_alerts_enabled: false,
            token_threshold_enabled: true,
            token_delta_enabled: true,
            token_delta_percent: 5.0,
            market_alerts_enabled: true,
            market_change_enabled: true,
            market_change_percent: 1.0,
            ..Default::default()
        };
        assert!(!cfg.token_alerts_active());
        assert!(cfg.market_alerts_active());
        assert!(cfg.any_enabled());
        assert!(engine
            .evaluate(&cfg, 1, true, &[snapshot(10, 70.0)], &market, &HashMap::new())
            .is_empty());
        assert!(engine
            .evaluate(&cfg, 2, true, &[snapshot(20, 95.0)], &market, &HashMap::new())
            .is_empty());
        // 保留子项配置，重新打开 Token 总开关并热重载重置基线后恢复生效
        let mut token_on = cfg.clone();
        token_on.token_alerts_enabled = true;
        assert!(token_on.token_threshold_enabled && token_on.token_delta_enabled);
        assert!(token_on.token_alerts_active());
        engine.reset();
        assert!(engine
            .evaluate(&token_on, 3, true, &[snapshot(30, 70.0)], &market, &HashMap::new())
            .is_empty());
        let events = engine.evaluate(&token_on, 4, true, &[snapshot(40, 90.0)], &market, &HashMap::new());
        assert!(events.iter().any(|e| matches!(e, AlertEvent::TokenThreshold { .. })));

        // 行情总开关关闭时即使子项开启也不触发；恢复后按新基线正常触发
        let mut quotes = HashMap::new();
        quotes.insert("CRYPTO:BTC".to_string(), quote(100.0, 100.0, "2026-01-01 10:00:00"));
        let market_off = AlertConfig {
            token_alerts_enabled: false,
            token_threshold_enabled: false,
            token_delta_enabled: false,
            market_alerts_enabled: false,
            market_change_enabled: true,
            market_change_percent: 1.0,
            market_move_enabled: true,
            market_move_percent: 1.0,
            cooldown_secs: 60,
            ..Default::default()
        };
        assert!(!market_off.market_alerts_active());
        assert!(!market_off.any_enabled());
        let mut engine2 = AlertEngine::new();
        assert!(engine2.evaluate(&market_off, 10, true, &[], &market, &quotes).is_empty());
        quotes.insert("CRYPTO:BTC".to_string(), quote(110.0, 100.0, "2026-01-01 10:00:10"));
        assert!(engine2.evaluate(&market_off, 20, true, &[], &market, &quotes).is_empty());
        let mut market_on = market_off.clone();
        market_on.market_alerts_enabled = true;
        assert!(market_on.market_change_enabled && market_on.market_move_enabled);
        engine2.reset();
        quotes.insert("CRYPTO:BTC".to_string(), quote(100.0, 100.0, "2026-01-01 10:00:20"));
        assert!(engine2.evaluate(&market_on, 30, true, &[], &market, &quotes).is_empty());
        quotes.insert("CRYPTO:BTC".to_string(), quote(106.0, 100.0, "2026-01-01 10:00:30"));
        let events = engine2.evaluate(&market_on, 40, true, &[], &market, &quotes);
        assert!(events.iter().any(|e| matches!(e, AlertEvent::MarketChange { up: true, .. })));
        assert!(events.iter().any(|e| matches!(e, AlertEvent::MarketMove { up: true, .. })));
    }

    #[test]
    fn legacy_alert_config_infers_master_switches_and_explicit_values_roundtrip() {
        // 旧配置未写总开关但 Token 子项开启 -> 自动启用 Token 总开关
        let legacy_token: AlertConfig = toml::from_str("token_threshold_enabled = true\n").unwrap();
        assert!(legacy_token.token_alerts_enabled);
        assert!(!legacy_token.market_alerts_enabled);
        assert_eq!(legacy_token.token_threshold_percent, 85.0);

        // 旧配置未写总开关但行情子项开启 -> 自动启用行情总开关
        let legacy_market: AlertConfig = toml::from_str("market_move_enabled = true\n").unwrap();
        assert!(legacy_market.market_alerts_enabled);
        assert!(!legacy_market.token_alerts_enabled);

        // 旧配置全部关闭/仅有阈值但无子开关 -> 两个总开关均默认关闭
        let legacy_none: AlertConfig = toml::from_str("token_threshold_percent = 90.0\n").unwrap();
        assert!(!legacy_none.token_alerts_enabled);
        assert!(!legacy_none.market_alerts_enabled);

        // 显式总开关优先：false 抑制子项；true 允许无子项时保持总开关开启
        let explicit_off: AlertConfig =
            toml::from_str("token_alerts_enabled = false\ntoken_threshold_enabled = true\n").unwrap();
        assert!(!explicit_off.token_alerts_enabled);
        assert!(explicit_off.token_threshold_enabled);
        assert!(!explicit_off.token_alerts_active());
        let explicit_on: AlertConfig =
            toml::from_str("market_alerts_enabled = true\n").unwrap();
        assert!(explicit_on.market_alerts_enabled);
        assert!(!explicit_on.market_alerts_active());

        // 序列化往返保留显式总开关与子项配置
        let cfg = AlertConfig {
            token_alerts_enabled: false,
            token_threshold_enabled: true,
            market_alerts_enabled: true,
            market_change_enabled: false,
            ..Default::default()
        };
        let raw = toml::to_string(&cfg).unwrap();
        let parsed: AlertConfig = toml::from_str(&raw).unwrap();
        assert_eq!(parsed, cfg);
    }
}
