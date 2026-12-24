use std::pin::pin;
use std::sync::Arc;
use std::time::Instant;

use gpui::{
    AsyncApp, Context, IntoElement, Render, Rgba, WeakEntity, Window, div, prelude::*, px, rgb,
    rgba,
};

use crate::core::app_identity;
use crate::core::config::AnimationStyle;
use crate::core::model::{BoardDisplayState, QuotaSnapshot};
use crate::core::scheduler::{ContentScope, SnapshotStore};
use crate::platform::{self, LogicalRect, UiRuntimeState};
use crate::ui::theme;

const POS_EPSILON_PX: f32 = 0.35;
const VEL_EPSILON_PX_S: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DragHintState {
    HoldToDrag,
    DragMode,
}

/// 仅需按键拖动（开启点击穿透）且悬停主展板时显示拖动提示：
/// 未解锁为「按住X拖动」，按住正确修饰键或拖拽中为「拖动模式」。
fn drag_hint_state(
    click_through: bool,
    board_hovered: bool,
    drag_unlocked: bool,
) -> Option<DragHintState> {
    if !click_through || !board_hovered {
        return None;
    }
    Some(if drag_unlocked {
        DragHintState::DragMode
    } else {
        DragHintState::HoldToDrag
    })
}

/// 桌面主展板视图（固定透明画布 + 临界阻尼弹簧 vsync 满帧动画）
pub struct BoardView {
    store: Arc<SnapshotStore>,
    ui_state: Arc<UiRuntimeState>,
    cached_snapshots: Vec<QuotaSnapshot>,
    cached_peak: Option<f32>,
    chart_cursor: Option<(i32, i32)>,
    last_store_ver: u64,
    last_ui_ver: u64,
    initialized: bool,
    last_mode: BoardDisplayState,
    from_mode: BoardDisplayState,
    anim_start_w: f32,
    anim_start_h: f32,
    target_w: f32,
    target_h: f32,
    cur_w: f32,
    cur_h: f32,
    vel_w: f32,
    vel_h: f32,
    anim_omega: f32,
    animating: bool,
    last_tick: Option<Instant>,
    perf_log: bool,
    anim_begin: Option<Instant>,
    anim_frames: u32,
    anim_max_dt_ms: f32,
}

