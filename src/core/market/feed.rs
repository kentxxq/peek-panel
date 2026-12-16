use super::{normalize_quote_time, Quote, Source, Stock};
use chrono::{Datelike, NaiveDate, NaiveDateTime, Utc};
use chrono_tz::America::New_York;
use std::{collections::{BTreeMap, HashMap, HashSet}, time::Duration};

async fn read(req: reqwest::RequestBuilder) -> Option<String> {
    let bytes = req.timeout(Duration::from_secs(5)).header("Referer", "https://finance.sina.com.cn/")
        .send().await.ok()?.error_for_status().ok()?.bytes().await.ok()?;
    Some(std::str::from_utf8(&bytes).map(str::to_owned)
        .unwrap_or_else(|_| encoding_rs::GBK.decode(&bytes).0.into_owned()))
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
            if !matches!((*market, *kind), ("sh" | "sz", "GP-A" | "ETF") | ("us", "GP")) { continue }
            let code = match code.rsplit_once('.') {
                Some((ticker, "oq" | "n" | "am" | "ps")) if *market == "us" => ticker,
                _ => code,
            };
            let item = Stock { symbol: format!("{market}:{code}").to_uppercase(), name: name.to_string(), taskbar: false };
            if item.valid() && seen.insert(item.symbol.clone()) { found.push(item); }
        }
    }
    let mut item = Stock { symbol: query.to_uppercase(), name: String::new(), taskbar: false };
    if item.valid() && !seen.contains(&item.symbol) {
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
    let base = if sina { "https://hq.sinajs.cn/list=" } else { "https://qt.gtimg.cn/q=" };
    for chunk in stocks.chunks(60) {
        let keys = chunk.iter().map(|s| s.key(sina)).collect::<Vec<_>>().join(",");
        let Some(text) = read(client.get(format!("{base}{keys}"))).await else { continue };
        for line in text.split(';') {
            let Some((id, body)) = line.trim().split_once('=') else { continue };
            let key = id.trim_start_matches("var hq_str_").trim_start_matches("v_");
            let Some(stock) = chunk.iter().find(|s| s.key(sina).eq_ignore_ascii_case(key)) else { continue };
            let f: Vec<_> = body.trim_matches('"').split(if sina { ',' } else { '~' }).collect();
            let (name, price, previous, stamp) = match (sina, stock.us()) {
                (false, us) if f.len() > 30 => {
                    let format = if us { "%Y-%m-%d %H:%M:%S" } else { "%Y%m%d%H%M%S" };
                    (f[1], f[3], f[4], NaiveDateTime::parse_from_str(f[30], format).ok())
                }
                (true, true) if f.len() > 26 => {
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
                (true, false) if f.len() > 31 => {
                    let stamp = format!("{} {}", f[30], f[31]);
                    (f[0], f[3], f[2], NaiveDateTime::parse_from_str(&stamp, "%Y-%m-%d %H:%M:%S").ok())
                }
                _ => continue,
            };
            let (Some(price), Some(previous), Some(time)) = (positive(price), positive(previous), stamp)
                else { continue };
            let live = stock.minute(&time.format("%H%M").to_string());
            out.insert(stock.symbol.clone(), (name.to_string(), Quote {
                price, previous, as_of: Some(normalize_quote_time(stock.us(), time)), live, ..Default::default()
            }));
        }
    }
    out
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
