use std::{collections::{BTreeMap, HashMap, HashSet}, sync::Arc, time::Duration};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Timelike, Utc};
use chrono_tz::{America::New_York, Asia::{Hong_Kong, Shanghai}};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;
use super::scheduler::SnapshotStore;

/// 行情市场类型（用于交易时段、分时与展示口径）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarketKind {
    Cn,
    Us,
    Hk,
    Crypto,
}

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

    pub fn hk(&self) -> bool { self.symbol.starts_with("HK:") }

    pub fn crypto(&self) -> bool { self.symbol.starts_with("CRYPTO:") }

    pub fn kind(&self) -> MarketKind {
        if self.crypto() { MarketKind::Crypto }
        else if self.hk() { MarketKind::Hk }
        else if self.us() { MarketKind::Us }
        else { MarketKind::Cn }
    }

    pub fn code(&self) -> &str { self.symbol.split_once(':').map_or("", |s| s.1) }

    fn valid(&self) -> bool {
        let code = self.code();
        if self.crypto() {
            return (2..=12).contains(&code.len())
                && code.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                && code.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        }
        if self.hk() {
            return code.len() == 5 && code.bytes().all(|b| b.is_ascii_digit());
        }
        if self.us() {
            return (1..=12).contains(&code.len()) && code.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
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

    // 午休压缩为相邻的两个采样点：A 股 11:30/13:00，港股 12:00/13:00；美股 390 分钟，加密货币 24h 不压缩。
    pub fn last_minute(&self) -> u16 {
        match self.kind() {
            MarketKind::Us => 390,
            MarketKind::Cn => 241,
            MarketKind::Hk => 331,
            MarketKind::Crypto => 1439,
        }
    }

    pub fn time_label(&self, minute: u16) -> String {
        let t = match self.kind() {
            MarketKind::Crypto => {
                let m = minute.min(1439);
                let h = m / 60;
                let mm = m % 60;
                return format!("{h:02}:{mm:02}");
            }
            MarketKind::Cn | MarketKind::Us => minute + 570 + if !self.us() && minute > 120 { 89 } else { 0 },
            MarketKind::Hk => minute + 570 + if minute > 150 { 59 } else { 0 },
        };
        format!("{:02}:{:02}", t / 60, t % 60)
    }

    fn minute(&self, time: &str) -> Option<u16> {
        let digits: String = time.chars().filter(char::is_ascii_digit).take(4).collect();
        let h: u16 = digits.get(..2)?.parse().ok()?;
        let m: u16 = digits.get(2..4)?.parse().ok()?;
        if m >= 60 { return None }
        let n = h * 60 + m;
        match self.kind() {
            MarketKind::Crypto => (h < 24).then_some(n),
            MarketKind::Us => (570..=960).contains(&n).then_some(n - 570),
            MarketKind::Cn => match n {
                n @ 570..=690 => Some(n - 570),
                n @ 780..=900 => Some(n - 659),
                _ => None,
            },
            MarketKind::Hk => match n {
                n @ 570..=720 => Some(n - 570),
                n @ 780..=960 => Some(n - 629),
                _ => None,
            },
        }
    }
}

/// 将交易所本地时间归一化为可按分钟比较的时间：盘前/午休/盘后并入常规交易时段边界。
pub(super) fn normalize_quote_time(kind: MarketKind, time: NaiveDateTime) -> NaiveDateTime {
    if kind == MarketKind::Crypto {
        return time;
    }
    let minute = time.hour() * 60 + time.minute();
    let (open, close) = match kind {
        MarketKind::Us => (570, 960),
        MarketKind::Cn => (570, 900),
        MarketKind::Hk => (570, 960),
        MarketKind::Crypto => unreachable!(),
    };
    let normalized = if minute < open { open }
        else if minute > close { close }
        else if kind == MarketKind::Cn && minute > 690 && minute < 780 { 690 }
        else if kind == MarketKind::Hk && minute > 720 && minute < 780 { 720 }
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
    pub(crate) as_of: Option<NaiveDateTime>,
    pub points: Arc<BTreeMap<u16, f64>>,
    pub live: Option<u16>,
}

impl Quote {
    /// 可用于行情告警的新鲜报价时间戳（过期、无昨收或缺少可靠时间时返回 None）
    pub(crate) fn usable_timestamp(&self) -> Option<i64> {
        if self.stale || self.price <= 0.0 || self.previous <= 0.0 {
            return None;
        }
        let ts = self.as_of?.and_utc().timestamp();
        (ts > 0).then_some(ts)
    }

    pub fn change(&self, price: f64) -> f64 { (price / self.previous - 1.) * 100. }
    pub fn percent(&self) -> String {
        if self.previous <= 0. { return "--".into() }
        format!("{:+.2}%{}", self.change(self.price), if self.stale { "*" } else { "" })
    }
    #[cfg(target_os = "windows")]
    pub fn arrow(&self) -> &'static str {
        if self.previous <= 0. { return ""; }
        if self.price > self.previous { "↑" } else if self.price < self.previous { "↓" } else { "→" }
    }
    #[cfg(target_os = "windows")]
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

/// 自适应小数位格式化价格：高价股/币保留 2~3 位有效小数，低价币最高保留 8 位并去除尾部零
pub fn format_price(price: f64) -> String {
    if !price.is_finite() {
        return "--".to_string();
    }
    let abs = price.abs();
    let decimals = if abs >= 1000.0 {
        2
    } else if abs >= 10.0 {
        3
    } else if abs >= 1.0 {
        4
    } else if abs >= 0.01 {
        5
    } else if abs >= 0.0001 {
        6
    } else {
        8
    };
    let s = format!("{price:.decimals$}");
    let trimmed = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        &s
    };
    if trimmed.is_empty() || trimmed == "-" {
        "0".to_string()
    } else {
        trimmed.to_owned()
    }
}

