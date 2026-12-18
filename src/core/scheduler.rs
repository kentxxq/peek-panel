use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use super::market::{self, MarketConfig, Quote};

use crate::core::config::AppConfig;
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::providers::{QuotaProvider, build_providers};

/// 手动刷新额度轮次超时（超时未结束的数据源按失败计入本轮）
pub const MANUAL_PROVIDER_REFRESH_TIMEOUT: Duration = Duration::from_secs(30);
/// 手动刷新行情轮次超时（超时未结束的标的按失败计入本轮）
pub const MANUAL_MARKET_REFRESH_TIMEOUT: Duration = Duration::from_secs(15);

/// 手动立即刷新轮次的最终结果
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefreshRoundOutcome {
    AllSucceeded { success: usize },
    Partial { success: usize, failed: usize },
    AllFailed { failed: usize },
    NoTargets,
}

/// 启动或复用一次手动刷新轮次的结果
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ManualRefreshStart {
    NoTargets,
    Started(u64),
    AlreadyInProgress(u64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RoundItemState {
    Pending,
    Running,
    Success,
    Failed,
}

impl RoundItemState {
    fn is_terminal(self) -> bool {
        matches!(self, Self::Success | Self::Failed)
    }
}

struct RefreshRound {
    id: u64,
    started_at: Instant,
    items: HashMap<String, RoundItemState>,
}

#[derive(Default)]
struct RefreshState {
    next_id: u64,
    provider_round: Option<RefreshRound>,
    market_round: Option<RefreshRound>,
    outcomes: HashMap<u64, RefreshRoundOutcome>,
}

fn outcome_from_states<'a>(states: impl Iterator<Item = &'a RoundItemState>) -> RefreshRoundOutcome {
    let mut success = 0usize;
    let mut failed = 0usize;
    for state in states {
        match state {
            RoundItemState::Success => success += 1,
            RoundItemState::Failed => failed += 1,
            RoundItemState::Pending | RoundItemState::Running => {}
        }
    }
    if success == 0 && failed == 0 {
        RefreshRoundOutcome::NoTargets
    } else if failed == 0 {
        RefreshRoundOutcome::AllSucceeded { success }
    } else if success == 0 {
        RefreshRoundOutcome::AllFailed { failed }
    } else {
        RefreshRoundOutcome::Partial { success, failed }
    }
}

impl RefreshState {
    fn record_outcome(&mut self, round_id: u64, outcome: RefreshRoundOutcome) {
        self.outcomes.insert(round_id, outcome);
        if self.outcomes.len() > 32
            && let Some(oldest) = self.outcomes.keys().min().copied()
        {
            self.outcomes.remove(&oldest);
        }
    }

    fn expire(&mut self, now: Instant) {
        if let Some(mut round) = self.provider_round.take() {
            if now.saturating_duration_since(round.started_at) >= MANUAL_PROVIDER_REFRESH_TIMEOUT {
                for state in round.items.values_mut() {
                    if !state.is_terminal() {
                        *state = RoundItemState::Failed;
                    }
                }
                let outcome = outcome_from_states(round.items.values());
                self.record_outcome(round.id, outcome);
            } else {
                self.provider_round = Some(round);
            }
        }
        if let Some(mut round) = self.market_round.take() {
            if now.saturating_duration_since(round.started_at) >= MANUAL_MARKET_REFRESH_TIMEOUT {
                for state in round.items.values_mut() {
                    if !state.is_terminal() {
                        *state = RoundItemState::Failed;
                    }
                }
                let outcome = outcome_from_states(round.items.values());
                self.record_outcome(round.id, outcome);
            } else {
                self.market_round = Some(round);
            }
        }
    }

    fn next_round_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        self.next_id
    }
}

/// 跨线程共享的快照仓库（支持配置热重载后无缝更新数据源列表）
pub struct SnapshotStore {
    order: RwLock<Vec<String>>,
    snapshots: RwLock<HashMap<String, QuotaSnapshot>>,
    version: AtomicU64,
    refresh_tx: watch::Sender<u64>,
    refresh_state: Mutex<RefreshState>,
    reload_notify: Notify,
    pub market: watch::Sender<MarketConfig>,
    pub market_refresh: Notify,
    quotes: RwLock<HashMap<String, Quote>>,
    pub runtime: std::sync::OnceLock<tokio::runtime::Handle>,
}

