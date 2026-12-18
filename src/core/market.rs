use std::{collections::{BTreeMap, HashMap, HashSet}, sync::Arc, time::Duration};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use chrono_tz::{America::New_York, Asia::Shanghai};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use super::scheduler::SnapshotStore;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source { #[default] Auto, Tencent, Sina }

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Colors { #[default] RedUp, GreenUp }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stock {
    pub symbol: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub taskbar: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MarketConfig {
    pub enabled: bool,
    pub source: Source,
    pub refresh_secs: u64,
    pub color_scheme: Colors,
    pub show_chart: bool,
    pub watchlist: Vec<Stock>,
}

impl Default for MarketConfig {
    fn default() -> Self {
        Self { enabled: false, source: Source::Auto, refresh_secs: 10,
            color_scheme: Colors::RedUp, show_chart: true, watchlist: vec![] }
    }
}

pub const INTERVALS: [u64; 5] = [5, 10, 15, 30, 60];

/// 当前配置下可立即刷新的行情标的（启用行情、有效代码、按配置顺序去重）
pub(crate) fn refreshable_symbols(cfg: &MarketConfig) -> Vec<String> {
    if !cfg.enabled {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    cfg.watchlist
        .iter()
        .filter(|stock| stock.valid() && seen.insert(stock.symbol.clone()))
        .map(|stock| stock.symbol.clone())
        .collect()
}

impl Stock {
    pub fn us(&self) -> bool { self.symbol.starts_with("US:") }

    pub fn code(&self) -> &str { self.symbol.split_once(':').map_or("", |s| s.1) }

    fn valid(&self) -> bool {
        let code = self.code();
        if self.us() {
            return (1..=12).contains(&code.len()) && code.as_bytes()[0].is_ascii_uppercase()
                && code.bytes().all(|b| b.is_ascii_uppercase() || b == b'.' || b == b'-');
        }
        code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) &&
            match self.symbol.split_once(':') {
                Some(("SH", _)) => code.starts_with('6') || ["51", "52", "56", "58"].iter().any(|prefix| code.starts_with(prefix)),
                Some(("SZ", _)) => code.starts_with("00") || code.starts_with("30") || code.starts_with("15"),
                _ => false,
            }
    }

    fn key(&self, sina: bool) -> String {
        if sina && self.us() { format!("gb_{}", self.code().to_lowercase()) }
        else { format!("{}{}", self.symbol[..2].to_lowercase(), self.code()) }
    }

    // 午休压缩为相邻的两个采样点，11:30 与 13:00 分别保留。
    pub fn last_minute(&self) -> u16 { if self.us() { 390 } else { 241 } }

    pub fn time_label(&self, minute: u16) -> String {
        let t = minute + 570 + if !self.us() && minute > 120 { 89 } else { 0 };
        format!("{:02}:{:02}", t / 60, t % 60)
    }

    fn minute(&self, time: &str) -> Option<u16> {
        let digits: String = time.chars().filter(char::is_ascii_digit).take(4).collect();
        let h: u16 = digits.get(..2)?.parse().ok()?;
        let m: u16 = digits.get(2..4)?.parse().ok()?;
        if m >= 60 { return None }
        match h * 60 + m {
            n @ 570..=960 if self.us() => Some(n - 570),
            n @ 570..=690 => Some(n - 570),
            n @ 780..=900 => Some(n - 659),
            _ => None,
        }
    }
}

/// 将交易所本地时间归一化为可按分钟比较的时间：盘前/午休/盘后并入常规交易时段边界。
pub(super) fn normalize_quote_time(us: bool, time: NaiveDateTime) -> NaiveDateTime {
    let minute = time.hour() * 60 + time.minute();
    let (open, close) = if us { (570, 960) } else { (570, 900) };
    let normalized = if minute < open { open }
        else if minute > close { close }
        else if !us && minute > 690 && minute < 780 { 690 }
        else { minute };
    time.date()
        .and_hms_opt(normalized / 60, normalized % 60, 0)
        .unwrap_or(time)
}

#[derive(Clone, Debug, Default)]
pub struct Quote {
    pub price: f64,
    pub previous: f64,
    pub stale: bool,
    // 按交易所本地日期与常规交易时段归一化的分钟时间，用于跨源比较与分时交易日隔离。
    as_of: Option<NaiveDateTime>,
    pub points: Arc<BTreeMap<u16, f64>>,
    pub live: Option<u16>,
}

impl Quote {
    pub fn change(&self, price: f64) -> f64 { (price / self.previous - 1.) * 100. }
    pub fn percent(&self) -> String {
        if self.previous <= 0. { return "--".into() }
        format!("{:+.2}%{}", self.change(self.price), if self.stale { "*" } else { "" })
    }
    pub fn arrow(&self) -> &'static str {
        if self.previous <= 0. { return ""; }
        if self.price > self.previous { "↑" } else if self.price < self.previous { "↓" } else { "→" }
    }
    pub fn minimal_percent(&self) -> String {
        let raw = self.percent();
        if raw == "--" { return raw; }
        format!("{}{}", self.arrow(), raw.replace('%', ""))
    }
    pub fn color(&self, scheme: Colors) -> u32 {
        if self.price == self.previous { 0x9299ab }
        else if (self.price > self.previous) == (scheme == Colors::RedUp) { 0xef5056 }
        else { 0x21b684 }
    }
}

pub fn format_price(price: f64) -> String {
    let s = format!("{price:.3}");
    s.strip_suffix('0').unwrap_or(&s).to_owned()
}

mod feed;
pub use feed::search;
use feed::{batch, history};

#[derive(Default)]
struct Session {
    day: NaiveDate,
    open: bool,
    next: i64,
    chart: i64,
}

impl Session {
    fn due(&mut self, us: bool, manual: bool, interval: i64) -> Option<bool> {
        let now = Utc::now().with_timezone(if us { &New_York } else { &Shanghai });
        let day = now.date_naive();
        let minute = now.hour() * 60 + now.minute();
        let open = now.weekday().number_from_monday() <= 5 && if us {
            (570..960).contains(&minute)
        } else {
            (570..690).contains(&minute) || (780..900).contains(&minute)
        };
        let ts = now.timestamp();
        let transition = self.open != open || (open && self.day != day);
        self.open = open;
        self.day = day;
        if !manual && !transition && (!open || ts < self.next) { return None }
        self.next = ts + interval;
        let sync = manual || transition || ts >= self.chart;
        if sync { self.chart = ts + 60; }
        Some(sync)
    }
}

pub async fn run(store: Arc<SnapshotStore>, mut config: watch::Receiver<MarketConfig>) {
    let client = reqwest::Client::new();
    loop {
        let cfg = config.borrow_and_update().clone();
        store.reconcile_market_round(&cfg);
        let mut quotes = store.quotes();
        quotes.retain(|id, _| cfg.enabled && cfg.watchlist.iter().any(|s| &s.symbol == id));
        if !cfg.show_chart {
            for q in quotes.values_mut() { q.points = Arc::default(); }
        }
        store.publish_market(quotes.clone());
        tokio::select! {
            _ = config.changed() => (),
            _ = poll(&store, &client, &cfg, quotes) => return,
        }
    }
}

async fn poll(store: &SnapshotStore, client: &reqwest::Client, cfg: &MarketConfig, mut quotes: HashMap<String, Quote>) {
    let mut sessions = [Session::default(), Session::default()];
    let mut charts = tokio::task::JoinSet::new();
    let mut latest_chart = HashMap::new();
    let mut failures = 0;
    let mut backup_until = 0;
    let mut initial_pass = true;
    let mut last = Utc::now().timestamp();
    let interval = if INTERVALS.contains(&cfg.refresh_secs) { cfg.refresh_secs } else { 10 };
    let mut seen = HashSet::new();
    let stocks: Vec<_> = cfg.watchlist.iter().filter(|s| cfg.enabled && s.valid() && seen.insert(&s.symbol)).collect();
    if stocks.is_empty() { return std::future::pending().await }
    loop {
        let round_id = store.claim_market_round();
        let manual = initial_pass || round_id.is_some();
        initial_pass = false;
        let now = Utc::now().timestamp();
        let force = manual || now - last > 60 || now < last;
        if force {
            charts.abort_all();
            latest_chart.clear();
        }
        last = now;
        let due = [sessions[0].due(false, force, interval as i64), sessions[1].due(true, force, interval as i64)];
        let selected: Vec<_> = stocks.iter().copied().filter(|s| due[s.us() as usize].is_some()).collect();
        let mut success_symbols = HashSet::new();
        if !selected.is_empty() {
            let auto = cfg.source == Source::Auto;
            let sina = cfg.source == Source::Sina || (auto && now < backup_until);
            // 倒退的主源报价也作为缺项处理，允许自动模式在本轮补查。
            let current = |id: &String, (_, fresh): &mut (String, Quote)| {
                fresh.as_of.is_some() && fresh.as_of >= quotes.get(id).and_then(|q| q.as_of)
            };
            let mut result = batch(client, &selected, sina).await;
            result.retain(current);
            if auto && !sina {
                failures = if result.len() < selected.len() { failures + 1 } else { 0 };
                if failures >= 2 { backup_until = now + 300; failures = 0; }
            }
            if auto && result.len() < selected.len() {
                let missing: Vec<_> = selected.iter().copied().filter(|s| !result.contains_key(&s.symbol)).collect();
                let mut fallback = batch(client, &missing, !sina).await;
                fallback.retain(current);
                result.extend(fallback);
            }
            for stock in selected {
                let quote = quotes.entry(stock.symbol.clone()).or_default();
                let session = &sessions[stock.us() as usize];
                let mut sync_chart = due[stock.us() as usize] == Some(true);
                if let Some((_, mut fresh)) = result.remove(&stock.symbol) {
                    success_symbols.insert(stock.symbol.clone());
                    let day = fresh.as_of.map(|time| time.date());
                    if day == quote.as_of.map(|time| time.date()) {
                        fresh.points = std::mem::take(&mut quote.points);
                    } else {
                        sync_chart = true;
                    }
                    fresh.stale = session.open && day != Some(session.day);
                    *quote = fresh;
                } else {
                    quote.stale = true;
                }
                if cfg.show_chart && sync_chart && let Some(time) = quote.as_of {
                    let day = time.date();
                    let last = quote.points.keys().next_back().copied();
                    let id = stock.symbol.clone();
                    let stock = stock.clone();
                    let client = client.clone();
                    let job = charts.spawn(async move {
                        let points = history(&client, &stock, day, last).await;
                        (stock.symbol, day, points)
                    });
                    latest_chart.insert(id, job.id());
                }
            }
            store.publish_market(quotes.clone());
        }
        if let Some(round_id) = round_id {
            store.finish_market_round(round_id, &success_symbols);
        }
        tokio::select! {
            _ = store.market_refresh.notified() => {}
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            job = charts.join_next_with_id(), if !charts.is_empty() => {
                // 请求可乱序完成。只接收最新请求的同日序列，缺失的历史分钟保留旧值。
                if let Some(Ok((task, (id, day, Some(points))))) = job
                    && latest_chart.get(&id) == Some(&task)
                    && let Some(q) = quotes.get_mut(&id)
                    && q.as_of.is_some_and(|t| t.date() == day)
                    && points.keys().next_back() >= q.points.keys().next_back() {
                    Arc::make_mut(&mut q.points).extend(points);
                    store.publish_market(quotes.clone());
                }
            }
        }
    }
}
