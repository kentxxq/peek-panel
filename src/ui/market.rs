use gpui::{canvas, div, fill, linear_color_stop, linear_gradient, point, px, rgb, rgba, size,
    AnyElement, Bounds, Context, ElementId, MouseMoveEvent, Path, PathBuilder, Pixels, Point, Window, prelude::*};
use std::{cell::RefCell, rc::Rc, time::Instant};
use crate::core::{market::{Stock, Quote}, scheduler::SnapshotStore};
use super::theme::{self, ThemePalette};

#[derive(Clone, Copy)]
pub enum ChartPointer {
    Board(Option<(i32, i32)>),
    Tray,
}

pub struct MarketCard;

impl MarketCard {
    #[allow(clippy::too_many_arguments)]
    pub fn list<V: 'static>(store: &SnapshotStore, palette: &ThemePalette, text: bool,
        opacity: f32, animate: bool, cursor: ChartPointer, window: &mut Window, cx: &mut Context<V>) -> Vec<AnyElement> {
        let cfg = store.market.borrow();
        if !cfg.enabled { return vec![] }
        let mut quotes = store.quotes();
        cfg.watchlist.iter().enumerate().map(|(i, stock)| {
            let q = quotes.remove(&stock.symbol).unwrap_or_default();
            // 纯文字模式彻底去彩：不使用红绿涨跌色，统一为中性主文字色
            let color = if text {
                palette.text.text_primary
            } else {
                palette.stock_color(q.color(cfg.color_scheme))
            };
            let price = if q.price > 0. { price_text(q.price) } else { "--".into() };
            let mut card = div().flex().flex_col().flex_shrink_0().w_full()
                .when(!text, |el| el.rounded_md().p_2().bg(theme::with_alpha_scale(rgba(palette.card_bg), opacity)))
                .text_size(px(12.)).text_color(rgb(palette.text.text_primary))
                .child(div().flex().items_center().gap_1().whitespace_nowrap()
                    .child(div().min_w(px(0.)).truncate().child(stock.name.clone()))
                    .child(div().flex_shrink_0().text_size(px(10.)).text_color(rgb(palette.text.text_secondary)).child(stock.symbol.clone()))
                    .child(div().flex_1())
                    .child(div().flex_shrink_0().text_color(rgb(color)).child(format!("{}  {}", price, q.percent())))
                    .when(q.stale && q.price > 0., |el| {
                        if text {
                            el.child(div().text_color(rgb(palette.text.text_muted)).child(crate::tr!("common.stale").into_owned()))
                        } else {
                            el.child(crate::tr!("common.stale").into_owned())
                        }
                    }));
            if !text && cfg.show_chart && q.previous > 0. {
                card = card.child(Sparkline::element(i, stock, q, color, animate, cursor, *palette, window, cx));
            }
            card.into_any_element()
        }).collect()
    }
}

use crate::core::market::format_price as price_text;

type Pos = Point<Pixels>;

#[derive(Default)]
struct Sparkline {
    bounds: Bounds<Pixels>,
    points: Vec<(u16, f64)>,
    previous: f64,
    paths: Vec<(Path, Path)>,
    hover: Option<f32>,
    end: Option<Pos>,
    motion: Option<(Pos, Instant)>,
}