impl SnapshotStore {
    pub fn new(providers: &[Box<dyn QuotaProvider>]) -> Arc<Self> {
        let (refresh_tx, _) = watch::channel(0u64);
        let store = Arc::new(Self {
            order: RwLock::new(Vec::new()),
            snapshots: RwLock::new(HashMap::new()),
            version: AtomicU64::new(1),
            refresh_tx,
            refresh_state: Mutex::new(RefreshState::default()),
            reload_notify: Notify::new(),
            market: watch::channel(MarketConfig::default()).0,
            market_refresh: Notify::new(),
            quotes: Default::default(),
            runtime: Default::default(),
        });
        store.reset_providers(providers);
        store
    }

    pub fn reset_providers(&self, providers: &[Box<dyn QuotaProvider>]) {
        let mut order = Vec::with_capacity(providers.len());
        let mut map = HashMap::with_capacity(providers.len());
        let existing = self
            .snapshots
            .read()
            .map(|g| g.clone())
            .unwrap_or_default();

        for p in providers {
            let id = p.id().to_string();
            order.push(id.clone());
            if let Some(prev) = existing.get(&id) {
                map.insert(id, prev.clone());
            } else {
                map.insert(
                    id.clone(),
                    QuotaSnapshot {
                        provider_id: id,
                        display_name: p.display_name().to_string(),
                        status: ProviderStatus::Ok,
                        primary: None,
                        windows: Vec::new(),
                        plan: None,
                        updated_at: 0,
                    },
                );
            }
        }

        if let Ok(mut g) = self.order.write() {
            *g = order.clone();
        }
        if let Ok(mut g) = self.snapshots.write() {
            *g = map;
        }
        self.reconcile_provider_round(&order);
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn update(&self, mut snapshot: QuotaSnapshot) {
        if let Ok(mut guard) = self.snapshots.write() {
            // 失败且本次无数据时保留同源上一份可展示数据与更新时间，仅更新失败状态
            if !matches!(snapshot.status, ProviderStatus::Ok)
                && snapshot.windows.is_empty()
                && snapshot.primary.is_none()
                && let Some(prev) = guard.get(&snapshot.provider_id)
                && (!prev.windows.is_empty() || prev.primary.is_some())
            {
                snapshot.primary = prev.primary.clone();
                snapshot.windows = prev.windows.clone();
                snapshot.plan = prev.plan.clone();
                snapshot.updated_at = prev.updated_at;
            }
            guard.insert(snapshot.provider_id.clone(), snapshot);
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn quotes(&self) -> HashMap<String, Quote> {
        self.quotes.read().unwrap().clone()
    }

    pub fn publish_market(&self, quotes: HashMap<String, Quote>) {
        *self.quotes.write().unwrap() = quotes;
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Acquire)
    }

    pub fn list(&self) -> Vec<QuotaSnapshot> {
        let Ok(order) = self.order.read() else {
            return Vec::new();
        };
        let Ok(guard) = self.snapshots.read() else {
            return Vec::new();
        };
        order
            .iter()
            .filter_map(|id| guard.get(id).cloned())
            .collect()
    }

    /// 触发立即全量刷新（静默入口，如托盘菜单；仍按手动轮次表驱动全部启用数据源）
    pub fn trigger_refresh(&self) {
        let _ = self.start_provider_refresh();
    }

    /// 开始或复用手动额度刷新轮次，等待本轮全部启用数据源结束
    pub fn start_provider_refresh(&self) -> ManualRefreshStart {
        let targets = self
            .order
            .read()
            .map(|order| order.clone())
            .unwrap_or_default();
        let now = Instant::now();
        let start = {
            let mut state = self
                .refresh_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.expire(now);
            if let Some(round) = &state.provider_round {
                ManualRefreshStart::AlreadyInProgress(round.id)
            } else if targets.is_empty() {
                ManualRefreshStart::NoTargets
            } else {
                let id = state.next_round_id();
                let items = targets
                    .into_iter()
                    .map(|id| (id, RoundItemState::Pending))
                    .collect();
                state.provider_round = Some(RefreshRound {
                    id,
                    started_at: now,
                    items,
                });
                ManualRefreshStart::Started(id)
            }
        };
        self.refresh_tx.send_modify(|version| {
            *version = version.wrapping_add(1);
        });
        start
    }

    /// 取出并清除指定额度刷新轮次的最终结果（超时在此按失败收敛）
    pub fn take_provider_refresh_outcome(&self, round_id: u64) -> Option<RefreshRoundOutcome> {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        state.outcomes.remove(&round_id)
    }

    fn reconcile_provider_round(&self, enabled_ids: &[String]) {
        let now = Instant::now();
        {
            let mut state = self
                .refresh_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.expire(now);
            if let Some(mut round) = state.provider_round.take() {
                let enabled: HashSet<&str> = enabled_ids.iter().map(String::as_str).collect();
                round.items.retain(|id, _| enabled.contains(id.as_str()));
                for id in enabled_ids {
                    round
                        .items
                        .entry(id.clone())
                        .or_insert(RoundItemState::Pending);
                }
                for item in round.items.values_mut() {
                    if *item == RoundItemState::Running {
                        *item = RoundItemState::Pending;
                    }
                }
                if round.items.values().all(|item| item.is_terminal()) {
                    let outcome = outcome_from_states(round.items.values());
                    state.record_outcome(round.id, outcome);
                } else {
                    state.provider_round = Some(round);
                }
            }
        }
        self.refresh_tx.send_modify(|version| {
            *version = version.wrapping_add(1);
        });
    }

    fn begin_provider_fetch(&self, provider_id: &str) -> Option<u64> {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        let round = state.provider_round.as_mut()?;
        let item = round.items.get_mut(provider_id)?;
        if *item == RoundItemState::Pending {
            *item = RoundItemState::Running;
            Some(round.id)
        } else {
            None
        }
    }

    fn provider_needs_round_fetch(&self, provider_id: &str) -> bool {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        state.provider_round.as_ref().is_some_and(|round| {
            matches!(
                round.items.get(provider_id),
                Some(RoundItemState::Pending)
            )
        })
    }

    fn finish_provider_round(&self, round_id: u64, provider_id: &str, success: bool) {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        let Some(mut round) = state.provider_round.take() else {
            return;
        };
        if round.id != round_id {
            state.provider_round = Some(round);
            return;
        }
        if let Some(item) = round.items.get_mut(provider_id)
            && !item.is_terminal()
        {
            *item = if success {
                RoundItemState::Success
            } else {
                RoundItemState::Failed
            };
        }
        if round.items.values().all(|item| item.is_terminal()) {
            let outcome = outcome_from_states(round.items.values());
            state.record_outcome(round.id, outcome);
        } else {
            state.provider_round = Some(round);
        }
    }

    /// 开始或复用手动行情刷新轮次，等待本轮全部可刷新行情标的结束
    pub fn start_market_refresh(&self) -> ManualRefreshStart {
        let cfg = self.market.borrow().clone();
        let targets = market::refreshable_symbols(&cfg);
        let now = Instant::now();
        let start = {
            let mut state = self
                .refresh_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.expire(now);
            if let Some(round) = &state.market_round {
                ManualRefreshStart::AlreadyInProgress(round.id)
            } else if targets.is_empty() {
                ManualRefreshStart::NoTargets
            } else {
                let id = state.next_round_id();
                let items = targets
                    .into_iter()
                    .map(|symbol| (symbol, RoundItemState::Pending))
                    .collect();
                state.market_round = Some(RefreshRound {
                    id,
                    started_at: now,
                    items,
                });
                ManualRefreshStart::Started(id)
            }
        };
        self.market_refresh.notify_one();
        start
    }

    /// 行情轮询认领当前待执行的手动行情轮次
    pub(crate) fn claim_market_round(&self) -> Option<u64> {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        let mut round = state.market_round.take()?;
        let mut any = false;
        for item in round.items.values_mut() {
            if !item.is_terminal() {
                *item = RoundItemState::Running;
                any = true;
            }
        }
        if any {
            let id = round.id;
            state.market_round = Some(round);
            Some(id)
        } else {
            let outcome = outcome_from_states(round.items.values());
            state.record_outcome(round.id, outcome);
            None
        }
    }

    /// 行情本轮批次结束，按标的成败结算并只在整轮结束时产出一次结果
    pub(crate) fn finish_market_round(&self, round_id: u64, success_symbols: &HashSet<String>) {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        let Some(mut round) = state.market_round.take() else {
            return;
        };
        if round.id != round_id {
            state.market_round = Some(round);
            return;
        }
        for (symbol, item) in round.items.iter_mut() {
            if !item.is_terminal() {
                *item = if success_symbols.contains(symbol) {
                    RoundItemState::Success
                } else {
                    RoundItemState::Failed
                };
            }
        }
        if round.items.values().all(|item| item.is_terminal()) {
            let outcome = outcome_from_states(round.items.values());
            state.record_outcome(round.id, outcome);
        } else {
            state.market_round = Some(round);
        }
    }

    /// 取出并清除指定行情刷新轮次的最终结果（超时在此按失败收敛）
    pub fn take_market_refresh_outcome(&self, round_id: u64) -> Option<RefreshRoundOutcome> {
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(Instant::now());
        state.outcomes.remove(&round_id)
    }

    pub(crate) fn reconcile_market_round(&self, cfg: &MarketConfig) {
        let targets = market::refreshable_symbols(cfg);
        let now = Instant::now();
        let mut state = self
            .refresh_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.expire(now);
        if let Some(mut round) = state.market_round.take() {
            let target_set: HashSet<String> = targets.into_iter().collect();
            round.items.retain(|symbol, _| target_set.contains(symbol));
            for symbol in target_set {
                round
                    .items
                    .entry(symbol)
                    .or_insert(RoundItemState::Pending);
            }
            for item in round.items.values_mut() {
                if *item == RoundItemState::Running {
                    *item = RoundItemState::Pending;
                }
            }
            if round.items.values().all(|item| item.is_terminal()) {
                let outcome = outcome_from_states(round.items.values());
                state.record_outcome(round.id, outcome);
            } else {
                state.market_round = Some(round);
            }
        }
    }

    /// 触发从磁盘重新加载 config.toml 中的数据源列表
    pub fn trigger_reload(&self) {
        self.reload_notify.notify_waiters();
    }

    /// 获取全部有效数据源在指定主指标模式下的最高已用百分比（用于边条色标与托盘图标）
    #[cfg(target_os = "windows")]
    pub fn peak_used_percent_for(&self, mode: PrimaryMetricMode) -> u8 {
        self.list()
            .into_iter()
            .filter_map(|s| s.select_primary(mode).map(|w| w.used_percent))
            .fold(0.0_f32, f32::max)
            .round()
            .clamp(0.0, 100.0) as u8
    }

    /// 获取全部有效数据源中的最高已用百分比（默认按 Highest 模式）
    #[allow(dead_code)]
    pub fn peak_used_percent(&self) -> f32 {
        self.list()
            .into_iter()
            .filter_map(|s| s.select_primary(PrimaryMetricMode::Highest).map(|w| w.used_percent))
            .fold(0.0_f32, f32::max)
    }
}

/// 启动后台 Tokio 轮询运行时（带 429 指数退避与 config.toml 热重载）
pub fn start_scheduler(
    config: AppConfig,
    on_market_reload: impl Fn(MarketConfig) + Send + 'static,
) -> Arc<SnapshotStore> {
    let initial = build_providers(&config.providers);
    let store = SnapshotStore::new(&initial);
    store.market.send_replace(config.market);
    let store_bg = Arc::clone(&store);

    std::thread::Builder::new()
        .name("peek-panel-scheduler".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            else {
                return;
            };

            rt.block_on(async move {
                let _ = store_bg.runtime.set(tokio::runtime::Handle::current());
                tokio::spawn(market::run(store_bg.clone(), store_bg.market.subscribe()));
                let mut provider_config = config.providers;
                let config_path = AppConfig::config_path();
                let mut last_mtime = std::fs::metadata(&config_path)
                    .and_then(|m| m.modified())
                    .ok();

                let spawn_providers = |providers: Vec<Box<dyn QuotaProvider>>| {
                    providers.into_iter().map(|provider| {
                        tokio::spawn(run_provider_loop(provider, store_bg.clone()))
                    }).collect::<Vec<_>>()
                };
                let mut handles = spawn_providers(initial);
                loop {
                    let explicit = tokio::select! {
                        _ = store_bg.reload_notify.notified() => true,
                        _ = tokio::time::sleep(Duration::from_secs(5)) => false,
                    };
                    let mtime = std::fs::metadata(&config_path).and_then(|m| m.modified()).ok();
                    if !explicit && (mtime.is_none() || mtime == last_mtime) { continue; }
                    // 写入过程中的不完整文件留待下一轮读取，避免覆盖用户配置。
                    let Some(reloaded) = std::fs::read_to_string(&config_path).ok()
                        .and_then(|raw| toml::from_str::<AppConfig>(&raw).ok()) else { continue };
                    last_mtime = mtime;
                    if *store_bg.market.borrow() != reloaded.market {
                        on_market_reload(reloaded.market.clone());
                        store_bg.market.send_replace(reloaded.market);
                    }
                    if provider_config == reloaded.providers { continue; }
                    provider_config = reloaded.providers;
                    for h in handles { h.abort(); }
                    let providers = build_providers(&provider_config);
                    let enabled_ids = providers.iter().map(|p| p.id()).collect::<Vec<_>>().join(",");
                    logging::info(format!("config reload file={} providers=[{}]", config_path.display(), enabled_ids));
                    store_bg.reset_providers(&providers);
                    handles = spawn_providers(providers);
                }
            });
        })
        .ok();

    store
}

async fn run_provider_loop(provider: Box<dyn QuotaProvider>, store: Arc<SnapshotStore>) {
    let base_interval = Duration::from_secs(provider.poll_interval_secs());
    let mut backoff_factor: u32 = 1;
    let mut refresh_rx = store.refresh_tx.subscribe();

    loop {
        let provider_id = provider.id().to_string();
        let round_id = store.begin_provider_fetch(&provider_id);
        let start = Instant::now();
        let snapshot = provider.fetch().await;
        let elapsed_ms = start.elapsed().as_millis();
        log_poll_result(&provider_id, &snapshot, elapsed_ms);
        let is_rate_limited = matches!(snapshot.status, ProviderStatus::RateLimited);
        let success = matches!(snapshot.status, ProviderStatus::Ok);
        store.update(snapshot);
        if let Some(round_id) = round_id {
            store.finish_provider_round(round_id, &provider_id, success);
        }

        if is_rate_limited {
            backoff_factor = (backoff_factor * 2).min(8);
        } else {
            backoff_factor = 1;
        }

        let wait = base_interval
            .saturating_mul(backoff_factor)
            .saturating_sub(start.elapsed());

        // 先标记已消费全部刷新信号，再检查手动轮次是否需要本数据源补抓，
        // 避免在 check 与 select 之间丢失唤醒。
        let _ = refresh_rx.borrow_and_update();
        if store.provider_needs_round_fetch(&provider_id) {
            continue;
        }
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = refresh_rx.changed() => {}
        }
    }
}

