use super::*;
use gpui::{Bounds, FontWeight, Pixels, relative, rgb, rgba};
use crate::core::config::{
    ProviderConfig, TaskbarBoundsMode, TaskbarStockStyle, TaskbarTextSize, TaskbarTokenStyle,
};
use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow};
use crate::core::taskbar::{
    RING_BOTTOM_SPAN, RING_BOTTOM_START, RING_BOX, RING_RADIUS, RING_STROKE, RING_TOP_SPAN,
    RING_TOP_START, StockDisplay, TokenDisplay, sample_points, stock_display, token_display,
    token_progress_rows,
};

#[derive(Clone, Copy)]
enum PreviewIconKind {
    Codex,
    Antigravity,
    OpenCode,
    Generic,
}

const PREVIEW_ICON_CODEX: &[u8] = include_bytes!("../../../assets/providers/codex-dark.png");
const PREVIEW_ICON_ANTIGRAVITY: &[u8] = include_bytes!("../../../assets/providers/antigravity.png");
const PREVIEW_ICON_OPENCODE: &[u8] = include_bytes!("../../../assets/providers/opencode-dark.png");
const PREVIEW_GENERIC_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><polyline points="2 12 7 12 10 4 14 20 17 12 22 12"/></svg>"##;

const TOKEN_STYLES: [TaskbarTokenStyle; 5] = [
    TaskbarTokenStyle::CompactSingle,
    TaskbarTokenStyle::TwoLine,
    TaskbarTokenStyle::BigDigits,
    TaskbarTokenStyle::ProgressBars,
    TaskbarTokenStyle::Rings,
];

const STOCK_STYLES: [TaskbarStockStyle; 6] = [
    TaskbarStockStyle::CompactSingle,
    TaskbarStockStyle::TwoLine,
    TaskbarStockStyle::BigDigits,
    TaskbarStockStyle::PriceQuote,
    TaskbarStockStyle::IntradayChart,
    TaskbarStockStyle::MinimalChange,
];

fn token_style_label(style: TaskbarTokenStyle) -> String {
    match style {
        TaskbarTokenStyle::CompactSingle => {
            crate::tr!("settings.taskbar.token.compact_single").into_owned()
        }
        TaskbarTokenStyle::TwoLine => {
            crate::tr!("settings.taskbar.token.two_line").into_owned()
        }
        TaskbarTokenStyle::BigDigits => {
            crate::tr!("settings.taskbar.token.big_digits").into_owned()
        }
        TaskbarTokenStyle::ProgressBars => {
            crate::tr!("settings.taskbar.token.progress_bars").into_owned()
        }
        TaskbarTokenStyle::Rings => crate::tr!("settings.taskbar.token.rings").into_owned(),
    }
}

fn stock_style_label(style: TaskbarStockStyle) -> String {
    match style {
        TaskbarStockStyle::CompactSingle => {
            crate::tr!("settings.taskbar.stock.compact_single").into_owned()
        }
        TaskbarStockStyle::TwoLine => {
            crate::tr!("settings.taskbar.stock.two_line").into_owned()
        }
        TaskbarStockStyle::BigDigits => {
            crate::tr!("settings.taskbar.stock.big_digits").into_owned()
        }
        TaskbarStockStyle::PriceQuote => {
            crate::tr!("settings.taskbar.stock.price_quote").into_owned()
        }
        TaskbarStockStyle::IntradayChart => {
            crate::tr!("settings.taskbar.stock.intraday").into_owned()
        }
        TaskbarStockStyle::MinimalChange => {
            crate::tr!("settings.taskbar.stock.minimal").into_owned()
        }
    }
}

#[derive(Clone, Copy)]
struct PreviewTextMetrics {
    ordinary: f32,
    big: f32,
    icon: f32,
    line: f32,
    tight_line: f32,
    big_line: f32,
}

