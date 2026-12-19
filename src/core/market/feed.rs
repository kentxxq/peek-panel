use super::{normalize_quote_time, MarketKind, Quote, Source, Stock};
use chrono::{Datelike, NaiveDate, NaiveDateTime, TimeZone, Timelike, Utc};
use chrono_tz::America::New_York;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    time::Duration,
};

async fn read(req: reqwest::RequestBuilder) -> Option<String> {
    let bytes = req.timeout(Duration::from_secs(5)).header("Referer", "https://finance.sina.com.cn/")
        .send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
    Some(std::str::from_utf8(&bytes).map(str::to_owned)
        .unwrap_or_else(|_| encoding_rs::GBK.decode(&bytes).0.into_owned()))
}

/// 加密货币公开接口请求（不附带行情 Referer，统一 5 秒超时）
async fn read_plain(req: reqwest::RequestBuilder) -> Option<String> {
    let bytes = req
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .bytes()
        .await
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// 主流加密货币静态目录：支持代码与常见中英文名搜索
pub struct CryptoAsset {
    pub code: &'static str,
    pub name_zh: &'static str,
    pub aliases: &'static str,
}

pub const CRYPTO_ASSETS: &[CryptoAsset] = &[
    CryptoAsset { code: "BTC", name_zh: "比特币", aliases: "bitcoin btc 比特币 比特" },
    CryptoAsset { code: "ETH", name_zh: "以太坊", aliases: "ethereum eth 以太坊 以太" },
    CryptoAsset { code: "SOL", name_zh: "Solana", aliases: "solana sol 索拉纳" },
    CryptoAsset { code: "BNB", name_zh: "币安币", aliases: "binance coin bnb 币安币 币安" },
    CryptoAsset { code: "DOGE", name_zh: "狗狗币", aliases: "dogecoin doge 狗狗币 狗币" },
    CryptoAsset { code: "XRP", name_zh: "瑞波币", aliases: "ripple xrp 瑞波币 瑞波" },
    CryptoAsset { code: "ADA", name_zh: "艾达币", aliases: "cardano ada 艾达币" },
    CryptoAsset { code: "TRX", name_zh: "波场", aliases: "tron trx 波场" },
    CryptoAsset { code: "TON", name_zh: "Toncoin", aliases: "toncoin ton ton 开放网络" },
    CryptoAsset { code: "DOT", name_zh: "波卡", aliases: "polkadot dot 波卡" },
    CryptoAsset { code: "LTC", name_zh: "莱特币", aliases: "litecoin ltc 莱特币" },
    CryptoAsset { code: "BCH", name_zh: "比特币现金", aliases: "bitcoin cash bch 比特币现金" },
    CryptoAsset { code: "LINK", name_zh: "Chainlink", aliases: "chainlink link" },
    CryptoAsset { code: "AVAX", name_zh: "Avalanche", aliases: "avalanche avax" },
    CryptoAsset { code: "SHIB", name_zh: "柴犬币", aliases: "shiba inu shib 柴犬币" },
];

fn crypto_asset(code: &str) -> Option<&'static CryptoAsset> {
    CRYPTO_ASSETS
        .iter()
        .find(|asset| asset.code.eq_ignore_ascii_case(code))
}

fn crypto_display_name(code: &str) -> String {
    crypto_asset(code)
        .map(|asset| asset.name_zh.to_string())
        .unwrap_or_else(|| code.to_string())
}