impl BoardView {
    pub fn new(
        store: Arc<SnapshotStore>,
        ui_state: Arc<UiRuntimeState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let store_watch = Arc::clone(&store);
        let ui_watch = Arc::clone(&ui_state);
        let notify = ui_state.ui_notify();

        // 事件驱动即时唤醒，避免固定长轮询导致状态与动画脱节
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let mut notified = pin!(notify.notified());
                let _ = notified.as_mut().enable();

                if ui_watch.is_quit_requested() {
                    cx.update(|cx| cx.quit());
                    break;
                }

                let sv = store_watch.version();
                let uv = ui_watch.ui_version();
                let mut changed = false;
                let keep = this.update(cx, |view, cx| {
                    let store_changed = view.last_store_ver != sv;
                    let ui_changed = view.last_ui_ver != uv;
                    let cursor = ui_watch.chart_cursor();
                    if view.chart_cursor != cursor {
                        view.chart_cursor = cursor;
                        changed = true;
                        cx.notify();
                    }
                    if store_changed || ui_changed {
                        if store_changed {
                            view.last_store_ver = sv;
                            view.cached_snapshots = store_watch.list();
                        }
                        view.cached_peak = if store_watch.tokens_enabled() {
                            theme::peak_from_snapshots_opt(
                                &view.cached_snapshots,
                                ui_watch.primary_metric(),
                            )
                        } else {
                            None
                        };
                        view.last_ui_ver = uv;
                        changed = true;
                        cx.notify();
                    }
                });
                if keep.is_err() {
                    break;
                }

                if !changed {
                    notified.await;
                }
            }
        })
        .detach();

        // 分钟/秒级局部重绘：仅在展板可见且打工人组件显示时唤醒，隐藏时停止无用重绘
        let tick_store = Arc::clone(&store);
        let tick_ui = Arc::clone(&ui_state);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let panel_visible = tick_ui.is_overlay_enabled()
                    && tick_ui.display_state() != BoardDisplayState::DockedEdge;
                let cfg = tick_store.work.borrow().clone();
                let countdown_visible = cfg.show_in_panel;
                let earn_visible = cfg.earned_visible_on_panel();
                let visible = panel_visible && (countdown_visible || earn_visible);
                let delay_ms = if visible {
                    let now_ms = chrono::Local::now().timestamp_millis();
                    if earn_visible {
                        (1000 - now_ms.rem_euclid(1000)).clamp(50, 1000)
                    } else {
                        (60_000 - now_ms.rem_euclid(60_000)).clamp(50, 60_000)
                    }
                } else {
                    1000
                };
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(delay_ms as u64))
                    .await;
                if tick_ui.is_quit_requested() {
                    break;
                }
                let cfg = tick_store.work.borrow().clone();
                let panel_visible = tick_ui.is_overlay_enabled()
                    && tick_ui.display_state() != BoardDisplayState::DockedEdge;
                let visible =
                    panel_visible && (cfg.show_in_panel || cfg.earned_visible_on_panel());
                if visible && this.update(cx, |_view, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();

        let last_store_ver = store.version();
        let last_ui_ver = ui_state.ui_version();
        let initial_mode = ui_state.display_state();
        let layout = ui_state.board_layout();
        let cached_snapshots = store.list();
        let cached_peak = if store.tokens_enabled() {
            theme::peak_from_snapshots_opt(&cached_snapshots, ui_state.primary_metric())
        } else {
            None
        };
        let perf_log = std::env::var("PEEK_PANEL_PERF_LOG").is_ok_and(|v| v == "1");

        Self {
            store,
            ui_state,
            cached_snapshots,
            cached_peak,
            chart_cursor: None,
            last_store_ver,
            last_ui_ver,
            initialized: false,
            last_mode: initial_mode,
            from_mode: initial_mode,
            anim_start_w: layout.target_width,
            anim_start_h: layout.target_height,
            target_w: layout.target_width,
            target_h: layout.target_height,
            cur_w: layout.target_width,
            cur_h: layout.target_height,
            vel_w: 0.0,
            vel_h: 0.0,
            anim_omega: 24.0,
            animating: false,
            last_tick: None,
            perf_log,
            anim_begin: None,
            anim_frames: 0,
            anim_max_dt_ms: 0.0,
        }
    }
}