fn preview_text_metrics(text_size: TaskbarTextSize) -> PreviewTextMetrics {
    match text_size {
        TaskbarTextSize::Large => PreviewTextMetrics {
            ordinary: 14.0,
            big: 18.0,
            icon: 18.0,
            line: 18.0,
            tight_line: 17.0,
            big_line: 22.0,
        },
        TaskbarTextSize::Small => PreviewTextMetrics {
            ordinary: 12.0,
            big: 16.0,
            icon: 16.0,
            line: 16.0,
            tight_line: 15.0,
            big_line: 20.0,
        },
    }
}

/// 深色任务栏模拟槽底色（在浅色设置页中示意真实深色任务栏背景）
pub(super) const PREVIEW_TASKBAR_BG: u32 = 0x101827;

fn preview_shell(content: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .h(px(40.0))
        .px(px(4.0))
        .child(content)
        .into_any_element()
}

fn preview_token_icon(kind: PreviewIconKind, size: f32) -> AnyElement {
    match kind {
        PreviewIconKind::Codex => gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            PREVIEW_ICON_CODEX.to_vec(),
        )))
        .w(px(size))
        .h(px(size))
        .into_any_element(),
        PreviewIconKind::Antigravity => gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            PREVIEW_ICON_ANTIGRAVITY.to_vec(),
        )))
        .w(px(size))
        .h(px(size))
        .into_any_element(),
        PreviewIconKind::OpenCode => gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
            gpui::ImageFormat::Png,
            PREVIEW_ICON_OPENCODE.to_vec(),
        )))
        .w(px(size))
        .h(px(size))
        .into_any_element(),
        PreviewIconKind::Generic => gpui::svg()
            .data(PREVIEW_GENERIC_SVG)
            .w(px(size))
            .h(px(size))
            .text_color(rgb(theme::TEXT_SECONDARY))
            .into_any_element(),
    }
}

fn preview_bar(width: f32, height: f32, percent: f32, color: gpui::Rgba) -> AnyElement {
    let ratio = (percent / 100.0).clamp(0.0, 1.0);
    div()
        .w(px(width))
        .h(px(height))
        .rounded(px(height * 0.5))
        .bg(rgba(0xFFFFFF28))
        .overflow_hidden()
        .child(
            div()
                .h_full()
                .w(relative(ratio))
                .rounded(px(height * 0.5))
                .bg(color),
        )
        .into_any_element()
}

fn preview_arc_path(
    cx: f32,
    cy: f32,
    radius: f32,
    start: f32,
    sweep: f32,
    stroke: f32,
) -> Option<gpui::Path> {
    let mut builder = gpui::PathBuilder::stroke(px(stroke));
    let steps = ((sweep.abs() / (std::f32::consts::PI / 24.0)).ceil() as i32).max(2);
    for index in 0..=steps {
        let angle = start + sweep * index as f32 / steps as f32;
        let p = gpui::point(
            px(cx + radius * angle.cos()),
            px(cy + radius * angle.sin()),
        );
        if index == 0 {
            builder.move_to(p);
        } else {
            builder.line_to(p);
        }
    }
    builder.build().ok()
}

fn paint_preview_arc(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    radius: f32,
    stroke: f32,
    start: f32,
    sweep: f32,
    color: gpui::Rgba,
) {
    if sweep.abs() < 0.001 {
        return;
    }
    let ox = f32::from(bounds.origin.x);
    let oy = f32::from(bounds.origin.y);
    let size = f32::from(bounds.size.width).min(f32::from(bounds.size.height));
    let k = size / RING_BOX;
    let cx = ox + f32::from(bounds.size.width) * 0.5;
    let cy = oy + f32::from(bounds.size.height) * 0.5;
    if let Some(path) = preview_arc_path(cx, cy, radius * k, start, sweep, stroke * k) {
        window.paint_path(path, color);
    }
}