pub async fn search(query: &str, source: Source) -> Vec<Stock> {
    let client = reqwest::Client::new();
    let mut url = reqwest::Url::parse("https://smartbox.gtimg.cn/s3/").unwrap();
    url.query_pairs_mut().append_pair("q", query).append_pair("t", "all");
    let data = read(client.get(url)).await;
    let mut found = vec![];
    let mut seen = HashSet::new();
    if let Some(text) = data.and_then(|s| serde_json::from_str::<String>(s.split_once('=')?.1.trim().trim_end_matches(';')).ok()) {
        for row in text.split('^') {
            let parts: Vec<_> = row.split('~').collect();
            let [market, code, name, _, kind, ..] = parts.as_slice() else { continue };
            if !matches!((*market, *kind), ("sh" | "sz", "GP-A" | "ETF") | ("us", "GP") | ("hk", "GP")) { continue }
            let code = match code.rsplit_once('.') {
                Some((ticker, "oq" | "n" | "am" | "ps")) if *market == "us" => ticker,
                _ => code,
            };
            let item = Stock { symbol: format!("{market}:{code}").to_uppercase(), name: name.to_string(), taskbar: false };
            if item.valid() && seen.insert(item.symbol.clone()) { found.push(item); }
        }
    }

    // 加密货币目录搜索：代码与常见中英文名，代码精确匹配优先
    let q_lower = query.trim().to_ascii_lowercase();
    if !q_lower.is_empty() {
        let mut exact_code: Option<Stock> = None;
        for asset in CRYPTO_ASSETS {
            let code_lower = asset.code.to_ascii_lowercase();
            let matched = code_lower == q_lower
                || code_lower.contains(&q_lower)
                || asset.name_zh.to_ascii_lowercase().contains(&q_lower)
                || asset.aliases.to_ascii_lowercase().contains(&q_lower);
            if !matched {
                continue;
            }
            let item = Stock {
                symbol: format!("CRYPTO:{}", asset.code),
                name: asset.name_zh.to_string(),
                taskbar: false,
            };
            if !seen.insert(item.symbol.clone()) {
                continue;
            }
            if code_lower == q_lower {
                exact_code = Some(item);
            } else {
                found.push(item);
            }
        }
        if let Some(item) = exact_code {
            found.insert(0, item);
        }
    }

    // 手输完整代码直接验证：显式 CRYPTO:、港股代码（可省略前导零或 HK: 前缀）、沪深/美股
    let trimmed = query.trim();
    let upper = trimmed.to_ascii_uppercase();

    if let Some(rest) = upper.strip_prefix("CRYPTO:") {
        let item = Stock { symbol: format!("CRYPTO:{}", rest), name: String::new(), taskbar: false };
        if item.valid() && !seen.contains(&item.symbol) {
            let mut result = crypto_batch(&client, &[&item]).await;
            if let Some((name, _)) = result.remove(&item.symbol) {
                let mut item = item;
                item.name = name;
                found.insert(0, item);
            }
        }
    }

    let hk_digits = upper
        .strip_prefix("HK:")
        .map(str::to_string)
        .or_else(|| ((1..=5).contains(&trimmed.len()) && trimmed.bytes().all(|b| b.is_ascii_digit())).then(|| trimmed.to_string()));
    if let Some(digits) = hk_digits
        && (1..=5).contains(&digits.len())
        && digits.bytes().all(|b| b.is_ascii_digit())
    {
        let item = Stock { symbol: format!("HK:{:0>5}", digits), name: String::new(), taskbar: false };
        if item.valid() && !seen.contains(&item.symbol) {
            let mut result = batch(&client, &[&item], source == Source::Sina).await;
            if result.is_empty() && source == Source::Auto {
                result = batch(&client, &[&item], true).await;
            }
            if let Some((name, _)) = result.remove(&item.symbol) {
                let mut item = item;
                item.name = name;
                found.insert(0, item);
            }
        }
    }

    let mut item = Stock { symbol: upper.clone(), name: String::new(), taskbar: false };
    if item.valid() && !item.hk() && !item.crypto() && !seen.contains(&item.symbol) {
        let mut result = batch(&client, &[&item], source == Source::Sina).await;
        if result.is_empty() && source == Source::Auto {
            result = batch(&client, &[&item], true).await;
        }
        if let Some((name, _)) = result.remove(&item.symbol) {
            item.name = name;
            found.insert(0, item);
        }
    }
    found
}

fn positive(s: &str) -> Option<f64> { s.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.) }