impl Render for BoardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mode = self.ui_state.display_state();
        let layout = self.ui_state.board_layout();
        let anim_style = if self.ui_state.is_overlay_effectively_enabled() && window.is_visible()
            && !self.ui_state.is_quit_requested() {
            self.ui_state.animation_style()
        } else {
            AnimationStyle::None
        };
        let drag_unlocked = self.ui_state.is_drag_unlocked();
        let opacity = self.ui_state.opacity_ratio();
        let bg_opacity = self.ui_state.background_opacity_ratio();
        let show_header = self.ui_state.show_header();
        let text_only = self.ui_state.is_text_only();
        let peak = self.cached_peak;
        let content_info = self.store.content_layout(ContentScope::Panel);
        let custom_snapshots = self.store.custom_snapshots();
        let work_cfg = self.store.work.borrow().clone();

        let viewport = window.viewport_size();
        let vp_w = f32::from(viewport.width);
        let vp_h = f32::from(viewport.height);
        let target_w = if vp_w > 1.0 {
            layout.target_width.min(vp_w)
        } else {
            layout.target_width
        };
        let target_h = if vp_h > 1.0 {
            layout.target_height.min(vp_h)
        } else {
            layout.target_height
        };
        let frame_dt = window
            .refresh_interval(cx)
            .map(|d| d.as_secs_f32())
            .unwrap_or(1.0 / 60.0)
            .clamp(1.0 / 240.0, 1.0 / 30.0);

        // 1. 首次渲染或关闭动画时直接落定；其余情况启动/无缝接续临界阻尼弹簧
        if !self.initialized || anim_style == AnimationStyle::None {
            self.initialized = true;
            self.last_mode = mode;
            self.from_mode = mode;
            self.anim_start_w = target_w;
            self.anim_start_h = target_h;
            self.target_w = target_w;
            self.target_h = target_h;
            self.cur_w = target_w;
            self.cur_h = target_h;
            self.vel_w = 0.0;
            self.vel_h = 0.0;
            self.animating = false;
            self.last_tick = None;
        } else if mode != self.last_mode {
            let expanding = mode == BoardDisplayState::Expanded;
            self.from_mode = self.last_mode;
            self.last_mode = mode;
            self.anim_start_w = self.cur_w;
            self.anim_start_h = self.cur_h;
            self.target_w = target_w;
            self.target_h = target_h;
            self.anim_omega = spring_omega(anim_style, expanding, false);
            if !self.animating {
                self.animating = true;
                self.last_tick = None;
                self.anim_begin = Some(Instant::now());
                self.anim_frames = 0;
                self.anim_max_dt_ms = 0.0;
            }
        } else if (self.target_w - target_w).abs() > 0.5 || (self.target_h - target_h).abs() > 0.5
        {
            self.anim_start_w = self.cur_w;
            self.anim_start_h = self.cur_h;
            self.target_w = target_w;
            self.target_h = target_h;
            self.anim_omega = spring_omega(anim_style, true, true);
            if !self.animating {
                self.animating = true;
                self.last_tick = None;
                self.anim_begin = Some(Instant::now());
                self.anim_frames = 0;
                self.anim_max_dt_ms = 0.0;
            }
        }

        // 2. 精确推进临界阻尼弹簧并挂接下一帧 vsync 回调（首帧即按 frame_dt 步进，无 1 帧滞后）
        if self.animating {
            let now = Instant::now();
            let dt = match self.last_tick {
                Some(prev) => {
                    let raw = now.saturating_duration_since(prev).as_secs_f32();
                    self.anim_max_dt_ms = self.anim_max_dt_ms.max(raw * 1000.0);
                    raw.clamp(0.001, 0.033)
                }
                None => frame_dt,
            };
            self.last_tick = Some(now);
            self.anim_frames = self.anim_frames.saturating_add(1);

            let (next_w, next_vw) = step_critically_damped_spring(
                self.cur_w,
                self.vel_w,
                self.target_w,
                self.anim_omega,
                dt,
            );
            let (next_h, next_vh) = step_critically_damped_spring(
                self.cur_h,
                self.vel_h,
                self.target_h,
                self.anim_omega,
                dt,
            );
            self.cur_w = next_w;
            self.vel_w = next_vw;
            self.cur_h = next_h;
            self.vel_h = next_vh;

            let settled = (self.target_w - self.cur_w).abs() < POS_EPSILON_PX
                && (self.target_h - self.cur_h).abs() < POS_EPSILON_PX
                && self.vel_w.abs() < VEL_EPSILON_PX_S
                && self.vel_h.abs() < VEL_EPSILON_PX_S;

            if settled {
                if self.perf_log
                    && let Some(begin) = self.anim_begin.take()
                {
                    let total_ms = begin.elapsed().as_secs_f32() * 1000.0;
                    let fps = if total_ms > 0.1 {
                        self.anim_frames as f32 / (total_ms / 1000.0)
                    } else {
                        0.0
                    };
                    eprintln!(
                        "[board-anim] style={anim_style:?} frames={} duration={total_ms:.1}ms fps={fps:.1} max_dt={:.1}ms",
                        self.anim_frames, self.anim_max_dt_ms
                    );
                }
                self.cur_w = self.target_w;
                self.cur_h = self.target_h;
                self.vel_w = 0.0;
                self.vel_h = 0.0;
                self.animating = false;
                self.last_tick = None;
                self.from_mode = mode;
            } else {
                window.request_animation_frame();
            }
        } else {
            self.cur_w = self.target_w;
            self.cur_h = self.target_h;
        }

        let animating = self.animating;
        let progress = if animating {
            let dw = (self.target_w - self.anim_start_w).abs();
            let dh = (self.target_h - self.anim_start_h).abs();
            if dw >= dh && dw > 1.0 {
                ((self.cur_w - self.anim_start_w).abs() / dw).clamp(0.0, 1.0)
            } else if dh > 1.0 {
                ((self.cur_h - self.anim_start_h).abs() / dh).clamp(0.0, 1.0)
            } else {
                1.0
            }
        } else {
            1.0
        };

        let cur_w = if vp_w > 1.0 {
            self.cur_w.clamp(4.0, vp_w)
        } else {
            self.cur_w.max(4.0)
        };
        let cur_h = if vp_h > 1.0 {
            self.cur_h.clamp(4.0, vp_h)
        } else {
            self.cur_h.max(4.0)
        };

        // 主展板文字配色统一跟随「常规 → 主题」
        let light_surface = self.ui_state.is_app_light_theme();
        let base_palette = theme::ThemePalette::for_light_surface(light_surface);
        let monochrome_palette = text_only.then(|| base_palette.monochrome());
        let palette = monochrome_palette.as_ref().unwrap_or(base_palette);

        let strip_color = match peak {
            Some(value) => palette.text.usage_color(value),
            None => rgb(palette.text.color_info),
        };
        let effective_bg_alpha = if drag_unlocked {
            bg_opacity.max(0.25)
        } else {
            bg_opacity
        };
        let panel_bg = theme::with_alpha_scale(rgba(palette.panel_bg), effective_bg_alpha);
        let border_color = if drag_unlocked {
            if text_only {
                // 纯文字模式拖拽解锁态使用高对比中性灰边框
                theme::with_alpha_scale(rgb(palette.text.text_primary), 0.75)
            } else {
                rgba(theme::BORDER_DRAG)
            }
        } else {
            theme::with_alpha_scale(rgba(palette.border_subtle), bg_opacity)
        };

        // 3. 静止贴边态：渲染纯状态色条（关闭标题栏或贴边收起态时清空设置按钮热区）
        if !show_header || mode == BoardDisplayState::DockedEdge {
            self.ui_state.set_settings_button_rect(None);
        }
        let panel = if mode == BoardDisplayState::DockedEdge && !animating {
            div()
                .flex_shrink_0()
                .w(px(cur_w))
                .h(px(cur_h))
                .opacity(opacity)
                .rounded(px(3.0))
                .bg(strip_color)
                .into_any_element()
        } else {
            // 贴边收起过渡期间保留原视图内容并柔和淡出，同时背景与圆角过渡到状态色条
            let collapsing_to_edge = mode == BoardDisplayState::DockedEdge && animating;
            let expanding_from_edge =
                self.from_mode == BoardDisplayState::DockedEdge && animating;
            let content_mode = if collapsing_to_edge {
                self.from_mode
            } else {
                mode
            };

            let content_opacity = if collapsing_to_edge {
                (1.0 - progress * 1.8).clamp(0.0, 1.0)
            } else if expanding_from_edge {
                (0.30 + 0.70 * progress).clamp(0.0, 1.0)
            } else if animating {
                (0.45 + 0.55 * progress).clamp(0.0, 1.0)
            } else {
                1.0
            };

            let bg_color = if collapsing_to_edge {
                let mix = ((progress - 0.45) / 0.55).clamp(0.0, 1.0);
                lerp_rgba(panel_bg, strip_color, mix)
            } else if expanding_from_edge {
                let mix = (1.0 - progress * 2.2).clamp(0.0, 1.0);
                lerp_rgba(panel_bg, strip_color, mix)
            } else {
                panel_bg
            };

            let radius = if collapsing_to_edge {
                lerp_f32(10.0, 3.0, progress)
            } else if expanding_from_edge {
                lerp_f32(3.0, 10.0, progress)
            } else {
                10.0
            };

            let border_alpha = if collapsing_to_edge {
                (1.0 - progress * 1.4).clamp(0.0, 1.0)
            } else if expanding_from_edge {
                progress
            } else {
                1.0
            };
            let current_border = Rgba {
                a: border_color.a * border_alpha,
                ..border_color
            };

            // 内层按展开态固定宽度并自带内边距，配合外层 overflow_hidden 防止缩放至 6px 边条时被 padding 撑开或文字折行
            let content_outer_w = layout.expanded_width;
            let inner_w = (content_outer_w - 2.0).max(80.0);

            let header_interactive = show_header && mode == BoardDisplayState::Expanded;
            let button_rect_active =
                header_interactive && cur_w >= content_outer_w - 2.0 && cur_h >= 36.0;
            if !button_rect_active {
                self.ui_state.set_settings_button_rect(None);
            }

            let mut content = div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .w(px(inner_w))
                .when(text_only, |el| el.px(px(10.0)).py(px(8.0)).gap(px(6.0)))
                .when(!text_only, |el| el.p(px(10.0)).gap(px(8.0)))
                .opacity(content_opacity);

            if show_header && content_mode != BoardDisplayState::DockedEdge {
                let ui_for_settings = Arc::clone(&self.ui_state);
                let ui_for_hotspot = Arc::clone(&self.ui_state);
                let drag_hint = drag_hint_state(
                    self.ui_state.is_click_through(),
                    self.ui_state.is_board_hovered(),
                    drag_unlocked,
                )
                .map(|hint| match hint {
                    DragHintState::HoldToDrag => (
                        crate::tr!(
                            "common.drag_hint",
                            key = self.ui_state.drag_modifier().label()
                        )
                        .into_owned(),
                        palette.text.text_secondary,
                    ),
                    DragHintState::DragMode => (
                        crate::tr!("common.drag_mode").into_owned(),
                        palette.text.color_info,
                    ),
                });

                let settings_btn = theme::settings_icon_button(
                    "board-settings-btn",
                    palette,
                    header_interactive,
                    move |_, _, _| {
                        if ui_for_settings.show_header()
                            && ui_for_settings.display_state() != BoardDisplayState::DockedEdge
                        {
                            ui_for_settings.request_open_settings();
                        }
                    },
                );

                content = content.child(
                    div()
                        .w_full()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            // 左侧组：标题 + 紧随其右侧的拖动模式提示
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .text_color(rgb(palette.text.text_primary))
                                        .whitespace_nowrap()
                                        .child(app_identity::app_name_base()),
                                )
                                .when(app_identity::IS_DEV, |el| {
                                    el.child(theme::dev_badge(&palette.text))
                                })
                                .when_some(drag_hint, |el, (hint_text, hint_color)| {
                                    el.child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(rgb(hint_color))
                                            .whitespace_nowrap()
                                            .flex_shrink_0()
                                            .child(hint_text),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .when(button_rect_active, |el| {
                                            el.on_children_prepainted(
                                                move |bounds, _window, _app| {
                                                    if let Some(b) = bounds.first() {
                                                        ui_for_hotspot.set_settings_button_rect(
                                                            Some(LogicalRect {
                                                                left: f32::from(b.origin.x),
                                                                top: f32::from(b.origin.y),
                                                                right: f32::from(
                                                                    b.origin.x + b.size.width,
                                                                ),
                                                                bottom: f32::from(
                                                                    b.origin.y + b.size.height,
                                                                ),
                                                            }),
                                                        );
                                                    }
                                                },
                                            )
                                        })
                                        .child(settings_btn),
                                ),
                        ),
                );
            }

            match content_mode {
                BoardDisplayState::Expanded => {
                    if content_info.is_empty()
                        && !content_info.work_panel
                        && !content_info.work_earned
                    {
                        content = content.child(theme::empty_state(palette));
                    } else {
                        for snap in &self.cached_snapshots {
                            let item = if text_only {
                                theme::detailed_provider_text_block(snap, palette)
                            } else {
                                theme::detailed_provider_card(snap, palette, bg_opacity)
                            };
                            content = content.child(item);
                        }
                        content = content.children(super::market::MarketCard::list(
                            &self.store, palette, text_only, bg_opacity,
                            mode == BoardDisplayState::Expanded && anim_style != AnimationStyle::None,
                            super::market::ChartPointer::Board(self.chart_cursor), window, cx));
                        content = content
                            .children(super::novel::panel_items(&self.store, palette, text_only, bg_opacity));
                        content = content
                            .children(super::custom::panel_items(&self.store, palette, text_only, bg_opacity));
                        if content_info.work_panel || content_info.work_earned {
                            let work_snapshot = content_info
                                .work_panel
                                .then(|| self.store.work_snapshot_now());
                            let today_earned = if work_cfg.earned_visible_on_panel() {
                                self.store.today_earned_now()
                            } else {
                                None
                            };
                            content = content.child(super::work::panel_card(
                                &work_cfg,
                                work_snapshot.as_ref(),
                                today_earned,
                                palette,
                                text_only,
                                bg_opacity,
                            ));
                        }
                    }
                }
                BoardDisplayState::DockedEdge => {}
            }

            if content_mode == BoardDisplayState::Expanded
                && let Some(footer) = theme::updated_at_footer_with_custom(
                    &self.cached_snapshots,
                    &custom_snapshots,
                    palette,
                    !show_header && app_identity::IS_DEV,
                )
            {
                content = content.child(footer);
            }

            // 仅在非动画且非贴边态上报内容自然高度，防止过渡帧/裁剪帧污染高度缓存
            let ui_for_measure = Arc::clone(&self.ui_state);
            let board_layout_sig = platform::board_layout_signature_with_content(
                &self.cached_snapshots,
                &content_info,
                show_header,
                text_only,
            );
            let measure_state = if !animating && mode == BoardDisplayState::Expanded {
                Some(mode)
            } else {
                None
            };

            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .w(px(cur_w))
                .h(px(cur_h))
                .opacity(opacity)
                .rounded(px(radius))
                .bg(bg_color)
                .border_1()
                .border_color(current_border)
                .when_some(measure_state, |el, steady_mode| {
                    el.on_children_prepainted(move |bounds, _window, _app| {
                        if let Some(child_bounds) = bounds.first() {
                            // 内容区自然高度 + 外层上下 border_1（2px）
                            let total_h = (f32::from(child_bounds.size.height) + 2.0).ceil() as i32;
                            ui_for_measure.set_measured_board_height(
                                steady_mode,
                                board_layout_sig,
                                total_h,
                            );
                        }
                    })
                })
                .id("board-scroll").overflow_y_scroll().overflow_x_hidden()
                .child(content)
                .into_any_element()
        };

        // 4. 在固定透明画布内按锚定边对齐，保证靠右/靠底展开时锚定边纹丝不动
        div()
            .size_full()
            .flex()
            .when(layout.align_right, |el| el.justify_end())
            .when(layout.align_bottom, |el| el.items_end())
            .child(panel)
            .into_any_element()
    }
}