mod feed;
pub use feed::search;
use feed::{batch, crypto_batch, history};

#[derive(Default)]
struct Session {
    day: NaiveDate,
    open: bool,
    next: i64,
    chart: i64,
}

impl Session {
    fn due(&mut self, kind: MarketKind, manual: bool, interval: i64) -> Option<bool> {
        let (now, day, open) = match kind {
            MarketKind::Cn => {
                let now = Utc::now().with_timezone(&Shanghai);
                let minute = now.hour() * 60 + now.minute();
                let open = now.weekday().number_from_monday() <= 5
                    && ((570..690).contains(&minute) || (780..900).contains(&minute));
                (now.timestamp(), now.date_naive(), open)
            }
            MarketKind::Hk => {
                let now = Utc::now().with_timezone(&Hong_Kong);
                let minute = now.hour() * 60 + now.minute();
                let open = now.weekday().number_from_monday() <= 5
                    && ((570..720).contains(&minute) || (780..960).contains(&minute));
                (now.timestamp(), now.date_naive(), open)
            }
            MarketKind::Us => {
                let now = Utc::now().with_timezone(&New_York);
                let minute = now.hour() * 60 + now.minute();
                let open = now.weekday().number_from_monday() <= 5
                    && (570..960).contains(&minute);
                (now.timestamp(), now.date_naive(), open)
            }
            MarketKind::Crypto => {
                // 加密货币 7×24 小时交易，不受股市开闭市限制；交易日按本地日期隔离
                let now = chrono::Local::now();
                (now.timestamp(), now.date_naive(), true)
            }
        };
        let ts = now;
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
    let mut sessions: [Session; 4] = std::array::from_fn(|_| Session::default());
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
        let due = [
            sessions[MarketKind::Cn as usize].due(MarketKind::Cn, force, interval as i64),
            sessions[MarketKind::Us as usize].due(MarketKind::Us, force, interval as i64),
            sessions[MarketKind::Hk as usize].due(MarketKind::Hk, force, interval as i64),
            sessions[MarketKind::Crypto as usize].due(MarketKind::Crypto, force, interval as i64),
        ];
        let selected: Vec<_> = stocks.iter().copied().filter(|s| due[s.kind() as usize].is_some()).collect();
        let mut success_symbols = HashSet::new();
        if !selected.is_empty() {
            let auto = cfg.source == Source::Auto;
            let sina = cfg.source == Source::Sina || (auto && now < backup_until);
            // 倒退的主源报价也作为缺项处理，允许自动模式在本轮补查。
            let current = |id: &String, (_, fresh): &mut (String, Quote)| {
                fresh.as_of.is_some() && fresh.as_of >= quotes.get(id).and_then(|q| q.as_of)
            };
            let (crypto_selected, market_selected): (Vec<&Stock>, Vec<&Stock>) =
                selected.iter().copied().partition(|s| s.crypto());
            let mut result = HashMap::new();
            if !market_selected.is_empty() {
                let mut primary = batch(client, &market_selected, sina).await;
                primary.retain(current);
                if auto && !sina {
                    failures = if primary.len() < market_selected.len() { failures + 1 } else { 0 };
                    if failures >= 2 { backup_until = now + 300; failures = 0; }
                }
                if auto && primary.len() < market_selected.len() {
                    let missing: Vec<_> = market_selected.iter().copied().filter(|s| !primary.contains_key(&s.symbol)).collect();
                    let mut fallback = batch(client, &missing, !sina).await;
                    fallback.retain(current);
                    primary.extend(fallback);
                }
                result = primary;
            }
            if !crypto_selected.is_empty() {
                let mut crypto = crypto_batch(client, &crypto_selected).await;
                crypto.retain(current);
                result.extend(crypto);
            }
            for stock in selected {
                let quote = quotes.entry(stock.symbol.clone()).or_default();
                let kind = stock.kind();
                let session = &sessions[kind as usize];
                let mut sync_chart = due[kind as usize] == Some(true);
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

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn stock(symbol: &str) -> Stock {
        Stock {
            symbol: symbol.to_string(),
            name: String::new(),
            taskbar: false,
        }
    }

    #[test]
    fn stock_validation_and_market_kinds_cover_cn_us_hk_crypto() {
        for symbol in ["SH:600519", "SZ:000001", "US:AAPL", "US:BRK.B", "HK:00700", "HK:09988", "CRYPTO:BTC", "CRYPTO:DOGE"] {
            assert!(stock(symbol).valid(), "{symbol} should be valid");
        }
        for symbol in ["HK:700", "HK:0070A", "HK:099881", "CRYPTO:btc", "CRYPTO:B", "SH:300001", "SZ:600519", "US:", "FOO:BAR"] {
            assert!(!stock(symbol).valid(), "{symbol} should be invalid");
        }
        assert_eq!(stock("HK:00700").kind(), MarketKind::Hk);
        assert_eq!(stock("CRYPTO:BTC").kind(), MarketKind::Crypto);
        assert_eq!(stock("US:AAPL").kind(), MarketKind::Us);
        assert_eq!(stock("SH:600519").kind(), MarketKind::Cn);
        // 腾讯/新浪港股代码复用 hk00700 口径
        assert_eq!(stock("HK:00700").key(false), "hk00700");
        assert_eq!(stock("HK:00700").key(true), "hk00700");
    }

    #[test]
    fn hk_and_crypto_minute_mapping_and_time_labels() {
        let hk = stock("HK:00700");
        assert_eq!(hk.last_minute(), 331);
        assert_eq!(hk.minute("0930"), Some(0));
        assert_eq!(hk.minute("1200"), Some(150));
        assert_eq!(hk.minute("1300"), Some(151));
        assert_eq!(hk.minute("1600"), Some(331));
        assert_eq!(hk.minute("1201"), None);
        assert_eq!(hk.minute("1601"), None);
        assert_eq!(hk.time_label(0), "09:30");
        assert_eq!(hk.time_label(150), "12:00");
        assert_eq!(hk.time_label(151), "13:00");
        assert_eq!(hk.time_label(331), "16:00");

        let crypto = stock("CRYPTO:BTC");
        assert_eq!(crypto.last_minute(), 1439);
        assert_eq!(crypto.minute("0000"), Some(0));
        assert_eq!(crypto.minute("0930"), Some(570));
        assert_eq!(crypto.minute("2359"), Some(1439));
        assert_eq!(crypto.minute("2400"), None);
        assert_eq!(crypto.time_label(0), "00:00");
        assert_eq!(crypto.time_label(570), "09:30");
        assert_eq!(crypto.time_label(1439), "23:59");

        // A 股与美股原有映射保持不变
        let cn = stock("SH:600519");
        assert_eq!(cn.last_minute(), 241);
        assert_eq!(cn.time_label(121), "13:00");
        let us = stock("US:AAPL");
        assert_eq!(us.last_minute(), 390);
        assert_eq!(us.time_label(390), "16:00");
    }

    #[test]
    fn normalize_quote_time_respects_hk_lunch_and_keeps_crypto_time() {
        let fmt = |kind, s: &str| normalize_quote_time(kind, NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap());
        let date = NaiveDate::from_ymd_opt(2026, 1, 2).unwrap();
        assert_eq!(fmt(MarketKind::Hk, "2026-01-02 12:30:00"), date.and_hms_opt(12, 0, 0).unwrap());
        assert_eq!(fmt(MarketKind::Hk, "2026-01-02 08:00:00"), date.and_hms_opt(9, 30, 0).unwrap());
        assert_eq!(fmt(MarketKind::Hk, "2026-01-02 17:00:00"), date.and_hms_opt(16, 0, 0).unwrap());
        assert_eq!(fmt(MarketKind::Cn, "2026-01-02 12:30:00"), date.and_hms_opt(11, 30, 0).unwrap());
        assert_eq!(
            fmt(MarketKind::Crypto, "2026-01-02 12:34:56"),
            NaiveDateTime::parse_from_str("2026-01-02 12:34:56", "%Y-%m-%d %H:%M:%S").unwrap()
        );
    }

    #[test]
    fn adaptive_price_formatting_handles_high_and_low_price_assets() {
        assert_eq!(format_price(341.0), "341");
        assert_eq!(format_price(47128.41), "47128.41");
        assert_eq!(format_price(2.5), "2.5");
        assert_eq!(format_price(0.123456), "0.12346");
        assert_eq!(format_price(0.00001234), "0.00001234");
        assert_eq!(format_price(0.0), "0");
        assert_eq!(format_price(f64::NAN), "--");
    }
}
