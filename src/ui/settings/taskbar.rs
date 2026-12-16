use super::*;
use crate::core::config::{ProviderConfig, TaskbarStockStyle, TaskbarTokenStyle};
use crate::core::model::{ProviderStatus, QuotaSnapshot, QuotaWindow};
use crate::core::taskbar::{
    RING_BOTTOM_SPAN, RING_BOTTOM_START, RING_TOP_SPAN, RING_TOP_START, StockDisplay,
    TokenDisplay, sample_points, stock_display, token_display,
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

const TOKEN_STYLES: [TaskbarTokenStyle; 7] = [
    TaskbarTokenStyle::CompactSingle,
    TaskbarTokenStyle::TwoLine,
    TaskbarTokenStyle::RoundedCapsule,
    TaskbarTokenStyle::BigDigits,
    TaskbarTokenStyle::SignalBars,
    TaskbarTokenStyle::ProgressBars,
    TaskbarTokenStyle::Rings,
];

const STOCK_STYLES: [TaskbarStockStyle; 7] = [
    TaskbarStockStyle::CompactSingle,
    TaskbarStockStyle::TwoLine,
    TaskbarStockStyle::RoundedCapsule,
    TaskbarStockStyle::BigDigits,
    TaskbarStockStyle::PriceQuote,
    TaskbarStockStyle::IntradayChart,
    TaskbarStockStyle::MinimalChange,
];

fn token_style_label(style: TaskbarTokenStyle) -> &'static str {
    match style {
        TaskbarTokenStyle::CompactSingle => "紧凑单行",
        TaskbarTokenStyle::TwoLine => "双行",
        TaskbarTokenStyle::RoundedCapsule => "圆角胶囊",
        TaskbarTokenStyle::BigDigits => "大数字",
        TaskbarTokenStyle::SignalBars => "双层信号柱（默认）",
        TaskbarTokenStyle::ProgressBars => "双进度条",
        TaskbarTokenStyle::Rings => "双环",
    }
}

fn stock_style_label(style: TaskbarStockStyle) -> &'static str {
    match style {
        TaskbarStockStyle::CompactSingle => "紧凑单行",
        TaskbarStockStyle::TwoLine => "双行",
        TaskbarStockStyle::RoundedCapsule => "圆角胶囊",
        TaskbarStockStyle::BigDigits => "大数字",
        TaskbarStockStyle::PriceQuote => "价格行情（默认）",
        TaskbarStockStyle::IntradayChart => "分时走势",
        TaskbarStockStyle::MinimalChange => "极简涨跌",
    }
}