/// 按动画手感与方向返回临界阻尼弹簧自然角频率（rad/s）
fn spring_omega(style: AnimationStyle, expanding: bool, minor_resize: bool) -> f32 {
    match style {
        AnimationStyle::Smooth => {
            if minor_resize {
                30.0
            } else if expanding {
                24.0
            } else {
                28.0
            }
        }
        AnimationStyle::Snappy | AnimationStyle::None => {
            if minor_resize {
                64.0
            } else if expanding {
                56.0
            } else {
                64.0
            }
        }
    }
}

/// 临界阻尼弹簧精确解析步进（与刷新率无关，任意 60/120/144Hz 稳定收敛）
fn step_critically_damped_spring(
    cur: f32,
    vel: f32,
    target: f32,
    omega: f32,
    dt: f32,
) -> (f32, f32) {
    let x0 = cur - target;
    let exp = (-omega * dt).exp();
    let c2 = vel + omega * x0;
    let next_x = (x0 + c2 * dt) * exp;
    let next_v = (c2 - omega * (x0 + c2 * dt)) * exp;
    (target + next_x, next_v)
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp_rgba(a: Rgba, b: Rgba, t: f32) -> Rgba {
    Rgba {
        r: lerp_f32(a.r, b.r, t),
        g: lerp_f32(a.g, b.g, t),
        b: lerp_f32(a.b, b.b, t),
        a: lerp_f32(a.a, b.a, t),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::config::DragModifier;

    #[test]
    fn drag_hint_state_requires_hover_and_modifier_drag() {
        assert_eq!(
            drag_hint_state(true, true, false),
            Some(DragHintState::HoldToDrag)
        );
        assert_eq!(
            drag_hint_state(true, true, true),
            Some(DragHintState::DragMode)
        );
        assert_eq!(drag_hint_state(true, false, false), None);
        assert_eq!(drag_hint_state(true, false, true), None);
        assert_eq!(drag_hint_state(false, true, false), None);
        assert_eq!(drag_hint_state(false, true, true), None);
        assert_eq!(drag_hint_state(false, false, false), None);
    }

    #[test]
    fn drag_hint_uses_configured_modifier_label() {
        let cases = [
            (DragModifier::Alt, "Alt"),
            (DragModifier::Ctrl, "Ctrl"),
            (DragModifier::Shift, "Shift"),
            (DragModifier::CtrlAlt, "Ctrl+Alt"),
        ];
        for (modifier, label) in cases {
            assert_eq!(modifier.label(), label);
            let hint = crate::tr!("common.drag_hint", key = modifier.label()).into_owned();
            assert!(hint.contains(label), "hint missing key label: {hint}");
        }
    }
}