fn preview_token_style(
    style: TaskbarTokenStyle,
    display: &TokenDisplay,
    icon_kind: PreviewIconKind,
    text_size: TaskbarTextSize,
) -> AnyElement {
    let pm = preview_text_metrics(text_size);
    let primary_color = if display.is_error {
        rgb(theme::TextPalette::LIGHT.color_crit)
    } else if let Some(used) = display.primary_used {
        theme::TextPalette::LIGHT.usage_color(used)
    } else {
        rgb(theme::TEXT_PRIMARY)
    };
    let icon = preview_token_icon(icon_kind, pm.icon);
    let inner = match style {
        TaskbarTokenStyle::CompactSingle => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(icon)
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(primary_color)
                    .child(display.single_text.clone()),
            )
            .into_any_element(),
        TaskbarTokenStyle::TwoLine => {
            let first = div()
                .text_size(px(pm.ordinary))
                .line_height(px(pm.tight_line))
                .font_weight(FontWeight::MEDIUM)
                .text_color(primary_color)
                .child(display.line1_text.clone());
            let mut col = div().flex().flex_col().items_start().child(first);
            if let Some(line2) = display.line2_text.clone() {
                let line2_color = display
                    .secondary_used
                    .map(|used| theme::TextPalette::LIGHT.usage_color(used))
                    .unwrap_or_else(|| rgb(theme::TEXT_PRIMARY));
                col = col.child(
                    div()
                        .text_size(px(pm.ordinary))
                        .line_height(px(pm.tight_line))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(line2_color)
                        .child(line2),
                );
            }
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon)
                .child(col)
                .into_any_element()
        }
        TaskbarTokenStyle::BigDigits => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(icon)
            .child(
                div()
                    .text_size(px(pm.big))
                    .line_height(px(pm.big_line))
                    .font_weight(FontWeight::BOLD)
                    .text_color(primary_color)
                    .child(display.single_text.clone()),
            )
            .into_any_element(),
        TaskbarTokenStyle::ProgressBars => {
            let visual = if display.primary_used.is_some() {
                let rows = token_progress_rows(display);
                let mut col = div().flex().flex_col().justify_center().gap(px(2.0));
                for row in rows {
                    let bar_color = theme::TextPalette::LIGHT.usage_color(row.used_percent);
                    let mut row_el = div().flex().items_center().gap(px(2.5));
                    if !row.period.is_empty() {
                        row_el = row_el.child(
                            div()
                                .text_size(px(pm.ordinary))
                                .line_height(px(pm.tight_line))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::TEXT_SECONDARY))
                                .child(row.period),
                        );
                    }
                    row_el = row_el.child(preview_bar(24.0, 4.0, row.used_percent, bar_color));
                    col = col.child(row_el);
                }
                col.into_any_element()
            } else {
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(primary_color)
                    .child(display.single_text.clone())
                    .into_any_element()
            };
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon)
                .child(visual)
                .into_any_element()
        }
        TaskbarTokenStyle::Rings => {
            if let Some(primary) = display.primary_used {
                let secondary = display.secondary_used;
                let primary_color = theme::TextPalette::LIGHT.usage_color(primary);
                let secondary_color = secondary
                    .map(|value| theme::TextPalette::LIGHT.usage_color(value));
                div()
                    .relative()
                    .w(px(RING_BOX))
                    .h(px(RING_BOX))
                    .child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let track = rgba(0xFFFFFF48);
                                if let Some(secondary) = secondary {
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        RING_TOP_START,
                                        RING_TOP_SPAN,
                                        track,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        RING_TOP_START,
                                        RING_TOP_SPAN * (primary / 100.0).clamp(0.0, 1.0),
                                        primary_color,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        RING_BOTTOM_START,
                                        -RING_BOTTOM_SPAN,
                                        track,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        RING_BOTTOM_START,
                                        -RING_BOTTOM_SPAN
                                            * (secondary / 100.0).clamp(0.0, 1.0),
                                        secondary_color.unwrap_or(primary_color),
                                    );
                                } else {
                                    let full = std::f32::consts::TAU;
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        0.0,
                                        full,
                                        track,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        RING_RADIUS,
                                        RING_STROKE,
                                        -std::f32::consts::FRAC_PI_2,
                                        full * (primary / 100.0).clamp(0.0, 1.0),
                                        primary_color,
                                    );
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(8.0))
                            .left(px(8.0))
                            .child(preview_token_icon(icon_kind, 16.0)),
                    )
                    .into_any_element()
            } else {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(icon)
                    .child(
                        div()
                            .text_size(px(pm.ordinary))
                            .line_height(px(pm.line))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(primary_color)
                            .child(display.single_text.clone()),
                    )
                    .into_any_element()
            }
        }
    };
    preview_shell(inner)
}

