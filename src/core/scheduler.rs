use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};

use tokio::sync::{Notify, watch};
use super::market::{self, MarketConfig, Quote};

use crate::core::config::AppConfig;
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::providers::{QuotaProvider, build_providers};

/// 跨线程共享的快照仓库（支持配置热重载后无缝更新数据源列表）
pub struct SnapshotStore {
    order: RwLock<Vec<String>>,
    snapshots: RwLock<HashMap<String, QuotaSnapshot>>,
    version: AtomicU64,
    refresh_notify: Notify,
    reload_notify: Notify,
    pub market: watch::Sender<MarketConfig>,
    pub market_refresh: Notify,
    quotes: RwLock<HashMap<String, Quote>>,
    pub runtime: std::sync::OnceLock<tokio::runtime::Handle>,
}

impl SnapshotStore {
    pub fn new(providers: &[Box<dyn QuotaProvider>]) -> Arc<Self> {
        let store = Arc::new(Self {
            order: RwLock::new(Vec::new()),
            snapshots: RwLock::new(HashMap::new()),
            version: AtomicU64::new(1),
            refresh_notify: Notify::new(),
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
            *g = order;
        }
        if let Ok(mut g) = self.snapshots.write() {
            *g = map;
        }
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

    /// 触发立即全量刷新
    pub fn trigger_refresh(&self) {
        self.refresh_notify.notify_waiters();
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

    loop {
        let provider_id = provider.id().to_string();
        let start = Instant::now();
        let snapshot = provider.fetch().await;
        let elapsed_ms = start.elapsed().as_millis();
        log_poll_result(&provider_id, &snapshot, elapsed_ms);
        let is_rate_limited = matches!(snapshot.status, ProviderStatus::RateLimited);
        store.update(snapshot);

        if is_rate_limited {
            backoff_factor = (backoff_factor * 2).min(8);
        } else {
            backoff_factor = 1;
        }

        let wait = base_interval
            .saturating_mul(backoff_factor)
            .saturating_sub(start.elapsed());

        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = store.refresh_notify.notified() => {}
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