pub(super) async fn batch(client: &reqwest::Client, stocks: &[&Stock], sina: bool) -> HashMap<String, (String, Quote)> {
    let mut out = HashMap::new();
    let market_stocks: Vec<&Stock> = stocks.iter().copied().filter(|stock| !stock.crypto()).collect();
    let base = if sina { "https://hq.sinajs.cn/list=" } else { "https://qt.gtimg.cn/q=" };
    for chunk in market_stocks.chunks(60) {
        let keys = chunk.iter().map(|s| s.key(sina)).collect::<Vec<_>>().join(",");
        let Some(text) = read(client.get(format!("{base}{keys}"))).await else { continue };
        for line in text.split(';') {
            let Some((id, body)) = line.trim().split_once('=') else { continue };
            let key = id.trim_start_matches("var hq_str_").trim_start_matches("v_");
            let Some(stock) = chunk.iter().find(|s| s.key(sina).eq_ignore_ascii_case(key)) else { continue };
            let f: Vec<_> = body.trim_matches('"').split(if sina { ',' } else { '~' }).collect();
            if let Some((name, quote)) = parse_quote_fields(sina, stock, &f) {
                out.insert(stock.symbol.clone(), (name, quote));
            }
        }
    }
    out
}

/// 解析腾讯/新浪单行报价字段（含 A 股、美股与港股）
fn parse_quote_fields(sina: bool, stock: &Stock, f: &[&str]) -> Option<(String, Quote)> {
    let (name, price, previous, stamp) = match (sina, stock.kind()) {
        (false, MarketKind::Cn | MarketKind::Us) if f.len() > 30 => {
            let format = if stock.us() { "%Y-%m-%d %H:%M:%S" } else { "%Y%m%d%H%M%S" };
            (f[1], f[3], f[4], NaiveDateTime::parse_from_str(f[30], format).ok())
        }
        (false, MarketKind::Hk) if f.len() > 30 => (
            f[1],
            f[3],
            f[4],
            NaiveDateTime::parse_from_str(f[30], "%Y/%m/%d %H:%M:%S").ok(),
        ),
        (true, MarketKind::Us) if f.len() > 26 => {
            // 字段 3 是北京时间，字段 25 才是常规盘最后成交的纽约时间，精度为分钟。
            let now = Utc::now().with_timezone(&New_York);
            let local = f[25].rsplit_once(' ').and_then(|(trade, _)| {
                let parse = |year| NaiveDateTime::parse_from_str(
                    &format!("{year} {trade}"), "%Y %b %d %I:%M%p").ok();
                let time = parse(now.year())?;
                if time.date() > now.date_naive() { parse(now.year() - 1) } else { Some(time) }
            });
            (f[0], f[1], f[26], local)
        }
        (true, MarketKind::Hk) if f.len() > 18 => {
            let stamp = format!("{} {}", f[17], f[18]);
            (
                f[1],
                f[6],
                f[3],
                NaiveDateTime::parse_from_str(&stamp, "%Y/%m/%d %H:%M").ok(),
            )
        }
        (true, MarketKind::Cn) if f.len() > 31 => {
            let stamp = format!("{} {}", f[30], f[31]);
            (f[0], f[3], f[2], NaiveDateTime::parse_from_str(&stamp, "%Y-%m-%d %H:%M:%S").ok())
        }
        _ => return None,
    };
    let (price, previous, time) = (positive(price)?, positive(previous)?, stamp?);
    let live = stock.minute(&time.format("%H%M").to_string());
    Some((
        name.to_string(),
        Quote {
            price,
            previous,
            as_of: Some(normalize_quote_time(stock.kind(), time)),
            live,
            ..Default::default()
        },
    ))
}

fn crypto_time_from_ms(ms: i64) -> Option<NaiveDateTime> {
    if ms <= 0 {
        return None;
    }
    let dt = chrono::Local.timestamp_millis_opt(ms).single()?;
    dt.with_nanosecond(0).map(|time| time.naive_local())
}

fn crypto_now() -> NaiveDateTime {
    let now = chrono::Local::now();
    now.with_nanosecond(0)
        .map(|time| time.naive_local())
        .unwrap_or_else(|| now.naive_local())
}