/// 单行记录每次轮询结果：成功附主指标与窗口摘要，失败附完整错误原因
fn log_poll_result(provider_id: &str, snapshot: &QuotaSnapshot, elapsed_ms: u128) {
    let status_label = match &snapshot.status {
        ProviderStatus::Ok => "ok",
        ProviderStatus::AuthMissing => "auth_missing",
        ProviderStatus::RateLimited => "rate_limited",
        ProviderStatus::Error(_) => "error",
    };
    let mut line = format!(
        "poll provider={provider_id} status={status_label} elapsed_ms={elapsed_ms}"
    );

    if matches!(snapshot.status, ProviderStatus::Ok) {
        let primary_pct = snapshot
            .primary
            .as_ref()
            .map(|w| w.used_percent)
            .map(|p| format!("{p:.1}"))
            .unwrap_or_else(|| "none".to_string());
        let windows_summary = snapshot
            .windows
            .iter()
            .map(|w| format!("{}={:.1}%", w.id, w.used_percent))
            .collect::<Vec<_>>()
            .join(",");
        line.push_str(&format!(
            " primary_used_percent={primary_pct} windows={}",
            snapshot.windows.len()
        ));
        if !snapshot.windows.is_empty() {
            line.push_str(&format!(" [{windows_summary}]"));
        }
        logging::info(line);
    } else {
        if let ProviderStatus::Error(reason) = &snapshot.status {
            line.push_str(&format!(" error={reason}"));
        }
        logging::warn(line);
    }
}