fn preview_rgba(rgb_value: u32, alpha: u8) -> gpui::Rgba {
    rgba((rgb_value << 8) | alpha as u32)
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
        .h(px(34.0))
        .px(px(8.0))
        .rounded(px(8.0))
        .bg(rgba(0xFFFFFF14))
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

fn preview_signal_layer(percent: f32, color: u32) -> AnyElement {
    let heights = [3.5_f32, 5.5, 7.5, 10.0];
    let mut row = div().flex().items_end().gap(px(1.5)).h(px(10.0));
    for (index, height) in heights.into_iter().enumerate() {
        let mut bar = div()
            .relative()
            .w(px(3.0))
            .h(px(height))
            .rounded(px(1.5))
            .bg(rgba(0xFFFFFF28));
        let ratio = (percent * heights.len() as f32 / 100.0 - index as f32).clamp(0.0, 1.0);
        if ratio > 0.0 {
            bar = bar.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w_full()
                    .h(px((height * ratio).max(1.0)))
                    .rounded(px(1.5))
                    .bg(rgb(color)),
            );
        }
        row = row.child(bar);
    }
    row.into_any_element()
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

fn preview_token_progress_labels(display: &TokenDisplay) -> Vec<&'static str> {
    if display.secondary_used.is_some() {
        vec!["5h", "7d"]
    } else if display.primary_used.is_some() && !display.primary_label.is_empty() {
        vec![display.primary_label]
    } else {
        Vec::new()
    }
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
    let k = size / 26.0;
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
) -> AnyElement {
    let primary_rgb = if display.is_error {
        preview_severity(0.0, true)
    } else if let Some(used) = display.primary_used {
        preview_severity(used, false)
    } else {
        theme::TEXT_PRIMARY
    };
    let icon = preview_token_icon(icon_kind, 14.0);
    let inner = match style {
        TaskbarTokenStyle::CompactSingle | TaskbarTokenStyle::RoundedCapsule => {
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon)
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(primary_rgb))
                        .child(display.single_text.clone()),
                )
                .into_any_element()
        }
        TaskbarTokenStyle::TwoLine => {
            let first = div()
                .text_size(px(9.5))
                .line_height(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(primary_rgb))
                .child(display.line1_text.clone());
            let mut col = div().flex().flex_col().items_center().child(first);
            if let Some(line2) = display.line2_text.clone() {
                let line2_rgb = display
                    .secondary_used
                    .map(|used| preview_severity(used, false))
                    .unwrap_or(theme::TEXT_PRIMARY);
                col = col.child(
                    div()
                        .text_size(px(9.5))
                        .line_height(px(11.0))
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
                    .text_size(px(15.0))
                    .line_height(px(18.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(primary_rgb))
                    .child(display.single_text.clone()),
            )
            .into_any_element(),
        TaskbarTokenStyle::SignalBars => {
            let visual = if let Some(primary) = display.primary_used {
                let mut col = div().flex().flex_col().justify_center().gap(px(2.5));
                if let Some(secondary) = display.secondary_used {
                    col = col
                        .child(preview_signal_layer(
                            primary,
                            preview_severity(primary, false),
                        ))
                        .child(preview_signal_layer(
                            secondary,
                            preview_severity(secondary, false),
                        ));
                } else {
                    col = col.child(preview_signal_layer(
                        primary,
                        preview_severity(primary, false),
                    ));
                }
                col.into_any_element()
            } else {
                div()
                    .text_size(px(11.5))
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
        TaskbarTokenStyle::ProgressBars => {
            let visual = if let Some(primary) = display.primary_used {
                let labels = preview_token_progress_labels(display);
                let mut col = div().flex().flex_col().justify_center().gap(px(2.0));
                if let Some(secondary) = display.secondary_used {
                    for (index, value) in [primary, secondary].into_iter().enumerate() {
                        let mut row = div().flex().items_center().gap(px(2.5));
                        if let Some(label) = labels.get(index).copied() {
                            row = row.child(
                                div()
                                    .text_size(px(8.5))
                                    .line_height(px(10.0))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(label),
                            );
                        }
                        row = row.child(preview_bar(
                            24.0,
                            4.0,
                            value,
                            preview_severity(value, false),
                        ));
                        col = col.child(row);
                    }
                } else {
                    let mut row = div().flex().items_center().gap(px(2.5));
                    if let Some(label) = labels.first().copied() {
                        row = row.child(
                            div()
                                .text_size(px(8.5))
                                .line_height(px(10.0))
                                .text_color(rgb(theme::TEXT_SECONDARY))
                                .child(label),
                        );
                    }
                    row = row.child(preview_bar(
                        24.0,
                        4.0,
                        primary,
                        preview_severity(primary, false),
                    ));
                    col = col.child(row);
                }
                col.into_any_element()
            } else {
                div()
                    .text_size(px(11.5))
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
                    .w(px(26.0))
                    .h(px(26.0))
                    .child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let track = rgba(0xFFFFFF48);
                                if let Some(secondary) = secondary {
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        10.0,
                                        2.4,
                                        RING_TOP_START,
                                        RING_TOP_SPAN,
                                        track,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        10.0,
                                        2.4,
                                        RING_TOP_START,
                                        RING_TOP_SPAN * (primary / 100.0).clamp(0.0, 1.0),
                                        rgb(primary_color),
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        10.0,
                                        2.4,
                                        RING_BOTTOM_START,
                                        -RING_BOTTOM_SPAN,
                                        track,
                                    );
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        10.0,
                                        2.4,
                                        RING_BOTTOM_START,
                                        -RING_BOTTOM_SPAN
                                            * (secondary / 100.0).clamp(0.0, 1.0),
                                        rgb(secondary_color.unwrap_or(primary_color)),
                                    );
                                } else {
                                    let full = std::f32::consts::TAU;
                                    paint_preview_arc(window, bounds, 10.0, 2.4, 0.0, full, track);
                                    paint_preview_arc(
                                        window,
                                        bounds,
                                        10.0,
                                        2.4,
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
                            .top(px(6.5))
                            .left(px(6.5))
                            .child(preview_token_icon(icon_kind, 13.0)),
                    )
                    .into_any_element();
                return preview_shell(visual);
            }
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .child(icon)
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(primary_rgb))
                        .child(display.single_text.clone()),
                )
                .into_any_element()
        }
    };
    if style == TaskbarTokenStyle::RoundedCapsule {
        let accent = if display.is_error {
            preview_severity(0.0, true)
        } else if let Some(used) = display.primary_used {
            preview_severity(used, false)
        } else {
            theme::TEXT_SECONDARY
        };
        preview_shell(
            div()
                .flex()
                .items_center()
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(12.0))
                .bg(preview_rgba(accent, 42))
                .border_1()
                .border_color(preview_rgba(accent, 115))
                .child(inner)
                .into_any_element(),
        )
    } else {
        preview_shell(inner)
    }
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