fn preview_stock_chart(stock: &StockDisplay) -> AnyElement {
    let points = stock.points.clone();
    let previous = stock.previous;
    let span = stock.span.max(1.0);
    let color = stock.color;
    div()
        .w(px(42.0))
        .h(px(22.0))
        .child(gpui::canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if previous <= 0.0 || points.is_empty() {
                    return;
                }
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let mid = oy + h * 0.5;
                let max_dev = points
                    .iter()
                    .map(|(_, price)| (price - previous).abs())
                    .fold(previous * 0.001, f64::max)
                    .max(1e-9);
                let amp = (h * 0.5 - 1.5).max(1.0);
                let map = |(minute, price): (u16, f64)| {
                    let ratio = (minute as f32 / span).clamp(0.0, 1.0);
                    let delta = ((price - previous) / max_dev).clamp(-1.0, 1.0) as f32;
                    gpui::point(px(ox + w * ratio), px(mid - amp * delta))
                };
                for pair in points.windows(2) {
                    if pair[0].0 == pair[1].0 || pair[1].0 as i32 - pair[0].0 as i32 > 1 {
                        continue;
                    }
                    let mut builder = gpui::PathBuilder::stroke(px(1.3));
                    builder.move_to(map(pair[0]));
                    builder.line_to(map(pair[1]));
                    if let Ok(path) = builder.build() {
                        window.paint_path(path, rgb(color));
                    }
                }
            },
        ).size_full())
        .into_any_element()
}

fn preview_stock_style(
    style: TaskbarStockStyle,
    stock: &StockDisplay,
    text_size: TaskbarTextSize,
) -> AnyElement {
    let pm = preview_text_metrics(text_size);
    let stock_color = rgb(stock.color);
    let name_color = rgb(theme::TEXT_PRIMARY);
    let inner = match style {
        TaskbarStockStyle::CompactSingle => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(stock_color)
                    .child(stock.percent_text.clone()),
            )
            .into_any_element(),
        TaskbarStockStyle::TwoLine => div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.tight_line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.tight_line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(stock_color)
                    .child(stock.percent_text.clone()),
            )
            .into_any_element(),
        TaskbarStockStyle::BigDigits => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(pm.big))
                    .line_height(px(pm.big_line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(pm.big))
                    .line_height(px(pm.big_line))
                    .font_weight(FontWeight::BOLD)
                    .text_color(stock_color)
                    .child(stock.percent_text.clone()),
            )
            .into_any_element(),
        TaskbarStockStyle::PriceQuote => div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.tight_line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_size(px(pm.ordinary))
                            .line_height(px(pm.tight_line))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_color)
                            .child(stock.price_text.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(pm.ordinary))
                            .line_height(px(pm.tight_line))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(stock_color)
                            .child(stock.percent_text.clone()),
                    ),
            )
            .into_any_element(),
        TaskbarStockStyle::IntradayChart => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(pm.ordinary))
                            .line_height(px(pm.tight_line))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_color)
                            .child(stock.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(pm.ordinary))
                            .line_height(px(pm.tight_line))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(stock_color)
                            .child(stock.percent_text.clone()),
                    ),
            )
            .child(preview_stock_chart(stock))
            .into_any_element(),
        TaskbarStockStyle::MinimalChange => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(pm.ordinary))
                    .line_height(px(pm.line))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(stock_color)
                    .child(stock.minimal_text.clone()),
            )
            .into_any_element(),
    };
    preview_shell(inner)
}


impl SettingsView {
    fn preview_snapshot(&self) -> Option<QuotaSnapshot> {
        self.store
            .list()
            .into_iter()
            .find(|snap| !snap.windows.is_empty() || snap.primary.is_some())
    }