/// 加密货币实时报价：Binance 批量 24h 行情为主，缺失或不可达时逐币种回退 OKX 公开行情
pub(super) async fn crypto_batch(
    client: &reqwest::Client,
    stocks: &[&Stock],
) -> HashMap<String, (String, Quote)> {
    let mut out = HashMap::new();
    let crypto_stocks: Vec<&Stock> = stocks.iter().copied().filter(|stock| stock.crypto()).collect();
    for chunk in crypto_stocks.chunks(30) {
        let symbols: Vec<String> = chunk.iter().map(|s| format!("{}USDT", s.code())).collect();
        let mut url = reqwest::Url::parse("https://api.binance.com/api/v3/ticker/24hr").unwrap();
        if let Ok(encoded) = serde_json::to_string(&symbols) {
            url.query_pairs_mut().append_pair("symbols", &encoded);
        }
        if let Some(text) = read_plain(client.get(url)).await
            && let Ok(rows) = serde_json::from_str::<serde_json::Value>(&text)
            && let Some(arr) = rows.as_array()
        {
            for row in arr {
                let raw_symbol = row["symbol"].as_str().unwrap_or("").to_ascii_uppercase();
                let Some(base) = raw_symbol.strip_suffix("USDT") else { continue };
                let Some(stock) = chunk.iter().copied().find(|s| s.code() == base) else { continue };
                if let Some(parsed) = parse_binance_ticker(row, stock) {
                    out.insert(stock.symbol.clone(), parsed);
                }
            }
        }
        let missing: Vec<&Stock> = chunk
            .iter()
            .copied()
            .filter(|s| !out.contains_key(&s.symbol))
            .collect();
        for stock in missing {
            let url = format!(
                "https://www.okx.com/api/v5/market/ticker?instId={}-USDT",
                stock.code()
            );
            let Some(text) = read_plain(client.get(url)).await else { continue };
            let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            if let Some(parsed) = parse_okx_ticker(&json, stock) {
                out.insert(stock.symbol.clone(), parsed);
            }
        }
    }
    out
}

fn quote_from_crypto(price: f64, previous: f64, close_ms: i64, stock: &Stock) -> Option<(String, Quote)> {
    if price <= 0.0 || previous <= 0.0 {
        return None;
    }
    let as_of = crypto_time_from_ms(close_ms).unwrap_or_else(crypto_now);
    let live = stock.minute(&as_of.format("%H:%M").to_string());
    Some((
        crypto_display_name(stock.code()),
        Quote {
            price,
            previous,
            stale: false,
            as_of: Some(as_of),
            live,
            ..Default::default()
        },
    ))
}

/// 解析 Binance 24h 行情单条记录
fn parse_binance_ticker(row: &serde_json::Value, stock: &Stock) -> Option<(String, Quote)> {
    let price = row["lastPrice"].as_str().and_then(positive)?;
    let mut previous = row["prevClosePrice"].as_str().and_then(positive).unwrap_or(0.0);
    if previous <= 0.0 {
        previous = row["openPrice"].as_str().and_then(positive).unwrap_or(0.0);
    }
    if previous <= 0.0
        && let Some(pct) = row["priceChangePercent"]
            .as_str()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && *v > -100.0)
    {
        previous = price / (1.0 + pct / 100.0);
    }
    let close_ms = row["closeTime"]
        .as_i64()
        .or_else(|| row["closeTime"].as_str().and_then(|s| s.parse().ok()))
        .unwrap_or(0);
    quote_from_crypto(price, previous, close_ms, stock)
}

/// 解析 OKX 公开行情兜底响应
fn parse_okx_ticker(json: &serde_json::Value, stock: &Stock) -> Option<(String, Quote)> {
    let ticker = &json["data"][0];
    let price = ticker["last"].as_str().and_then(positive)?;
    let previous = ticker["open24h"].as_str().and_then(positive)?;
    let ts = ticker["ts"].as_str().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0);
    quote_from_crypto(price, previous, ts, stock)
}

type Series = (NaiveDate, BTreeMap<u16, f64>);