impl Sparkline {
    #[allow(clippy::too_many_arguments)]
    fn element<V: 'static>(index: usize, stock: &Stock, quote: Quote, color: u32,
        animate: bool, cursor: ChartPointer, palette: ThemePalette, window: &mut Window, cx: &mut Context<V>) -> AnyElement {
        let state = window.use_keyed_state(gpui::SharedString::from(format!("chart-{index}-{}", stock.symbol)), cx,
            |_, _| Rc::new(RefCell::new(Self::default()))).read(cx).clone();
        let span = f32::from(stock.last_minute());
        let mut points: Vec<_> = quote.points.iter().map(|(&t, &price)| (t, price)).collect();
        // 临时点只延长曲线，正式分钟数据一旦到达即接管该位置。
        if let Some(t) = quote.live && points.last().is_none_or(|(last, _)| *last < t) {
            points.push((t, quote.price));
        }
        let mouse = state.clone();
        let leave = state.clone();
        let mut chart = div().id(ElementId::named_usize("sparkline", index))
            .relative().w_full().h(px(56.)).flex_shrink_0()
            .on_mouse_move(cx.listener(move |_, e: &MouseMoveEvent, _, cx| {
                let mut s = mouse.borrow_mut();
                let x = f32::from(e.position.x - s.bounds.origin.x);
                s.hover = Some(x);
                cx.notify();
            }))
            .on_hover(cx.listener(move |_, inside: &bool, _, cx| {
                if !inside { leave.borrow_mut().hover = None; cx.notify(); }
            }));
        let width = f32::from(state.borrow().bounds.size.width);
        let hover = match cursor {
            ChartPointer::Board(pointer) => pointer.and_then(|(x, y)| {
                let bounds = state.borrow().bounds;
                let p = point(px(x as f32), px(y as f32));
                bounds.contains(&p).then(|| f32::from(p.x - bounds.origin.x))
            }),
            ChartPointer::Tray => state.borrow().hover,
        };
        let selected = hover.and_then(|x| {
            let target = ((x - 3.) / (width - 6.).max(1.) * span).round() as u16;
            quote.points.iter().min_by_key(|(t, _)| t.abs_diff(target))
                .map(|(&t, &price)| (t, price))
        });
        let previous = quote.previous;
        chart = chart.child(canvas(|_, _, _| (), move |bounds, _, window, _| {
            let mut s = state.borrow_mut();
            let animate = animate && window.is_visible();
            if !animate { s.motion = None; }
            let mid = bounds.origin.y + px(28.);
            let range = points.iter().map(|(_, p)| (p - previous).abs()).fold(previous * 0.001, f64::max);
            let pos = |(t,p): (u16,f64)| point(
                bounds.origin.x + px(3.) + (bounds.size.width - px(6.)) * (t as f32 / span),
                mid - px(((p - previous) / range * 24.) as f32));
            if s.bounds != bounds || s.points != points || s.previous != previous {
                let coords: Vec<_> = points.iter().copied().map(pos).collect();
                s.paths.clear();
                let mut start = 0;
                for i in 1..=points.len() {
                    if i == points.len() || points[i].0 - points[i-1].0 > 1 {
                        if let Some(paths) = curves(&coords[start..i], bounds.bottom()) { s.paths.push(paths); }
                        start = i;
                    }
                }
                let end = coords.last().copied();
                s.motion = if animate && s.bounds == bounds && end != s.end && previous == s.previous {
                    s.end.map(|p| (p, Instant::now()))
                } else { None };
                s.end = end;
                s.bounds = bounds;
                s.points = points;
                s.previous = previous;
            }
            for i in (0..f32::from(bounds.size.width) as i32).step_by(6) {
                window.paint_quad(fill(Bounds::new(point(bounds.origin.x + px(i as f32), mid), size(px(3.),px(1.))), rgba(palette.border_subtle)));
            }
            for (line, area) in &s.paths {
                window.paint_path(area.clone(), linear_gradient(180.,
                    linear_color_stop(rgba(color << 8 | 65), 0.), linear_color_stop(rgba(color << 8), 1.)));
                window.paint_path(line.clone(), rgb(color));
            }
            let dot = |window: &mut Window, p: Pos| {
                window.paint_quad(fill(Bounds::new(p - point(px(3.),px(3.)),size(px(6.),px(6.))), rgb(color)).corner_radii(px(3.)));
            };
            if let Some(mut end) = s.end {
                if let Some((from, start)) = s.motion {
                    let t = start.elapsed().as_secs_f32() / 0.25;
                    if animate && t < 1. {
                        let k = 1. - (1. - t).powi(3);
                        end = point(from.x + (end.x - from.x) * k, from.y + (end.y - from.y) * k);
                        window.request_animation_frame();
                    } else { s.motion = None; }
                }
                dot(window, end);
            }
            if let Some(item) = selected {
                let p = pos(item);
                window.paint_quad(fill(Bounds::new(point(p.x, bounds.origin.y),size(px(1.),px(56.))), rgba(palette.border_subtle)));
                dot(window, p);
            }
        }).size_full());
        if let Some((minute, price)) = selected {
            let x = minute as f32 / span * width;
            chart = chart.child(div().absolute().top_0()
                .when(x > width / 2., |el| el.left_0())
                .when(x <= width / 2., |el| el.right_0())
                .bg(rgba(palette.tooltip_bg)).text_color(rgb(palette.text.text_primary)).rounded_sm().px_1().text_size(px(10.))
                .child(format!("{}  {}  {:+.2}%", stock.time_label(minute), price_text(price), quote.change(price))));
        }
        chart.into_any_element()
    }
}

// 连续片段内等距采样，斜率异号时取零，同号时用调和平均限制控制点。
fn curves(points: &[Pos], bottom: Pixels) -> Option<(Path, Path)> {
    if points.len() < 2 { return None }
    let delta = |i: usize| f32::from(points[i+1].y - points[i].y);
    let tangent = |i: usize| {
        if i == 0 { return delta(0) }
        if i + 1 == points.len() { return delta(i-1) }
        let (a,b) = (delta(i-1), delta(i));
        if a*b <= 0. { 0. } else { 2.*a*b/(a+b) }
    };
    let mut line = PathBuilder::stroke(px(1.5));
    let mut area = PathBuilder::fill();
    for path in [&mut line, &mut area] {
        path.move_to(points[0]);
        for (i, pair) in points.windows(2).enumerate() {
            let (a,b) = (pair[0], pair[1]);
            let dx = (b.x - a.x) / 3.;
            path.cubic_bezier_to(b, point(a.x + dx, a.y + px(tangent(i)/3.)),
                point(b.x - dx, b.y - px(tangent(i+1)/3.)));
        }
    }
    area.line_to(point(points.last()?.x, bottom));
    area.line_to(point(points[0].x, bottom));
    area.close();
    Some((line.build().ok()?, area.build().ok()?))
}