    fn token_preview_icon(&self) -> PreviewIconKind {
        let Some(snapshot) = self.preview_snapshot() else {
            return PreviewIconKind::Codex;
        };
        let cfg = self.ui_state.config_snapshot();
        if let Some(provider) = cfg
            .providers
            .iter()
            .find(|provider| provider.id() == snapshot.provider_id)
        {
            return match provider {
                ProviderConfig::Codex { .. } => PreviewIconKind::Codex,
                ProviderConfig::Agy { .. } => PreviewIconKind::Antigravity,
                ProviderConfig::OpenCode { .. } => PreviewIconKind::OpenCode,
                ProviderConfig::Command { .. }
                | ProviderConfig::Http { .. }
                | ProviderConfig::Glm { .. }
                | ProviderConfig::Kimi { .. }
                | ProviderConfig::Minimax { .. }
                | ProviderConfig::OpenKodo { .. }
                | ProviderConfig::CommandGo { .. }
                | ProviderConfig::ClaudeCode { .. }
                | ProviderConfig::Copilot { .. }
                | ProviderConfig::Gemini { .. } => PreviewIconKind::Generic,
            };
        }
        let id = snapshot.provider_id.to_lowercase();
        let name = snapshot.display_name.to_lowercase();
        if id == "codex" || id.contains("codex") || name.contains("codex") {
            PreviewIconKind::Codex
        } else if id == "agy"
            || id == "antigravity"
            || id.contains("antigravity")
            || name.contains("antigravity")
        {
            PreviewIconKind::Antigravity
        } else if id == "opencode"
            || id.contains("opencode")
            || name.contains("opencode")
        {
            PreviewIconKind::OpenCode
        } else {
            PreviewIconKind::Generic
        }
    }

    fn token_preview_data(&self) -> TokenDisplay {
        if let Some(snapshot) = self.preview_snapshot() {
            return token_display(&snapshot);
        }
        let sample = QuotaSnapshot {
            provider_id: "codex".to_string(),
            display_name: "Codex".to_string(),
            status: ProviderStatus::Ok,
            primary: None,
            windows: vec![
                QuotaWindow {
                    id: "5h".to_string(),
                    label: "5h".to_string(),
                    used_percent: 46.0,
                    remaining_percent: 54.0,
                    reset_at: None,
                    subtitle: None,
                    window_minutes: Some(300),
                },
                QuotaWindow {
                    id: "7d".to_string(),
                    label: "7d".to_string(),
                    used_percent: 68.0,
                    remaining_percent: 32.0,
                    reset_at: None,
                    subtitle: None,
                    window_minutes: Some(10_080),
                },
            ],
            plan: None,
            updated_at: 0,
        };
        token_display(&sample)
    }

    fn stock_preview_data(&self) -> StockDisplay {
        let market = self.store.market.borrow().clone();
        if market.enabled {
            let quotes = self.store.quotes();
            for stock in &market.watchlist {
                if let Some(quote) = quotes.get(&stock.symbol)
                    && quote.previous > 0.0
                    && quote.price > 0.0
                {
                    return stock_display(stock, quote, market.color_scheme);
                }
            }
        }
        StockDisplay {
            name: "茅台".to_string(),
            price_text: "1600.00".to_string(),
            percent_text: "+1.23%".to_string(),
            minimal_text: "↑+1.23".to_string(),
            color: 0xef5056,
            previous: 1600.0,
            points: sample_points().into_iter().collect(),
            span: 241.0,
        }
    }

    pub(super) fn taskbar_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.ui_state.config_snapshot();
        let taskbar_on = self.ui_state.is_taskbar_enabled();
        let avoid_overlap = self.ui_state.is_taskbar_avoid_overlap();
        let max_items = cfg.taskbar.max_items.clamp(1, 5);
        let bounds_mode = self.ui_state.taskbar_bounds_mode();
        let offset_x = self.ui_state.taskbar_offset_x();
        let token_style = cfg.taskbar.token_style;
        let stock_style = cfg.taskbar.stock_style;
        let text_size = cfg.taskbar.text_size;
        let weak = cx.weak_entity();
        let ui_state = Arc::clone(&self.ui_state);

