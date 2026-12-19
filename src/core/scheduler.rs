use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use super::alerts::{self, AlertConfig, AlertEvent};
use super::custom::{self, CustomConfig, CustomSnapshot};
use super::market::{self, MarketConfig, Quote};
use super::novel::{NovelConfig, NovelReader, NovelView, use_taskbar_fit};
use super::work::{self, WorkCalendar, WorkConfig, WorkSnapshot};

use crate::core::config::{AppConfig, BossKeyConfig};
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::providers::{QuotaProvider, build_providers};

/// 内容布局统计范围（面板/悬停卡片 vs Windows 任务栏）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentScope {
    Panel,
    Taskbar,
}

/// 四数据源当前可展示项统计（供空态判定、布局指纹与高度估算复用）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ContentLayoutInfo {
    pub tokens_rows: usize,
    pub market_rows: usize,
    pub novel_chars: usize,
    pub custom_rows: usize,
    pub custom_chars: usize,
    pub work_panel: bool,
    pub work_earned: bool,
    pub work_taskbar: bool,
    pub latest_updated_at: i64,
}

impl ContentLayoutInfo {
    pub fn is_empty(&self) -> bool {
        self.tokens_rows == 0
            && self.market_rows == 0
            && self.novel_chars == 0
            && self.custom_rows == 0
    }
}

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
    tokens_enabled: AtomicBool,
    pub market: watch::Sender<MarketConfig>,
    pub market_refresh: Notify,
    quotes: RwLock<HashMap<String, Quote>>,
    pub custom: watch::Sender<CustomConfig>,
    custom_snapshots: RwLock<Vec<CustomSnapshot>>,
    pub alerts: watch::Sender<AlertConfig>,
    alert_events: Mutex<VecDeque<AlertEvent>>,
    pub boss_key: watch::Sender<BossKeyConfig>,
    pub novel: watch::Sender<NovelConfig>,
    novel_reader: Mutex<NovelReader>,
    novel_turn_epoch: AtomicU64,
    pub work: watch::Sender<WorkConfig>,
    work_calendar: RwLock<WorkCalendar>,
    pub runtime: std::sync::OnceLock<tokio::runtime::Handle>,
}

impl SnapshotStore {
    pub fn new(providers: &[Box<dyn QuotaProvider>]) -> Arc<Self> {
        let novel_progress_path = AppConfig::config_path()
            .parent()
            .map(|dir| dir.join("novel-progress.json"))
            .unwrap_or_else(|| std::path::PathBuf::from("novel-progress.json"));
        Self::with_novel_progress_path(novel_progress_path, providers)
    }

