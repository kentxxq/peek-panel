use super::*;
use gpui::{Bounds, FontWeight, Pixels, relative, rgb, rgba};
use crate::core::config::{
    ProviderConfig, TaskbarStockStyle, TaskbarTextSize, TaskbarTokenStyle,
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

fn preview_severity(used_percent: f32, is_error: bool) -> u32 {
    if is_error || used_percent >= 85.0 {
        0xFB7185
    } else if used_percent >= 60.0 {
        0xFBBF24
    } else {
        0x34D399
    }
}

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

fn preview_bar(width: f32, height: f32, percent: f32, color: u32) -> AnyElement {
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
                .bg(rgb(color)),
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
    let primary_rgb = if display.is_error {
        preview_severity(0.0, true)
    } else if let Some(used) = display.primary_used {
        preview_severity(used, false)
    } else {
        theme::TEXT_PRIMARY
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
                    .text_color(rgb(primary_rgb))
                    .child(display.single_text.clone()),
            )
            .into_any_element(),
        TaskbarTokenStyle::TwoLine => {
            let first = div()
                .text_size(px(pm.ordinary))
                .line_height(px(pm.tight_line))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(primary_rgb))
                .child(display.line1_text.clone());
            let mut col = div().flex().flex_col().items_start().child(first);
            if let Some(line2) = display.line2_text.clone() {
                let line2_rgb = display
                    .secondary_used
                    .map(|used| preview_severity(used, false))
                    .unwrap_or(theme::TEXT_PRIMARY);
                col = col.child(
                    div()
                        .text_size(px(pm.ordinary))
                        .line_height(px(pm.tight_line))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(line2_rgb))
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
                    .text_color(rgb(primary_rgb))
                    .child(display.single_text.clone()),
            )
            .into_any_element(),
        TaskbarTokenStyle::ProgressBars => {
            let visual = if display.primary_used.is_some() {
                let rows = token_progress_rows(display);
                let mut col = div().flex().flex_col().justify_center().gap(px(2.0));
                for row in rows {
                    let bar_color = preview_severity(row.used_percent, false);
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
                    .text_color(rgb(primary_rgb))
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
                let primary_color = preview_severity(primary, false);
                let secondary_color = secondary.map(|value| preview_severity(value, false));
                let visual = div()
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
                                        rgb(primary_color),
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
                                        rgb(secondary_color.unwrap_or(primary_color)),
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
                                        rgb(primary_color),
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
                    .into_any_element();
                visual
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
                            .text_color(rgb(primary_rgb))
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

fn render_style_card(
    id: impl Into<ElementId>,
    title: String,
    selected: bool,
    preview: AnyElement,
    title_color: gpui::Hsla,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    Button::new(id)
        .ghost()
        .selected(selected)
        .w(px(180.0))
        .h(px(86.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .child(
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    div()
                        .h(px(48.0))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .bg(rgb(0x101827))
                        .overflow_hidden()
                        .child(preview),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(title_color)
                        .child(title),
                ),
        )
        .on_click(on_click)
        .into_any_element()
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
                ProviderConfig::Command { .. } | ProviderConfig::Http { .. } => {
                    PreviewIconKind::Generic
                }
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

    pub(super) fn render_taskbar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let foreground = cx.theme().foreground;
        let taskbar_on = self.ui_state.is_taskbar_enabled();
        let avoid_overlap = self.ui_state.is_taskbar_avoid_overlap();
        let max_items = cfg.taskbar.max_items.clamp(1, 5);
        let bounds_mode = self.ui_state.taskbar_bounds_mode();
        let offset_x = self.ui_state.taskbar_offset_x();
        let token_style = cfg.taskbar.token_style;
        let stock_style = cfg.taskbar.stock_style;
        let text_size = cfg.taskbar.text_size;

        sync_slider(&self.taskbar_offset_slider, offset_x as f32, window, cx);

        let size_selected = if text_size == TaskbarTextSize::Large {
            0
        } else {
            1
        };
        let size_labels = [
            crate::tr!("settings.taskbar.text_large").into_owned(),
            crate::tr!("settings.taskbar.text_small").into_owned(),
        ];
        let size_group = button_group(
            "tb-text-size",
            &size_labels,
            Some(size_selected),
            cx,
            move |this, ix, cx| {
                let size = if ix == 0 {
                    TaskbarTextSize::Large
                } else {
                    TaskbarTextSize::Small
                };
                this.ui_state.set_taskbar_text_size(size);
                cx.notify();
            },
        )
        .into_any_element();

        let max_group = button_group(
            "taskbar-max",
            &["1", "2", "3", "4", "5"],
            Some(max_items - 1),
            cx,
            move |this, ix, cx| {
                this.ui_state.set_taskbar_max_items(ix + 1);
                cx.notify();
            },
        )
        .into_any_element();

        let basic_group = form_group(
            "group-taskbar-basic",
            crate::tr!("settings.taskbar.basic"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.taskbar.enabled"),
                    switch_control(
                        "toggle-taskbar",
                        taskbar_on,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.is_taskbar_enabled();
                            this.ui_state.set_taskbar_enabled(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(crate::tr!("settings.taskbar.max_items"), max_group),
                field_right(crate::tr!("settings.taskbar.text_size"), size_group),
            ],
        );

        let modes = [TaskbarBoundsMode::Lightweight, TaskbarBoundsMode::Uia];
        let mode_selected = modes
            .iter()
            .position(|&mode| mode == bounds_mode);
        let mode_labels = [
            crate::tr!("settings.taskbar.bounds_lightweight").into_owned(),
            crate::tr!("settings.taskbar.bounds_uia").into_owned(),
        ];
        let mode_group = button_group(
            "tb-bounds-mode",
            &mode_labels,
            mode_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state.set_taskbar_bounds_mode(modes[ix]);
                cx.notify();
            },
        )
        .into_any_element();

        let offset_label = if offset_x > 0 {
            format!("+{offset_x}px")
        } else {
            format!("{offset_x}px")
        };
        let offset_control = h_flex()
            .items_center()
            .gap(px(8.0))
            .child(slider_control(
                &self.taskbar_offset_slider,
                crate::tr!("settings.taskbar.offset_x").into_owned(),
                offset_label,
                180.0,
            ))
            .when(offset_x != 0, |el| {
                el.child(
                    Button::new("tb-offset-reset")
                        .small()
                        .outline()
                        .label(crate::tr!("common.reset").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.ui_state.set_taskbar_offset_x(0);
                            cx.notify();
                        })),
                )
            })
            .into_any_element();

        let position_group = form_group(
            "group-taskbar-position",
            crate::tr!("settings.taskbar.position"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.taskbar.avoid_overlap"),
                    switch_control(
                        "toggle-taskbar-avoid",
                        avoid_overlap,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.is_taskbar_avoid_overlap();
                            this.ui_state.set_taskbar_avoid_overlap(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(crate::tr!("settings.taskbar.bounds_mode"), mode_group),
                field_right(crate::tr!("settings.taskbar.offset_x"), offset_control),
            ],
        );

        let token_preview = self.token_preview_data();
        let token_icon = self.token_preview_icon();
        let stock_preview = self.stock_preview_data();
        let primary = cx.theme().primary;
        let token_title_color = if token_style == TaskbarTokenStyle::default() {
            primary
        } else {
            foreground
        };
        let stock_title_color = if stock_style == TaskbarStockStyle::default() {
            primary
        } else {
            foreground
        };
        let mut token_cards = h_flex().w_full().flex_wrap().gap(px(8.0));
        for (idx, style) in TOKEN_STYLES.into_iter().enumerate() {
            token_cards = token_cards.child(render_style_card(
                ElementId::named_usize("tb-token-style", idx),
                token_style_label(style),
                token_style == style,
                preview_token_style(style, &token_preview, token_icon, text_size),
                if token_style == style {
                    primary
                } else {
                    token_title_color
                },
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_taskbar_token_style(style);
                    cx.notify();
                }),
            ));
        }
        let mut stock_cards = h_flex().w_full().flex_wrap().gap(px(8.0));
        for (idx, style) in STOCK_STYLES.into_iter().enumerate() {
            stock_cards = stock_cards.child(render_style_card(
                ElementId::named_usize("tb-stock-style", idx),
                stock_style_label(style),
                stock_style == style,
                preview_stock_style(style, &stock_preview, text_size),
                if stock_style == style {
                    primary
                } else {
                    stock_title_color
                },
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_taskbar_stock_style(style);
                    cx.notify();
                }),
            ));
        }

        let token_group = group_box(
            "group-taskbar-token",
            crate::tr!("settings.taskbar.token_style"),
            foreground,
        )
        .child(token_cards.into_any_element())
        .into_any_element();
        let stock_group = group_box(
            "group-taskbar-stock",
            crate::tr!("settings.taskbar.stock_style"),
            foreground,
        )
        .child(stock_cards.into_any_element())
        .into_any_element();

        section_page(
            crate::tr!("settings.taskbar.page"),
            vec![basic_group, token_group, stock_group, position_group],
        )
    }
}