// 分时源按市场选择，与用户指定的快照源和自动切源计数独立。
pub(super) async fn history(
    client: &reqwest::Client,
    stock: &Stock,
    day: NaiveDate,
    last: Option<u16>,
) -> Option<BTreeMap<u16, f64>> {
    let usable = |(date, points): &Series| {
        *date == day && points.keys().next_back().copied() >= last
    };
    if stock.crypto() {
        return crypto_minutes(client, stock).await.filter(usable).map(|(_, points)| points);
    }
    if stock.us() {
        return minutes(client, stock, true).await.filter(usable).map(|(_, points)| points);
    }
    let primary = minutes(client, stock, false).await.filter(usable);
    if primary.as_ref().is_none_or(|(_, points)| points.len() < 2) {
        let backup = minutes(client, stock, true).await.filter(usable);
        return backup.or(primary).map(|(_, points)| points);
    }
    primary.map(|(_, points)| points)
}

fn collect_crypto_rows(rows: &mut Vec<(i64, f64)>, stock: &Stock) -> Option<Series> {
    rows.retain(|(ms, price)| *ms > 0 && price.is_finite() && *price > 0.0);
    rows.sort_by_key(|(ms, _)| *ms);
    let mut points = BTreeMap::new();
    let mut date = String::new();
    for (ms, price) in rows.iter().copied() {
        let Some(time) = crypto_time_from_ms(ms) else { continue };
        let Some(minute) = stock.minute(&time.format("%H:%M").to_string()) else { continue };
        let day = time.format("%Y%m%d").to_string();
        if day > date {
            points.clear();
            date = day.clone();
        }
        if day == date {
            points.insert(minute, price);
        }
    }
    let day = NaiveDate::parse_from_str(&date, "%Y%m%d").ok()?;
    (!points.is_empty()).then_some((day, points))
}

async fn binance_minutes(client: &reqwest::Client, stock: &Stock) -> Option<Series> {
    let url = format!(
        "https://api.binance.com/api/v3/klines?symbol={}USDT&interval=1m&limit=1500",
        stock.code()
    );
    let text = read_plain(client.get(url)).await?;
    let rows: Vec<serde_json::Value> = serde_json::from_str(&text).ok()?;
    let mut parsed = Vec::new();
    for row in rows {
        let Some(ms) = row.get(0).and_then(|v| v.as_i64()) else { continue };
        let Some(close) = row.get(4).and_then(|v| v.as_str()).and_then(positive) else { continue };
        parsed.push((ms, close));
    }
    collect_crypto_rows(&mut parsed, stock)
}

async fn okx_minutes(client: &reqwest::Client, stock: &Stock) -> Option<Series> {
    let url = format!(
        "https://www.okx.com/api/v5/market/candles?instId={}-USDT&bar=1m&limit=300",
        stock.code()
    );
    let text = read_plain(client.get(url)).await?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    let rows = json["data"].as_array()?;
    let mut parsed = Vec::new();
    for row in rows {
        let Some(ms) = row.get(0).and_then(|v| v.as_str()).and_then(|s| s.parse::<i64>().ok()) else { continue };
        let Some(close) = row.get(4).and_then(|v| v.as_str()).and_then(positive) else { continue };
        parsed.push((ms, close));
    }
    collect_crypto_rows(&mut parsed, stock)
}

async fn crypto_minutes(client: &reqwest::Client, stock: &Stock) -> Option<Series> {
    if let Some(series) = binance_minutes(client, stock).await {
        return Some(series);
    }
    okx_minutes(client, stock).await
}

