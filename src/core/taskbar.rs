use std::collections::BTreeMap;

use crate::core::market::{Colors, Quote, Stock, format_price};
use crate::core::model::{ProviderStatus, QuotaSnapshot};

/// 双环左右各 25° 间隙，扣除间隙后的圆周按上 1/3（5h）、下 2/3（周）分配。
pub const RING_GAP_RAD: f32 = 25.0 * std::f32::consts::PI / 180.0;
pub const RING_TOP_SPAN: f32 = (std::f32::consts::TAU - RING_GAP_RAD * 2.0) / 3.0;
pub const RING_BOTTOM_SPAN: f32 = (std::f32::consts::TAU - RING_GAP_RAD * 2.0) * 2.0 / 3.0;
/// 上弧以 12 点方向居中，下弧以 6 点方向居中；两端分别从左向右侧填充。
pub const RING_TOP_START: f32 = std::f32::consts::PI * 1.5 - RING_TOP_SPAN * 0.5;
pub const RING_BOTTOM_START: f32 = std::f32::consts::PI * 0.5 + RING_BOTTOM_SPAN * 0.5;

/// 任务栏 Token 样式共享展示数据（状态条与设置预览共用）
#[derive(Clone, Debug, PartialEq)]
pub struct TokenDisplay {
    pub primary_used: Option<f32>,
    pub secondary_used: Option<f32>,
    pub primary_label: &'static str,
    pub single_text: String,
    pub line1_text: String,
    pub line2_text: Option<String>,
    pub is_error: bool,
}

pub fn token_display(snapshot: &QuotaSnapshot) -> TokenDisplay {
    let selection = snapshot.select_taskbar_metrics();
    match selection.primary {
        Some(primary) => {
            let primary_text = format!("{:.0}%", primary.used_percent);
            let secondary_text = selection
                .secondary
                .map(|window| format!("{:.0}%", window.used_percent));
            let primary_label = selection.primary_label;
            let line1_text = if !primary_label.is_empty() {
                format!("{primary_label} {primary_text}")
            } else {
                primary_text.clone()
            };
            TokenDisplay {
                primary_used: Some(primary.used_percent),
                secondary_used: selection.secondary.map(|window| window.used_percent),
                primary_label,
                single_text: primary_text,
                line1_text,
                line2_text: secondary_text.map(|text| format!("7d {text}")),
                is_error: false,
            }
        }
        None if matches!(snapshot.status, ProviderStatus::Ok) => TokenDisplay {
            primary_used: None,
            secondary_used: None,
            primary_label: "",
            single_text: "--".to_string(),
            line1_text: "--".to_string(),
            line2_text: None,
            is_error: false,
        },
        None => TokenDisplay {
            primary_used: None,
            secondary_used: None,
            primary_label: "",
            single_text: "!".to_string(),
            line1_text: "!".to_string(),
            line2_text: None,
            is_error: true,
        },
    }
}

/// 任务栏股票样式共享展示数据（状态条与设置预览共用）
#[derive(Clone, Debug, PartialEq)]
pub struct StockDisplay {
    pub name: String,
    pub price_text: String,
    pub percent_text: String,
    pub minimal_text: String,
    pub color: u32,
    pub previous: f64,
    pub points: Vec<(u16, f64)>,
    pub span: f32,
}

pub fn stock_display(stock: &Stock, quote: &Quote, scheme: Colors) -> StockDisplay {
    let raw_name = if stock.name.is_empty() {
        stock.code()
    } else {
        &stock.name
    };
    let name: String = raw_name.chars().take(5).collect();
    let percent_text = quote.percent();
    let minimal_text = quote.minimal_percent();
    let price_text = if quote.price > 0.0 {
        format_price(quote.price)
    } else {
        "--".to_string()
    };
    let mut points: Vec<(u16, f64)> = quote
        .points
        .iter()
        .map(|(&minute, &price)| (minute, price))
        .collect();
    if let Some(live) = quote.live
        && quote.price > 0.0
        && points.last().is_none_or(|(last, _)| *last < live)
    {
        points.push((live, quote.price));
    }
    StockDisplay {
        name,
        price_text,
        percent_text,
        minimal_text,
        color: quote.color(scheme),
        previous: quote.previous,
        points,
        span: stock.last_minute() as f32,
    }
}

/// 供设置预览与调试构造样本行情，不参与真实请求
pub fn sample_points() -> BTreeMap<u16, f64> {
    (0..=60)
        .map(|i| (i * 4, 100.0 + (i as f64 * 0.35).sin() * 0.8 + i as f64 * 0.02))
        .collect()
}