    fn with_novel_progress_path(
        novel_progress_path: std::path::PathBuf,
        providers: &[Box<dyn QuotaProvider>],
    ) -> Arc<Self> {
        let (refresh_tx, _) = watch::channel(0u64);
        let store = Arc::new(Self {
            order: RwLock::new(Vec::new()),
            snapshots: RwLock::new(HashMap::new()),
            version: AtomicU64::new(1),
            refresh_tx,
            refresh_state: Mutex::new(RefreshState::default()),
            reload_notify: Notify::new(),
            tokens_enabled: AtomicBool::new(true),
            market: watch::channel(MarketConfig::default()).0,
            market_refresh: Notify::new(),
            quotes: Default::default(),
            custom: watch::channel(CustomConfig::default()).0,
            custom_snapshots: RwLock::new(Vec::new()),
            alerts: watch::channel(AlertConfig::default()).0,
            alert_events: Mutex::new(VecDeque::new()),
            boss_key: watch::channel(BossKeyConfig::default()).0,
            novel: watch::channel(NovelConfig::default()).0,
            novel_reader: Mutex::new(NovelReader::new(novel_progress_path)),
            novel_turn_epoch: AtomicU64::new(0),
            work: watch::channel(WorkConfig::default()).0,
            work_calendar: RwLock::new(work::load_calendar(&work::holiday_cache_path())),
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
        crate::providers::sort_quota_windows(&mut snapshot.windows);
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

    pub fn tokens_enabled(&self) -> bool {
        self.tokens_enabled.load(Ordering::Acquire)
    }

    pub fn set_tokens_enabled(&self, enabled: bool) {
        if self.tokens_enabled.swap(enabled, Ordering::AcqRel) != enabled {
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    /// 后台告警引擎产生的事件入队，由常驻通知宿主消费并投递系统通知
    pub fn push_alert_event(&self, event: AlertEvent) {
        if let Ok(mut queue) = self.alert_events.lock() {
            if queue.len() >= 32 {
                queue.pop_front();
            }
            queue.push_back(event);
        }
    }

    /// 取出并清空待投递的告警事件（先进先出）
    pub fn take_alert_events(&self) -> Vec<AlertEvent> {
        self.alert_events
            .lock()
            .map(|mut queue| queue.drain(..).collect())
            .unwrap_or_default()
    }

    pub fn custom_snapshots(&self) -> Vec<CustomSnapshot> {
        self.custom_snapshots
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    /// 合并自定义源快照：失败且本次无值时保留同源旧值与更新时间，仅更新失败状态
    pub fn update_custom(&self, mut snapshot: CustomSnapshot) {
        if let Ok(mut guard) = self.custom_snapshots.write() {
            if !matches!(snapshot.status, ProviderStatus::Ok)
                && snapshot.value.is_none()
                && let Some(prev) = guard.iter_mut().find(|s| s.source_id == snapshot.source_id)
            {
                if prev.value.is_some() {
                    snapshot.value = prev.value.clone();
                    snapshot.updated_at = prev.updated_at;
                }
                *prev = snapshot;
            } else if let Some(prev) = guard.iter_mut().find(|s| s.source_id == snapshot.source_id) {
                *prev = snapshot;
            } else {
                guard.push(snapshot);
            }
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    /// 按配置同步自定义源列表顺序与启停，保留同 id 历史快照
    pub fn reconcile_custom(&self, cfg: &CustomConfig) {
        let mut next: Vec<CustomSnapshot> = Vec::new();
        if cfg.enabled {
            let existing = self.custom_snapshots();
            for source in cfg.sources.iter().filter(|source| source.enabled) {
                if let Some(prev) = existing.iter().find(|s| s.source_id == source.id) {
                    let mut kept = prev.clone();
                    kept.display_name = source.display_name();
                    next.push(kept);
                } else {
                    next.push(CustomSnapshot {
                        source_id: source.id.clone(),
                        display_name: source.display_name(),
                        status: ProviderStatus::Ok,
                        value: None,
                        updated_at: 0,
                    });
                }
            }
        }
        if let Ok(mut guard) = self.custom_snapshots.write() {
            if *guard != next {
                *guard = next;
                drop(guard);
                self.version.fetch_add(1, Ordering::Release);
            }
        }
    }

    pub fn novel_view(&self) -> NovelView {
        let cfg = self.novel.borrow().clone();
        self.novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .view(&cfg)
    }

    /// 返回从当前 char_offset 起最多 max_chars 字的任务栏候选文本（规范连续空白）
    pub fn novel_candidate_slice(&self, max_chars: usize) -> Option<(usize, String)> {
        self.novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .candidate_slice(max_chars)
    }

    /// 任务栏基于真实 DirectWrite 测量上报当前页精确字符数；值变化时递增版本刷新面板与任务栏
    pub fn report_novel_taskbar_fit(&self, char_offset: usize, fitted_chars: usize) -> bool {
        let changed = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .report_taskbar_fit(char_offset, fitted_chars);
        if changed {
            self.version.fetch_add(1, Ordering::Release);
        }
        changed
    }

    /// 应用小说配置（路径切换时刷盘旧书进度并按进度 JSON 恢复新书）
    pub fn apply_novel_config(&self, cfg: NovelConfig) {
        {
            let mut reader = self
                .novel_reader
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            reader.apply_config(&cfg);
        }
        self.novel.send_replace(cfg);
        self.novel_turn_epoch.fetch_add(1, Ordering::AcqRel);
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn novel_next_page(&self) -> bool {
        let cfg = self.novel.borrow().clone();
        if !cfg.enabled {
            return false;
        }
        let use_fit = use_taskbar_fit(&cfg);
        let turned = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .next_page_with_fit(use_fit);
        if turned {
            self.novel_turn_epoch.fetch_add(1, Ordering::AcqRel);
            self.version.fetch_add(1, Ordering::Release);
        }
        turned
    }

    pub fn novel_prev_page(&self) -> bool {
        let cfg = self.novel.borrow().clone();
        if !cfg.enabled {
            return false;
        }
        let turned = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .prev_page();
        if turned {
            self.novel_turn_epoch.fetch_add(1, Ordering::AcqRel);
            self.version.fetch_add(1, Ordering::Release);
        }
        turned
    }

    pub fn novel_turn_epoch(&self) -> u64 {
        self.novel_turn_epoch.load(Ordering::Acquire)
    }

    pub fn flush_novel_progress(&self) {
        let _ = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flush();
    }

    fn flush_novel_progress_if_due(&self) {
        let _ = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .flush_if_due();
    }

    pub fn work_calendar_snapshot(&self) -> WorkCalendar {
        self.work_calendar
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// 写入更新后的节假日缓存（仅本地）并递增版本刷新展示
    pub fn apply_work_calendar(&self, calendar: WorkCalendar) {
        {
            let mut guard = self
                .work_calendar
                .write()
                .unwrap_or_else(|e| e.into_inner());
            if *guard == calendar {
                return;
            }
            *guard = calendar;
        }
        self.version.fetch_add(1, Ordering::Release);
    }

    pub fn apply_work_config(&self, cfg: WorkConfig) {
        let changed = *self.work.borrow() != cfg;
        self.work.send_replace(cfg);
        if changed {
            self.version.fetch_add(1, Ordering::Release);
        }
    }

    pub fn work_snapshot_now(&self) -> WorkSnapshot {
        let cfg = self.work.borrow().clone();
        let calendar = self
            .work_calendar
            .read()
            .unwrap_or_else(|e| e.into_inner());
        work::compute_snapshot(&cfg, &calendar, chrono::Local::now())
    }

    pub fn today_earned_now(&self) -> Option<f64> {
        let cfg = self.work.borrow().clone();
        let calendar = self
            .work_calendar
            .read()
            .unwrap_or_else(|e| e.into_inner());
        work::compute_today_earned(&cfg, &calendar, chrono::Local::now())
    }

    /// 统计当前范围下数据源与打工人组件的可展示项（空态、布局指纹与高度估算共用）
    pub fn content_layout(&self, scope: ContentScope) -> ContentLayoutInfo {
        let snapshots = self.list();
        let tokens_rows = if self.tokens_enabled() {
            if scope == ContentScope::Taskbar {
                snapshots.len()
            } else {
                snapshots.len()
            }
        } else {
            0
        };
        let market_cfg = self.market.borrow().clone();
        let market_rows = if market_cfg.enabled {
            match scope {
                ContentScope::Panel => market_cfg.watchlist.len(),
                ContentScope::Taskbar => market_cfg.watchlist.iter().filter(|s| s.taskbar).count(),
            }
        } else {
            0
        };
        let custom_cfg = self.custom.borrow().clone();
        let custom_srcs: Vec<&custom::CustomSourceConfig> = if custom_cfg.enabled {
            custom_cfg
                .sources
                .iter()
                .filter(|s| s.enabled && (scope == ContentScope::Panel || s.taskbar))
                .collect()
        } else {
            Vec::new()
        };
        let custom_rows = custom_srcs.len();
        let custom_snaps = self.custom_snapshots();
        let custom_chars = custom_srcs
            .iter()
            .map(|source| {
                let value_chars = custom_snaps
                    .iter()
                    .find(|snap| snap.source_id == source.id)
                    .and_then(|snap| snap.value.as_deref())
                    .map(|v| v.chars().count())
                    .unwrap_or(1);
                value_chars + source.prefix.chars().count() + source.suffix.chars().count()
            })
            .sum();
        let novel_cfg = self.novel.borrow().clone();
        let reader = self
            .novel_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let view = reader.view(&novel_cfg);
        let novel_chars = view
            .visible_text(scope == ContentScope::Taskbar)
            .map(|text| text.chars().count())
            .unwrap_or(0);
        let work_cfg = self.work.borrow().clone();
        let latest_updated_at = snapshots
            .iter()
            .map(|s| s.updated_at)
            .chain(custom_snaps.iter().map(|s| s.updated_at))
            .max()
            .unwrap_or(0);
        ContentLayoutInfo {
            tokens_rows,
            market_rows,
            novel_chars,
            custom_rows,
            custom_chars,
            work_panel: scope == ContentScope::Panel && work_cfg.show_in_panel,
            work_earned: scope == ContentScope::Panel && work_cfg.earned_visible_on_panel(),
            work_taskbar: scope == ContentScope::Taskbar && work_cfg.show_in_taskbar,
            latest_updated_at,
        }
    }

    #[allow(dead_code)]
    pub fn content_is_empty(&self, scope: ContentScope) -> bool {
        self.content_layout(scope).is_empty()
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

    /// 获取全部有效 Token 数据源在指定主指标模式下的最高已用百分比；无有效百分比或总开关关闭时返回 None
    pub fn peak_used_percent_opt_for(&self, mode: PrimaryMetricMode) -> Option<u8> {
        if !self.tokens_enabled() {
            return None;
        }
        let mut peak: Option<f32> = None;
        for snapshot in self.list() {
            if let Some(window) = snapshot.select_primary(mode) {
                peak = Some(peak.map_or(window.used_percent, |cur| cur.max(window.used_percent)));
            }
        }
        peak.map(|value| value.round().clamp(0.0, 100.0) as u8)
    }

    /// 获取全部有效数据源在指定主指标模式下的最高已用百分比（无数据时回退 0）
    #[cfg(target_os = "windows")]
    #[allow(dead_code)]
    pub fn peak_used_percent_for(&self, mode: PrimaryMetricMode) -> u8 {
        self.peak_used_percent_opt_for(mode).unwrap_or(0)
    }

    /// 获取全部有效数据源中的最高已用百分比（默认按 Highest 模式）
    #[allow(dead_code)]
    pub fn peak_used_percent(&self) -> f32 {
        self.peak_used_percent_opt_for(PrimaryMetricMode::Highest)
            .map(|value| value as f32)
            .unwrap_or(0.0)
    }
}

/// 启动后台 Tokio 轮询运行时（带 429 指数退避、四数据源与 config.toml 热重载）
pub fn start_scheduler(
    config: AppConfig,
    on_market_reload: impl Fn(MarketConfig) + Send + 'static,
    on_novel_reload: impl Fn(NovelConfig) + Send + 'static,
    on_custom_reload: impl Fn(CustomConfig) + Send + 'static,
    on_boss_key_reload: impl Fn(BossKeyConfig) + Send + 'static,
    on_work_reload: impl Fn(WorkConfig) + Send + 'static,
) -> Arc<SnapshotStore> {
    let initial = if config.tokens.enabled {
        build_providers(&config.providers)
    } else {
        Vec::new()
    };
    let store = SnapshotStore::new(&initial);
    store.set_tokens_enabled(config.tokens.enabled);
    store.market.send_replace(config.market.clone());
    store.custom.send_replace(config.custom.clone());
    store.alerts.send_replace(config.alerts.clone());
    store.boss_key.send_replace(config.boss_key.clone());
    store.apply_novel_config(config.novel.clone());
    store.work.send_replace(config.work.clone());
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
                tokio::spawn(custom::run(store_bg.clone(), store_bg.custom.subscribe()));
                tokio::spawn(alerts::run(store_bg.clone(), store_bg.alerts.subscribe()));
                tokio::spawn(work::run(store_bg.clone(), store_bg.work.subscribe()));
                tokio::spawn(run_novel_auto_loop(store_bg.clone()));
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
                    let current_market = store_bg.market.borrow().clone();
                    if current_market != reloaded.market {
                        on_market_reload(reloaded.market.clone());
                        store_bg.market.send_replace(reloaded.market);
                    }
                    let current_novel = store_bg.novel.borrow().clone();
                    if current_novel != reloaded.novel {
                        on_novel_reload(reloaded.novel.clone());
                        store_bg.apply_novel_config(reloaded.novel);
                    }
                    let current_custom = store_bg.custom.borrow().clone();
                    if current_custom != reloaded.custom {
                        on_custom_reload(reloaded.custom.clone());
                        store_bg.custom.send_replace(reloaded.custom);
                    }
                    let current_alerts = store_bg.alerts.borrow().clone();
                    if current_alerts != reloaded.alerts {
                        store_bg.alerts.send_replace(reloaded.alerts);
                    }
                    let current_boss = store_bg.boss_key.borrow().clone();
                    if current_boss != reloaded.boss_key {
                        on_boss_key_reload(reloaded.boss_key.clone());
                        store_bg.boss_key.send_replace(reloaded.boss_key);
                    }
                    let current_work = store_bg.work.borrow().clone();
                    if current_work != reloaded.work {
                        on_work_reload(reloaded.work.clone());
                        store_bg.apply_work_config(reloaded.work.clone());
                    }
                    let tokens_was = store_bg.tokens_enabled();
                    if provider_config == reloaded.providers && tokens_was == reloaded.tokens.enabled {
                        continue;
                    }
                    provider_config = reloaded.providers;
                    for h in handles { h.abort(); }
                    store_bg.set_tokens_enabled(reloaded.tokens.enabled);
                    let providers = if reloaded.tokens.enabled {
                        build_providers(&provider_config)
                    } else {
                        Vec::new()
                    };
                    let enabled_ids = providers.iter().map(|p| p.id()).collect::<Vec<_>>().join(",");
                    logging::info(format!(
                        "config reload file={} tokens_enabled={} providers=[{}]",
                        config_path.display(),
                        reloaded.tokens.enabled,
                        enabled_ids
                    ));
                    store_bg.reset_providers(&providers);
                    handles = spawn_providers(providers);
                }
            });
        })
        .ok();

    store
}

/// 小说定时自动翻页与进度防抖落盘循环：手动翻页/配置变化重置计时，书末自动停止
async fn run_novel_auto_loop(store: Arc<SnapshotStore>) {
    let mut last_epoch = store.novel_turn_epoch();
    let mut last_turn = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        let cfg = store.novel.borrow().clone();
        let epoch = store.novel_turn_epoch();
        if epoch != last_epoch {
            last_epoch = epoch;
            last_turn = Instant::now();
        }
        if cfg.enabled && cfg.auto_turn {
            let interval = Duration::from_secs(cfg.clamped_auto_turn_secs());
            if last_turn.elapsed() >= interval {
                let _ = store.novel_next_page();
                last_epoch = store.novel_turn_epoch();
                last_turn = Instant::now();
            }
        }
        store.flush_novel_progress_if_due();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_layout_empty_state_requires_all_sources_absent() {
        let empty = ContentLayoutInfo::default();
        assert!(empty.is_empty());
        for info in [
            ContentLayoutInfo {
                tokens_rows: 1,
                ..Default::default()
            },
            ContentLayoutInfo {
                market_rows: 1,
                ..Default::default()
            },
            ContentLayoutInfo {
                novel_chars: 1,
                ..Default::default()
            },
            ContentLayoutInfo {
                custom_rows: 1,
                ..Default::default()
            },
        ] {
            assert!(!info.is_empty());
        }
    }

    #[test]
    fn default_novel_hotkeys_parse_to_main_and_numpad_keys() {
        let prev = crate::core::novel::parse_hotkey(crate::core::novel::DEFAULT_PREV_HOTKEY).unwrap();
        let next = crate::core::novel::parse_hotkey(crate::core::novel::DEFAULT_NEXT_HOTKEY).unwrap();
        assert!(prev.alt && next.alt);
        assert_eq!(prev.keys.len(), 2);
        assert_eq!(next.keys.len(), 2);
    }

    // 任务栏实测适配仅 Windows 生效，非 Windows 按配置 page_chars 分页（见 novel::use_taskbar_fit）
    #[cfg(target_os = "windows")]
    #[test]
    fn taskbar_fit_drives_page_slice_turn_continuity_and_history() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("peek-panel-taskbar-fit-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        let book = dir.join("book.txt");
        let full_text = "春江潮水连海平海上明月共潮生滟滟随波千万里何处春江无月明";
        std::fs::write(&book, full_text).unwrap();
        let chars: Vec<char> = full_text.chars().collect();

        let store = SnapshotStore::with_novel_progress_path(dir.join("progress.json"), &[]);
        let cfg = NovelConfig {
            enabled: true,
            path: book.to_string_lossy().to_string(),
            show_in_taskbar: true,
            page_chars: 20,
            ..Default::default()
        };
        store.apply_novel_config(cfg);

        let (offset, candidate) = store.novel_candidate_slice(512).unwrap();
        assert_eq!(offset, 0);
        assert_eq!(candidate, full_text);

        let v0 = store.version();
        assert!(store.report_novel_taskbar_fit(0, 7));
        assert!(store.version() > v0);
        // 同一偏移重复上报相同适配字数不递增版本，避免绘制/上报死循环
        let v1 = store.version();
        assert!(!store.report_novel_taskbar_fit(0, 7));
        assert_eq!(store.version(), v1);

        let first = store.novel_view();
        assert_eq!(first.char_offset, 0);
        assert_eq!(first.text, chars[..7].iter().collect::<String>());

        // 翻到下一页严格按 fitted_chars 步进而非 page_chars
        assert!(store.novel_next_page());
        let (next_offset, next_candidate) = store.novel_candidate_slice(512).unwrap();
        assert_eq!(next_offset, 7);
        assert_eq!(next_candidate, chars[7..].iter().collect::<String>());

        assert!(store.report_novel_taskbar_fit(7, 6));
        let second = store.novel_view();
        assert_eq!(second.char_offset, 7);
        assert_eq!(second.text, chars[7..13].iter().collect::<String>());
        // 上一页末尾与下一页开头严丝合缝，不丢字不重字
        let joined: String = first.text.chars().chain(second.text.chars()).collect();
        assert_eq!(joined, chars[..13].iter().collect::<String>());

        assert!(store.novel_next_page());
        assert_eq!(store.novel_view().char_offset, 13);

        // 历史栈回退到上一页并恢复同一段已适配文本
        assert!(store.novel_prev_page());
        let back_one = store.novel_view();
        assert_eq!(back_one.char_offset, 7);
        assert_eq!(back_one.text, chars[7..13].iter().collect::<String>());
        assert!(store.novel_prev_page());
        let back_zero = store.novel_view();
        assert_eq!(back_zero.char_offset, 0);
        assert_eq!(back_zero.text, chars[..7].iter().collect::<String>());

        let _ = std::fs::remove_dir_all(dir);
    }
}