async fn minutes(client: &reqwest::Client, stock: &Stock, sina: bool) -> Option<Series> {
    let key = stock.key(false);
    let url = if !sina {
        format!("https://web.ifzq.gtimg.cn/appstock/app/minute/query?code={key}")
    } else if stock.us() {
        format!("https://stock.finance.sina.com.cn/usstock/api/json_v2.php/US_MinKService.getMinK?symbol={}&type=1", stock.code())
    } else {
        format!("https://quotes.sina.cn/cn/api/jsonp_v2.php/var%20data=/CN_MarketDataService.getKLineData?symbol={key}&scale=1&ma=no&datalen=300")
    };
    let text = read(client.get(url)).await?;
    let mut points = BTreeMap::new();
    let mut date = String::new();
    if sina {
        let rows: Vec<serde_json::Value> = serde_json::from_str(&text[text.find('[')?..=text.rfind(']')?]).ok()?;
        for row in rows {
            let Some((day, time)) = row["day"].as_str().or(row["d"].as_str()).and_then(|d| d.split_once(' ')) else { continue };
            let Some(minute) = stock.minute(time) else { continue };
            let value = row.get("close").or(row.get("c"))?;
            let Some(price) = positive(value.as_str().unwrap_or(&value.to_string())) else { continue };
            let day = day.replace('-', "");
            if day > date { points.clear(); date.clone_from(&day); }
            if day == date { points.insert(minute, price); }
        }
    } else {
        let json: serde_json::Value = serde_json::from_str(&text).ok()?;
        let data = &json["data"][&key]["data"];
        date = data["date"].as_str().unwrap_or_default().replace('-', "");
        for row in data["data"].as_array()? {
            let mut fields = row.as_str()?.split_whitespace();
            if let (Some(t), Some(v)) = (fields.next().and_then(|s| stock.minute(s)), fields.next().and_then(positive)) {
                points.insert(t, v);
            }
        }
    }
    let day = NaiveDate::parse_from_str(&date, "%Y%m%d").ok()?;
    (!points.is_empty()).then_some((day, points))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn stock(symbol: &str) -> Stock {
        Stock { symbol: symbol.to_string(), name: String::new(), taskbar: false }
    }

    #[test]
    fn tencent_and_sina_hk_quotes_parse_price_previous_and_minute() {
        let hk = stock("HK:00700");
        let tencent = "100~腾讯控股~00700~341.000~342.000~343.400~19393266.0~0~0~341.000~0~0~0~0~0~0~0~0~0~341.000~0~0~0~0~0~0~0~0~0~19393266.0~2026/12/18 15:59:51~-1.000~-0.29~347.600~339.000~341.000~19393266.0~6627108527.740~0~12.45";
        let fields: Vec<_> = tencent.split('~').collect();
        let (name, quote) = parse_quote_fields(false, &hk, &fields).unwrap();
        assert_eq!(name, "腾讯控股");
        assert!((quote.price - 341.0).abs() < 1e-9);
        assert!((quote.previous - 342.0).abs() < 1e-9);
        assert_eq!(quote.live, Some(330));
        assert!((quote.change(quote.price) - (-0.2924)).abs() < 0.01);

        let sina = "TENCENT,腾讯控股,343.400,342.000,347.600,339.000,341.000,-1.000,-0.292,341.00000,341.20001,6627108527,19393266,0.000,0.000,631.641,333.000,2026/12/18,15:59";
        let fields: Vec<_> = sina.split(',').collect();
        let (name, quote) = parse_quote_fields(true, &hk, &fields).unwrap();
        assert_eq!(name, "腾讯控股");
        assert!((quote.price - 341.0).abs() < 1e-9);
        assert!((quote.previous - 342.0).abs() < 1e-9);
        assert_eq!(quote.live, Some(330));
    }

    #[test]
    fn crypto_ticker_parsers_cover_binance_and_okx_fallback() {
        let btc = stock("CRYPTO:BTC");
        let ts = chrono::Local
            .with_ymd_and_hms(2026, 1, 2, 9, 30, 15)
            .single()
            .unwrap()
            .timestamp_millis();
        let row = serde_json::json!({
            "symbol": "BTCUSDT",
            "lastPrice": "47128.41000000",
            "prevClosePrice": "44860.18000000",
            "closeTime": ts
        });
        let (name, quote) = parse_binance_ticker(&row, &btc).unwrap();
        assert_eq!(name, "比特币");
        assert!((quote.price - 47128.41).abs() < 1e-6);
        assert!((quote.previous - 44860.18).abs() < 1e-6);
        assert_eq!(quote.live, Some(570));
        assert!(!quote.stale);

        // 缺少昨收时按 priceChangePercent 反推
        let row = serde_json::json!({
            "symbol": "BTCUSDT",
            "lastPrice": "110",
            "priceChangePercent": "10",
            "closeTime": ts
        });
        let (_, quote) = parse_binance_ticker(&row, &btc).unwrap();
        assert!((quote.previous - 100.0).abs() < 1e-6);

        let okx = serde_json::json!({
            "data": [{ "last": "47128.2", "open24h": "44870.9", "ts": ts.to_string() }]
        });
        let (name, quote) = parse_okx_ticker(&okx, &btc).unwrap();
        assert_eq!(name, "比特币");
        assert!((quote.price - 47128.2).abs() < 1e-6);
        assert!((quote.previous - 44870.9).abs() < 1e-6);
        assert_eq!(quote.live, Some(570));
    }

    #[test]
    fn crypto_minute_series_keeps_latest_day_and_filters_invalid_rows() {
        let btc = stock("CRYPTO:BTC");
        let ts1 = chrono::Local
            .with_ymd_and_hms(2026, 1, 2, 9, 30, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let ts2 = chrono::Local
            .with_ymd_and_hms(2026, 1, 2, 9, 31, 0)
            .single()
            .unwrap()
            .timestamp_millis();
        let mut rows = vec![(ts2, 47100.0), (0, 1.0), (ts1, 47099.5), (ts1 + 1000, -1.0)];
        let (day, points) = collect_crypto_rows(&mut rows, &btc).unwrap();
        assert_eq!(day, NaiveDate::from_ymd_opt(2026, 1, 2).unwrap());
        assert_eq!(points.get(&570), Some(&47099.5));
        assert_eq!(points.get(&571), Some(&47100.0));
        assert_eq!(points.len(), 2);
    }

    /// 集成测试：真实访问公开行情源，验证港股/加密货币搜索、报价与分时链路
    #[test]
    #[ignore = "requires network: market feeds"]
    fn live_hk_and_crypto_search_quote_and_history() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let client = reqwest::Client::new();
            // 搜索：港股中英文/代码与加密货币代码均返回规范自选
            let hk_results = search("腾讯", Source::Auto).await;
            assert!(hk_results.iter().any(|s| s.symbol == "HK:00700"));
            let crypto_results = search("btc", Source::Auto).await;
            assert!(crypto_results.iter().any(|s| s.symbol == "CRYPTO:BTC"));

            // 港股实时报价与分时：复用腾讯/新浪源
            let hk = Stock { symbol: "HK:00700".to_string(), name: "腾讯控股".to_string(), taskbar: false };
            let hk_ref = [&hk];
            let mut hk_quotes = batch(&client, &hk_ref, false).await;
            if hk_quotes.is_empty() {
                hk_quotes = batch(&client, &hk_ref, true).await;
            }
            let (_, hk_quote) = hk_quotes.get("HK:00700").expect("HK quote");
            assert!(hk_quote.price > 0.0 && hk_quote.previous > 0.0);
            let hk_day = hk_quote.as_of.expect("HK as_of").date();
            let hk_points = history(&client, &hk, hk_day, None).await.expect("HK history");
            assert!(!hk_points.is_empty());

            // 加密货币实时报价与 1 分钟序列（Binance 主源 / OKX 兜底）
            let btc = Stock { symbol: "CRYPTO:BTC".to_string(), name: "比特币".to_string(), taskbar: false };
            let eth = Stock { symbol: "CRYPTO:ETH".to_string(), name: "以太坊".to_string(), taskbar: false };
            let refs = [&btc, &eth];
            let crypto_quotes = crypto_batch(&client, &refs).await;
            for symbol in ["CRYPTO:BTC", "CRYPTO:ETH"] {
                let (_, quote) = crypto_quotes.get(symbol).unwrap_or_else(|| panic!("{symbol} quote"));
                assert!(quote.price > 0.0 && quote.previous > 0.0 && quote.live.is_some());
            }
            let btc_quote = &crypto_quotes.get("CRYPTO:BTC").unwrap().1;
            let btc_day = btc_quote.as_of.expect("BTC as_of").date();
            let btc_points = history(&client, &btc, btc_day, None).await.expect("BTC history");
            assert!(!btc_points.is_empty());
            assert!(btc_points.keys().all(|minute| *minute <= btc.last_minute()));
        });
    }
}