        sync_slider(&self.taskbar_offset_slider, offset_x as f32, window, cx);

        let taskbar_ui = Arc::clone(&ui_state);
        let taskbar_weak = weak.clone();
        let enabled_item = SettingItem::new(
            crate::tr!("settings.taskbar.enabled").into_owned(),
            SettingField::switch(
                move |_| taskbar_on,
                move |checked, cx| {
                    let result = taskbar_ui.set_taskbar_enabled(checked);
                    let _ = taskbar_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let max_labels: Vec<String> = (1..=5).map(|n| n.to_string()).collect();
        let max_title = crate::tr!("settings.taskbar.max_items").into_owned();
        let max_ui = Arc::clone(&ui_state);
        let max_weak = weak.clone();
        let max_item = SettingItem::new(
            max_title.clone(),
            SettingField::render({
                let group_label = max_title.clone();
                let ui_state = Arc::clone(&max_ui);
                let weak = max_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "taskbar-max",
                        group_label.clone(),
                        &max_labels,
                        Some(max_items.saturating_sub(1)),
                        move |ix, cx| {
                            ui_state.set_taskbar_max_items(ix + 1);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let size_labels = vec![
            crate::tr!("settings.taskbar.text_large").into_owned(),
            crate::tr!("settings.taskbar.text_small").into_owned(),
        ];
        let size_selected = Some(match text_size {
            TaskbarTextSize::Large => 0,
            TaskbarTextSize::Small => 1,
        });
        let size_title = crate::tr!("settings.taskbar.text_size").into_owned();
        let size_ui = Arc::clone(&ui_state);
        let size_weak = weak.clone();
        let size_item = SettingItem::new(
            size_title.clone(),
            SettingField::render({
                let group_label = size_title.clone();
                let ui_state = Arc::clone(&size_ui);
                let weak = size_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "tb-text-size",
                        group_label.clone(),
                        &size_labels,
                        size_selected,
                        move |ix, cx| {
                            let size = if ix == 0 {
                                TaskbarTextSize::Large
                            } else {
                                TaskbarTextSize::Small
                            };
                            ui_state.set_taskbar_text_size(size);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let basic_group = SettingGroup::new().items([enabled_item, max_item, size_item]);

        let token_preview = self.token_preview_data();
        let token_icon = self.token_preview_icon();
        let stock_preview = self.stock_preview_data();
        let token_title = crate::tr!("settings.taskbar.token_style").into_owned();
        let stock_title = crate::tr!("settings.taskbar.stock_style").into_owned();
        let token_weak = weak.clone();
        let token_ui = Arc::clone(&ui_state);
        let token_prefix = token_title.clone();
        let token_heading = token_title.clone();
        let token_item = SettingItem::render(move |_, _, cx| {
            let mut cards = h_flex().w_full().flex_wrap().gap(px(8.0));
            for (idx, style) in TOKEN_STYLES.into_iter().enumerate() {
                let card_weak = token_weak.clone();
                let card_ui = Arc::clone(&token_ui);
                let label = token_style_label(style);
                let accessibility_label = format!("{token_prefix}: {label}");
                let preview = preview_token_style(style, &token_preview, token_icon, text_size);
                cards = cards.child(selectable_card(
                    ElementId::named_usize("tb-token-style", idx),
                    label,
                    accessibility_label,
                    token_style == style,
                    preview,
                    cx,
                    move |_, _, cx| {
                        card_ui.set_taskbar_token_style(style);
                        let _ = card_weak.update(cx, |_view, cx| cx.notify());
                    },
                ));
            }
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(token_heading.clone()),
                )
                .child(cards)
                .into_any_element()
        })
        .keywords([token_title.clone()]);
        let stock_weak = weak.clone();
        let stock_ui = Arc::clone(&ui_state);
        let stock_prefix = stock_title.clone();
        let stock_heading = stock_title.clone();
        let stock_item = SettingItem::render(move |_, _, cx| {
            let mut cards = h_flex().w_full().flex_wrap().gap(px(8.0));
            for (idx, style) in STOCK_STYLES.into_iter().enumerate() {
                let card_weak = stock_weak.clone();
                let card_ui = Arc::clone(&stock_ui);
                let label = stock_style_label(style);
                let accessibility_label = format!("{stock_prefix}: {label}");
                let preview = preview_stock_style(style, &stock_preview, text_size);
                cards = cards.child(selectable_card(
                    ElementId::named_usize("tb-stock-style", idx),
                    label,
                    accessibility_label,
                    stock_style == style,
                    preview,
                    cx,
                    move |_, _, cx| {
                        card_ui.set_taskbar_stock_style(style);
                        let _ = card_weak.update(cx, |_view, cx| cx.notify());
                    },
                ));
            }
            v_flex()
                .w_full()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(stock_heading.clone()),
                )
                .child(cards)
                .into_any_element()
        })
        .keywords([stock_title.clone()]);

        let token_group = SettingGroup::new().item(token_item);
        let stock_group = SettingGroup::new().item(stock_item);

        let mode_labels = vec![
            crate::tr!("settings.taskbar.bounds_lightweight").into_owned(),
            crate::tr!("settings.taskbar.bounds_uia").into_owned(),
        ];
        let mode_selected = Some(match bounds_mode {
            TaskbarBoundsMode::Lightweight => 0,
            TaskbarBoundsMode::Uia => 1,
        });
        let avoid_ui = Arc::clone(&ui_state);
        let avoid_weak = weak.clone();
        let avoid_item = SettingItem::new(
            crate::tr!("settings.taskbar.avoid_overlap").into_owned(),
            SettingField::switch(
                move |_| avoid_overlap,
                move |checked, cx| {
                    let result = avoid_ui.set_taskbar_avoid_overlap(checked);
                    let _ = avoid_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );
        let mode_title = crate::tr!("settings.taskbar.bounds_mode").into_owned();
        let mode_ui = Arc::clone(&ui_state);
        let mode_weak = weak.clone();
        let mode_item = SettingItem::new(
            mode_title.clone(),
            SettingField::render({
                let group_label = mode_title.clone();
                let ui_state = Arc::clone(&mode_ui);
                let weak = mode_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "tb-bounds-mode",
                        group_label.clone(),
                        &mode_labels,
                        mode_selected,
                        move |ix, cx| {
                            let mode = if ix == 1 {
                                TaskbarBoundsMode::Uia
                            } else {
                                TaskbarBoundsMode::Lightweight
                            };
                            ui_state.set_taskbar_bounds_mode(mode);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let offset_label = if offset_x > 0 {
            format!("+{offset_x}px")
        } else {
            format!("{offset_x}px")
        };
        let offset_title = crate::tr!("settings.taskbar.offset_x").into_owned();
        let offset_item = SettingItem::new(
            offset_title.clone(),
            SettingField::render({
                let slider = self.taskbar_offset_slider.clone();
                let offset_ui = Arc::clone(&ui_state);
                let offset_weak = weak.clone();
                move |_, _, _| {
                    let reset_ui = Arc::clone(&offset_ui);
                    let reset_weak = offset_weak.clone();
                    let slider_row = slider_control(
                        &slider,
                        offset_title.clone(),
                        offset_label.clone(),
                        180.0,
                    );
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(slider_row)
                        .when(offset_x != 0, |el| {
                            el.child(
                                Button::new("tb-offset-reset")
                                    .small()
                                    .outline()
                                    .label(crate::tr!("common.reset").into_owned())
                                    .on_click(move |_, _, cx| {
                                        reset_ui.set_taskbar_offset_x(0);
                                        let _ = reset_weak.update(cx, |_view, cx| cx.notify());
                                    }),
                            )
                        })
                        .into_any_element()
                }
            }),
        );

        let position_group = SettingGroup::new().items([avoid_item, mode_item, offset_item]);

        SettingPage::new(crate::tr!("settings.nav.taskbar").into_owned())
            .icon(Icon::new(IconName::PanelBottom).with_size(px(16.0)))
            .resettable(false)
            .groups([basic_group, token_group, stock_group, position_group])
    }
}