fn preview_stock_style(style: TaskbarStockStyle, stock: &StockDisplay) -> AnyElement {
    let stock_color = rgb(stock.color);
    let name_color = rgb(theme::TEXT_PRIMARY);
    let inner = match style {
        TaskbarStockStyle::CompactSingle | TaskbarStockStyle::RoundedCapsule => div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.5))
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
                    .text_size(px(10.5))
                    .line_height(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .line_height(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(stock_color)
                    .child(stock.percent_text.clone()),
            )
            .into_any_element(),
        TaskbarStockStyle::BigDigits => div()
            .flex()
            .flex_col()
            .items_center()
            .child(
                div()
                    .text_size(px(9.5))
                    .line_height(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(15.0))
                    .line_height(px(17.0))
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
                    .text_size(px(10.5))
                    .line_height(px(12.0))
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
                            .text_size(px(11.5))
                            .line_height(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_color)
                            .child(stock.price_text.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(13.0))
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
                            .text_size(px(10.0))
                            .line_height(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(name_color)
                            .child(stock.name.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(px(13.0))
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
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(name_color)
                    .child(stock.name.clone()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(stock_color)
                    .child(stock.minimal_text.clone()),
            )
            .into_any_element(),
    };
    if style == TaskbarStockStyle::RoundedCapsule {
        preview_shell(
            div()
                .flex()
                .items_center()
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(12.0))
                .bg(preview_rgba(stock.color, 42))
                .border_1()
                .border_color(preview_rgba(stock.color, 115))
                .child(inner)
                .into_any_element(),
        )
    } else {
        preview_shell(inner)
    }
}

fn render_style_card(
    id: impl Into<ElementId>,
    title: &'static str,
    selected: bool,
    preview: AnyElement,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w(px(148.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .cursor_pointer()
        .bg(if selected {
            rgba(BG_ACCENT_SOFT)
        } else {
            rgba(BG_CONTROL)
        })
        .border_1()
        .border_color(if selected {
            rgb(theme::COLOR_INFO)
        } else {
            rgba(theme::BORDER_SUBTLE)
        })
        .hover(|style| style.bg(rgba(BG_CONTROL_HOVER)))
        .on_click(on_click)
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
                .text_color(if selected {
                    rgb(theme::COLOR_INFO)
                } else {
                    rgb(theme::TEXT_PRIMARY)
                })
                .child(title),
        )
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

    pub(super) fn render_taskbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let taskbar_on = self.ui_state.is_taskbar_enabled();
        let avoid_overlap = self.ui_state.is_taskbar_avoid_overlap();
        let max_items = cfg.taskbar.max_items.clamp(1, 5);
        let bounds_mode = self.ui_state.taskbar_bounds_mode();
        let offset_x = self.ui_state.taskbar_offset_x();
        let token_style = cfg.taskbar.token_style;
        let stock_style = cfg.taskbar.stock_style;

        let modes = [
            (TaskbarBoundsMode::Lightweight, "轻量估算", 0),
            (TaskbarBoundsMode::Uia, "UIA 精准", 1),
        ];
        let mut mode_group = div().flex().items_center().gap(px(4.0));
        for (mode, label, idx) in modes {
            mode_group = mode_group.child(segment_button(
                ElementId::named_usize("tb-bounds-mode", idx),
                label.to_string(),
                bounds_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_taskbar_bounds_mode(mode);
                    cx.notify();
                }),
            ));
        }

        let offset_label = if offset_x > 0 {
            format!("+{offset_x}px")
        } else {
            format!("{offset_x}px")
        };
        let offset_control = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(stepper_control(
                "tb-offset-dec",
                "tb-offset-inc",
                offset_label,
                offset_x > TASKBAR_OFFSET_X_MIN,
                offset_x < TASKBAR_OFFSET_X_MAX,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state
                        .set_taskbar_offset_x((offset_x - 8).max(TASKBAR_OFFSET_X_MIN));
                    cx.notify();
                }),
                cx.listener(move |this, _, _, cx| {
                    this.ui_state
                        .set_taskbar_offset_x((offset_x + 8).min(TASKBAR_OFFSET_X_MAX));
                    cx.notify();
                }),
            ))
            .when(offset_x != 0, |el| {
                el.child(action_button(
                    "tb-offset-reset",
                    "重置",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.ui_state.set_taskbar_offset_x(0);
                        cx.notify();
                    }),
                ))
            })
            .into_any_element();

        let card = section_card()
            .child(setting_row(
                "任务栏状态条",
                toggle_switch(
                    "toggle-taskbar",
                    taskbar_on,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.is_taskbar_enabled();
                        this.ui_state.set_taskbar_enabled(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row(
                "自动避让其他任务栏插件",
                toggle_switch(
                    "toggle-taskbar-avoid",
                    avoid_overlap,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.is_taskbar_avoid_overlap();
                        this.ui_state.set_taskbar_avoid_overlap(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row(
                "任务栏展示数量",
                stepper_control(
                    "taskbar-max-dec",
                    "taskbar-max-inc",
                    format!("{max_items}"),
                    max_items > 1,
                    max_items < 5,
                    cx.listener(move |this, _, _, cx| {
                        this.ui_state.set_taskbar_max_items(max_items.saturating_sub(1));
                        cx.notify();
                    }),
                    cx.listener(move |this, _, _, cx| {
                        this.ui_state.set_taskbar_max_items(max_items + 1);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row("任务栏边界探测", mode_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("任务栏水平偏移", offset_control));

        let token_preview = self.token_preview_data();
        let token_icon = self.token_preview_icon();
        let stock_preview = self.stock_preview_data();
        let mut token_cards = div().flex().flex_wrap().gap(px(8.0));
        for (idx, style) in TOKEN_STYLES.into_iter().enumerate() {
            token_cards = token_cards.child(render_style_card(
                ElementId::named_usize("tb-token-style", idx),
                token_style_label(style),
                token_style == style,
                preview_token_style(style, &token_preview, token_icon),
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_taskbar_token_style(style);
                    cx.notify();
                }),
            ));
        }
        let mut stock_cards = div().flex().flex_wrap().gap(px(8.0));
        for (idx, style) in STOCK_STYLES.into_iter().enumerate() {
            stock_cards = stock_cards.child(render_style_card(
                ElementId::named_usize("tb-stock-style", idx),
                stock_style_label(style),
                stock_style == style,
                preview_stock_style(style, &stock_preview),
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_taskbar_stock_style(style);
                    cx.notify();
                }),
            ));
        }

        let style_card = section_card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("Token 样式"),
                    )
                    .child(token_cards),
            )
            .child(row_divider())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("股票样式"),
                    )
                    .child(stock_cards),
            );

        section_page(
            "Windows 任务栏",
            vec![card.into_any_element(), style_card.into_any_element()],
        )
    }
}
