use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AsyncApp, Bounds, Context, ElementId, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Render, SharedString, WeakEntity, Window, div,
    prelude::*, px, relative, rgb, rgba,
};

use crate::core::app_identity;
use crate::core::config::{
    AnimationStyle, DefaultViewMode, DragModifier, OverlayTextTheme, ProviderConfig,
    TASKBAR_OFFSET_X_MAX, TASKBAR_OFFSET_X_MIN, TaskbarBoundsMode,
};
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::core::scheduler::SnapshotStore;
use crate::core::updater::{
    self, CURRENT_VERSION, UpdateErrorCode, UpdateManager, UpdatePhase,
};
use crate::platform::{self, UiRuntimeState};
use crate::ui::theme;

const BG_WINDOW: u32 = 0x0F121B;
const BG_SIDEBAR: u32 = 0x141824;
const BG_CONTROL: u32 = 0x23293D_FF;
const BG_CONTROL_HOVER: u32 = 0x2F3752_FF;
const BG_ACCENT_SOFT: u32 = 0x60A5FA_26;
const TEXT_ON_ACCENT: u32 = 0x0B1020;

const POLL_PRESETS: &[u64] = &[30, 60, 120, 180, 300, 600];

/// 设置主窗口左侧分组
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsSection {
    General,
    Overlay,
    Providers,
    Advanced,
    About,
}

impl SettingsSection {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Overlay,
        Self::Providers,
        Self::Advanced,
        Self::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Overlay => "展板与贴边",
            Self::Providers => "数据源",
            Self::Advanced => "高级",
            Self::About => "关于与更新",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "nav-general",
            Self::Overlay => "nav-overlay",
            Self::Providers => "nav-providers",
            Self::Advanced => "nav-advanced",
            Self::About => "nav-about",
        }
    }
}

/// 延迟滑动条类型（索引对应 SettingsView::slider_tracks 下标）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DelaySliderKind {
    Trigger = 0,
    Leave = 1,
    TrayHover = 2,
}

impl DelaySliderKind {
    fn index(self) -> usize {
        self as usize
    }

    fn max_ms(self) -> u64 {
        match self {
            Self::Trigger => 300,
            Self::Leave => 500,
            Self::TrayHover => 300,
        }
    }
}

/// 设置主窗口视图
pub struct SettingsView {
    store: Arc<SnapshotStore>,
    ui_state: Arc<UiRuntimeState>,
    update_manager: Arc<UpdateManager>,
    active_section: SettingsSection,
    autostart_enabled: bool,
    last_store_ver: u64,
    last_ui_ver: u64,
    last_update_ver: u64,
    dragging_slider: Option<DelaySliderKind>,
    slider_tracks: [Rc<Cell<Bounds<Pixels>>>; 3],
}

impl SettingsView {
    pub fn new(
        store: Arc<SnapshotStore>,
        ui_state: Arc<UiRuntimeState>,
        update_manager: Arc<UpdateManager>,
        open_about: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let store_watch = Arc::clone(&store);
        let ui_watch = Arc::clone(&ui_state);
        let update_watch = Arc::clone(&update_manager);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;

                if ui_watch.is_quit_requested() {
                    break;
                }

                let sv = store_watch.version();
                let uv = ui_watch.ui_version();
                let upv = update_watch.revision();
                let keep = this.update(cx, |view, cx| {
                    if view.last_store_ver != sv
                        || view.last_ui_ver != uv
                        || view.last_update_ver != upv
                    {
                        view.last_store_ver = sv;
                        view.last_ui_ver = uv;
                        view.last_update_ver = upv;
                        view.autostart_enabled = platform::is_autostart_enabled();
                        cx.notify();
                    }
                });
                if keep.is_err() {
                    break;
                }
            }
        })
        .detach();

        let last_store_ver = store.version();
        let last_ui_ver = ui_state.ui_version();
        let last_update_ver = update_manager.revision();
        Self {
            store,
            ui_state,
            update_manager,
            active_section: if open_about {
                SettingsSection::About
            } else {
                SettingsSection::General
            },
            autostart_enabled: platform::is_autostart_enabled(),
            last_store_ver,
            last_ui_ver,
            last_update_ver,
            dragging_slider: None,
            slider_tracks: [
                Rc::new(Cell::new(Bounds::default())),
                Rc::new(Cell::new(Bounds::default())),
                Rc::new(Cell::new(Bounds::default())),
            ],
        }
    }

    /// 切换到「关于与更新」标签（供托盘快捷入口唤醒已打开设置窗时调用）
    pub fn show_about_section(&mut self, cx: &mut Context<Self>) {
        self.active_section = SettingsSection::About;
        cx.notify();
    }

    fn apply_slider_x(&mut self, kind: DelaySliderKind, cursor_x: Pixels, cx: &mut Context<Self>) {
        let bounds = self.slider_tracks[kind.index()].get();
        if f32::from(bounds.size.width) <= 1.0 {
            return;
        }
        let ms = snap_slider_ms(bounds, cursor_x, kind.max_ms(), 10);
        match kind {
            DelaySliderKind::Trigger => self.ui_state.set_hover_trigger_delay_ms(ms),
            DelaySliderKind::Leave => self.ui_state.set_hover_leave_delay_ms(ms),
            DelaySliderKind::TrayHover => self.ui_state.set_tray_hover_delay_ms(ms),
        }
        cx.notify();
    }

    fn render_delay_slider(
        &self,
        kind: DelaySliderKind,
        current_ms: u64,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let max_ms = kind.max_ms();
        let ratio = (current_ms as f32 / max_ms as f32).clamp(0.0, 1.0);
        let track_slot = Rc::clone(&self.slider_tracks[kind.index()]);

        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(214.0))
                    .h(px(22.0))
                    .px(px(7.0))
                    .cursor_pointer()
                    .on_children_prepainted(move |bounds, _window, _app| {
                        if let Some(track_bounds) = bounds.first() {
                            track_slot.set(*track_bounds);
                        }
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                            this.dragging_slider = Some(kind);
                            this.apply_slider_x(kind, event.position.x, cx);
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(rgba(theme::BG_TRACK))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ratio))
                                    .rounded(px(3.0))
                                    .bg(rgb(theme::COLOR_INFO)),
                            )
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-4.0))
                                    .left(relative(ratio))
                                    .ml(px(-7.0))
                                    .w(px(14.0))
                                    .h(px(14.0))
                                    .rounded(px(7.0))
                                    .bg(rgb(theme::TEXT_PRIMARY))
                                    .border_1()
                                    .border_color(rgb(theme::COLOR_INFO)),
                            ),
                    ),
            )
            .child(
                div()
                    .min_w(px(46.0))
                    .flex()
                    .justify_end()
                    .text_size(px(12.0))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(format!("{current_ms}ms")),
            )
            .into_any_element()
    }

    fn start_update_check(&mut self, cx: &mut Context<Self>) {
        let repo = self.ui_state.config_snapshot().update.github_repo;
        updater::spawn_check(Arc::clone(&self.update_manager), repo);
        cx.notify();
    }

    fn start_update_download(&mut self, cx: &mut Context<Self>) {
        updater::spawn_download(Arc::clone(&self.update_manager));
        cx.notify();
    }

    fn install_staged_update(&mut self, cx: &mut Context<Self>) {
        if let Err(message) = platform::check_self_update_writable() {
            self.update_manager.report_install_failed(&message);
            cx.notify();
            return;
        }
        let Some(staged_path) = self.update_manager.status().staged_path else {
            self.update_manager
                .report_install_failed("未找到已下载的更新包，请重新下载。");
            cx.notify();
            return;
        };
        if self.update_manager.begin_install().is_err() {
            cx.notify();
            return;
        }
        match platform::launch_staged_update_installer(&staged_path) {
            Ok(()) => {
                self.ui_state.request_quit();
            }
            Err(message) => {
                self.update_manager
                    .report_install_failed(&format!("启动更新助手失败：{message}"));
            }
        }
        cx.notify();
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let update_status = self.update_manager.status();
        let about_dot = matches!(
            update_status.phase,
            UpdatePhase::Available | UpdatePhase::Ready
        ) || (update_status.phase == UpdatePhase::Error
            && update_status.staged_path.is_some());
        // 品牌区：正式版保持单行；DEV 版采用紧凑双行，避免在 164px 侧栏内被挤压截断
        let brand = if app_identity::IS_DEV {
            div()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("Peek Panel"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(format!("v{CURRENT_VERSION}")),
                        )
                        .child(theme::dev_badge(&theme::TextPalette::LIGHT)),
                )
                .into_any_element()
        } else {
            div()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("Peek Panel"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!("v{CURRENT_VERSION}")),
                )
                .into_any_element()
        };
        let mut nav = div()
            .flex()
            .flex_col()
            .w(px(164.0))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(BG_SIDEBAR))
            .border_r_1()
            .border_color(rgba(theme::BORDER_SUBTLE))
            .p(px(12.0))
            .gap(px(4.0))
            .child(brand);

        for section in SettingsSection::ALL {
            let active = self.active_section == section;
            let mut content = div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .child(section.label());
            if section == SettingsSection::About && about_dot {
                content = content.child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(3.5))
                        .bg(rgb(theme::COLOR_INFO)),
                );
            }
            let item = div()
                .id(section.id())
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(13.0))
                .when(active, |el| {
                    el.bg(rgba(BG_ACCENT_SOFT))
                        .text_color(rgb(theme::COLOR_INFO))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |el| {
                    el.text_color(rgb(theme::TEXT_SECONDARY))
                        .hover(|s| s.bg(rgba(BG_CONTROL)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_section = section;
                    cx.notify();
                }))
                .child(content);
            nav = nav.child(item);
        }

        nav.into_any_element()
    }

    fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let autostart = self.autostart_enabled;
        let overlay_on = self.ui_state.is_overlay_enabled();
        let taskbar_on = self.ui_state.is_taskbar_enabled();
        let avoid_overlap = self.ui_state.is_taskbar_avoid_overlap();
        let max_items = cfg.taskbar.max_items.clamp(1, 5);
        let tray_on = cfg.tray.enabled;
        let metric_mode = self.ui_state.primary_metric();

        let metric_modes = [
            (PrimaryMetricMode::FiveHour, "5h 窗口", 0),
            (PrimaryMetricMode::Highest, "最高值", 1),
        ];
        let mut metric_group = div().flex().items_center().gap(px(4.0));
        for (mode, label, idx) in metric_modes {
            metric_group = metric_group.child(segment_button(
                ElementId::named_usize("primary-metric", idx),
                label.to_string(),
                metric_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_primary_metric(mode);
                    cx.notify();
                }),
            ));
        }

        let autostart_control = if platform::is_autostart_available() {
            toggle_switch(
                "toggle-autostart",
                autostart,
                cx.listener(|this, _, _, cx| {
                    let next = !this.autostart_enabled;
                    platform::set_autostart_enabled(next);
                    this.autostart_enabled = platform::is_autostart_enabled();
                    cx.notify();
                }),
            )
        } else {
            disabled_toggle_switch(autostart)
        };

        let card = section_card()
            .child(setting_row("开机自启", autostart_control))
            .child(row_divider())
            .child(setting_row(
                "桌面悬浮展板",
                toggle_switch(
                    "toggle-overlay-enabled",
                    overlay_on,
                    cx.listener(move |this, _, _, cx| {
                        let next = !this.ui_state.is_overlay_enabled();
                        this.ui_state.set_overlay_enabled(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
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
            .child(setting_row(
                "托盘悬停卡片",
                toggle_switch(
                    "toggle-tray-hover",
                    tray_on,
                    cx.listener(move |this, _, _, cx| {
                        this.ui_state.set_tray_enabled(!tray_on);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row("默认展示指标", metric_group.into_any_element()))
            .child(row_divider())
            .child(setting_row(
                "额度数据",
                action_button(
                    "btn-refresh-now",
                    "立即刷新",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.store.trigger_reload();
                        this.store.trigger_refresh();
                        cx.notify();
                    }),
                ),
            ));

        section_page("常规", vec![card.into_any_element()])
    }

    fn render_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let overlay_on = self.ui_state.is_overlay_enabled();
        let opacity_pct = (self.ui_state.opacity_ratio() * 100.0).round() as i32;
        let bg_opacity_pct = (self.ui_state.background_opacity_ratio() * 100.0).round() as i32;
        let show_header = self.ui_state.show_header();
        let text_only = self.ui_state.is_text_only();
        let text_theme = self.ui_state.text_theme();
        let click_through = self.ui_state.is_click_through();
        let modifier = cfg.overlay.drag_modifier;
        let default_mode = self.ui_state.default_mode();
        let dock_enabled = self.ui_state.is_dock_enabled();
        let expand_hover = cfg.hover.expand_on_hover;
        let anim_style = self.ui_state.animation_style();

        let trigger_ms = cfg.hover.enter_delay_ms;
        let dock_trigger_ms = cfg.dock.show_delay_ms;
        let leave_ms = cfg.hover.leave_delay_ms;
        let dock_leave_ms = cfg.dock.hide_delay_ms;
        let tray_hover_ms = cfg.tray.hover_delay_ms;
        let tray_leave_ms = cfg.tray.hide_delay_ms;

        // 默认视图模式
        let view_modes = [
            (DefaultViewMode::Compact, "简洁", 0),
            (DefaultViewMode::Expanded, "明细", 1),
        ];
        let mut default_mode_group = div().flex().items_center().gap(px(4.0));
        for (mode, label, idx) in view_modes {
            default_mode_group = default_mode_group.child(segment_button(
                ElementId::named_usize("default-mode", idx),
                label.to_string(),
                default_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_default_mode(mode);
                    cx.notify();
                }),
            ));
        }

        // 整体透明度预设 + 微调步进
        let mut opacity_presets = div().flex().items_center().gap(px(4.0));
        for pct in [55_i32, 70, 85, 100] {
            let selected = (opacity_pct - pct).abs() <= 2;
            opacity_presets = opacity_presets.child(segment_button(
                ElementId::named_usize("opacity-preset", pct as usize),
                format!("{pct}%"),
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_opacity_ratio(pct as f32 / 100.0);
                    cx.notify();
                }),
            ));
        }
        let opacity_control = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(opacity_presets)
            .child(stepper_control(
                "opacity-dec",
                "opacity-inc",
                format!("{opacity_pct}%"),
                opacity_pct > 20,
                opacity_pct < 100,
                cx.listener(move |this, _, _, cx| {
                    let next = ((opacity_pct - 5).max(20)) as f32 / 100.0;
                    this.ui_state.set_opacity_ratio(next);
                    cx.notify();
                }),
                cx.listener(move |this, _, _, cx| {
                    let next = ((opacity_pct + 5).min(100)) as f32 / 100.0;
                    this.ui_state.set_opacity_ratio(next);
                    cx.notify();
                }),
            ))
            .into_any_element();

        // 背景透明度预设 + 微调步进（0% 为彻底透明无框）
        let mut bg_opacity_presets = div().flex().items_center().gap(px(4.0));
        for pct in [0_i32, 35, 70, 100] {
            let selected = (bg_opacity_pct - pct).abs() <= 2;
            bg_opacity_presets = bg_opacity_presets.child(segment_button(
                ElementId::named_usize("bg-opacity-preset", pct as usize),
                format!("{pct}%"),
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_background_opacity_ratio(pct as f32 / 100.0);
                    cx.notify();
                }),
            ));
        }
        let bg_opacity_control = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(bg_opacity_presets)
            .child(stepper_control(
                "bg-opacity-dec",
                "bg-opacity-inc",
                format!("{bg_opacity_pct}%"),
                bg_opacity_pct > 0,
                bg_opacity_pct < 100,
                cx.listener(move |this, _, _, cx| {
                    let next = ((bg_opacity_pct - 5).max(0)) as f32 / 100.0;
                    this.ui_state.set_background_opacity_ratio(next);
                    cx.notify();
                }),
                cx.listener(move |this, _, _, cx| {
                    let next = ((bg_opacity_pct + 5).min(100)) as f32 / 100.0;
                    this.ui_state.set_background_opacity_ratio(next);
                    cx.notify();
                }),
            ))
            .into_any_element();

        // 文字配色分段按钮
        let text_themes = [
            (OverlayTextTheme::Auto, "自动", 0),
            (OverlayTextTheme::Light, "浅色", 1),
            (OverlayTextTheme::Dark, "深色", 2),
        ];
        let mut text_theme_group = div().flex().items_center().gap(px(4.0));
        for (item, label, idx) in text_themes {
            text_theme_group = text_theme_group.child(segment_button(
                ElementId::named_usize("text-theme", idx),
                label.to_string(),
                text_theme == item,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_text_theme(item);
                    cx.notify();
                }),
            ));
        }

        // 拖拽解锁修饰键
        let modifiers = [
            (DragModifier::Alt, "Alt", 0),
            (DragModifier::Ctrl, "Ctrl", 1),
            (DragModifier::Shift, "Shift", 2),
            (DragModifier::CtrlAlt, "Ctrl+Alt", 3),
        ];
        let mut modifier_group = div().flex().items_center().gap(px(4.0));
        for (item, label, idx) in modifiers {
            modifier_group = modifier_group.child(segment_button(
                ElementId::named_usize("drag-mod", idx),
                label.to_string(),
                modifier == item,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_drag_modifier(item);
                    cx.notify();
                }),
            ));
        }

        // 响应速度预设（仅联动三条响应延迟，与动画效果解耦）
        let is_standard = trigger_ms == 90
            && dock_trigger_ms == 90
            && leave_ms == 260
            && (dock_leave_ms == 260 || dock_leave_ms == 280)
            && tray_hover_ms == 120
            && tray_leave_ms == 260;
        let is_fast = trigger_ms == 40
            && dock_trigger_ms == 40
            && leave_ms == 150
            && dock_leave_ms == 150
            && tray_hover_ms == 50
            && tray_leave_ms == 150;
        let is_turbo = trigger_ms == 0
            && dock_trigger_ms == 0
            && leave_ms == 0
            && dock_leave_ms == 0
            && tray_hover_ms == 0
            && tray_leave_ms == 0;
        let is_custom = !is_standard && !is_fast && !is_turbo;

        let speed_presets = [
            ("标准", is_standard, 90_u64, 260_u64, 260_u64, 120_u64, 0_usize),
            ("快速", is_fast, 40, 150, 150, 50, 1),
            ("极速", is_turbo, 0, 0, 0, 0, 2),
        ];
        let mut speed_group = div().flex().items_center().gap(px(4.0));
        for (label, selected, t_ms, dl_ms, hl_ms, tr_ms, idx) in speed_presets {
            speed_group = speed_group.child(segment_button(
                ElementId::named_usize("speed-preset", idx),
                label.to_string(),
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state
                        .apply_speed_preset(t_ms, dl_ms, hl_ms, tr_ms);
                    cx.notify();
                }),
            ));
        }
        speed_group = speed_group.child(segment_status("自定义", is_custom));

        // 动画效果（独立控制展开/收起动画曲线，不修改响应延迟预设）
        let anim_styles = [
            (AnimationStyle::Smooth, "顺滑", 0),
            (AnimationStyle::Snappy, "疾速", 1),
            (AnimationStyle::None, "关闭", 2),
        ];
        let mut anim_group = div().flex().items_center().gap(px(4.0));
        for (style, label, idx) in anim_styles {
            anim_group = anim_group.child(segment_button(
                ElementId::named_usize("anim-style", idx),
                label.to_string(),
                anim_style == style,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_animation_style(style);
                    cx.notify();
                }),
            ));
        }

        // 悬停触发延迟 / 移出收起延迟 / 托盘弹窗延迟（滑动条，支持 0ms 及 10ms 步长吸附）
        let trigger_slider = self.render_delay_slider(DelaySliderKind::Trigger, trigger_ms, cx);
        let leave_slider = self.render_delay_slider(DelaySliderKind::Leave, leave_ms, cx);
        let tray_delay_slider =
            self.render_delay_slider(DelaySliderKind::TrayHover, tray_hover_ms, cx);

        let base_card = section_card()
            .child(setting_row(
                "显示桌面展板",
                toggle_switch(
                    "toggle-overlay-enabled-overlay",
                    overlay_on,
                    cx.listener(move |this, _, _, cx| {
                        let next = !this.ui_state.is_overlay_enabled();
                        this.ui_state.set_overlay_enabled(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row("默认视图模式", default_mode_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("整体透明度", opacity_control))
            .child(row_divider())
            .child(setting_row("背景透明度", bg_opacity_control))
            .child(row_divider())
            .child(setting_row(
                "显示标题栏",
                toggle_switch(
                    "toggle-show-header",
                    show_header,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.show_header();
                        this.ui_state.set_show_header(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row(
                "纯文字模式",
                toggle_switch(
                    "toggle-text-only",
                    text_only,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.is_text_only();
                        this.ui_state.set_text_only(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row("文字配色", text_theme_group.into_any_element()))
            .child(row_divider())
            .child(setting_row(
                "点击穿透",
                toggle_switch(
                    "toggle-click-through",
                    click_through,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.is_click_through();
                        this.ui_state.set_click_through(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row("拖拽解锁键", modifier_group.into_any_element()))
            .child(row_divider())
            .child(setting_row(
                "靠边自动隐藏",
                toggle_switch(
                    "toggle-dock-enabled",
                    dock_enabled,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.ui_state.is_dock_enabled();
                        this.ui_state.set_dock_enabled(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row(
                "悬停展开明细",
                toggle_switch(
                    "toggle-hover-expand",
                    expand_hover,
                    cx.listener(move |this, _, _, cx| {
                        this.ui_state.set_expand_on_hover(!expand_hover);
                        cx.notify();
                    }),
                ),
            ));

        let speed_card = section_card()
            .child(setting_row("响应速度预设", speed_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("动画效果", anim_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("悬停触发延迟", trigger_slider))
            .child(row_divider())
            .child(setting_row("移出收起延迟", leave_slider))
            .child(row_divider())
            .child(setting_row("托盘弹窗延迟", tray_delay_slider));

        section_page(
            "展板与贴边",
            vec![base_card.into_any_element(), speed_card.into_any_element()],
        )
    }

    fn render_providers(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let snap_map: HashMap<String, QuotaSnapshot> = self
            .store
            .list()
            .into_iter()
            .map(|s| (s.provider_id.clone(), s))
            .collect();

        let mut list = section_card();
        for (idx, provider) in cfg.providers.iter().enumerate() {
            if idx > 0 {
                list = list.child(row_divider());
            }
            list = list.child(self.render_provider_row(idx, provider, snap_map.get(provider.id()), cx));
        }

        section_page("数据源", vec![list.into_any_element()])
    }

    fn render_advanced(&self, cx: &mut Context<Self>) -> AnyElement {
        let bounds_mode = self.ui_state.taskbar_bounds_mode();
        let offset_x = self.ui_state.taskbar_offset_x();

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
            .child(setting_row("任务栏边界探测", mode_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("任务栏水平偏移", offset_control));

        section_page("高级", vec![card.into_any_element()])
    }

    fn render_provider_row(
        &self,
        idx: usize,
        provider: &ProviderConfig,
        snapshot: Option<&QuotaSnapshot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = provider.id().to_string();
        let enabled = provider.enabled();
        let interval = provider.poll_interval_secs();

        let (status_text, status_color) = if !enabled {
            ("已停用", rgb(theme::TEXT_MUTED))
        } else if let Some(snap) = snapshot {
            match &snap.status {
                ProviderStatus::Ok => ("正常", rgb(theme::COLOR_OK)),
                ProviderStatus::AuthMissing => ("未登录", rgb(theme::COLOR_WARN)),
                ProviderStatus::RateLimited => ("429 限流", rgb(theme::COLOR_CRIT)),
                ProviderStatus::Error(_) => ("异常", rgb(theme::COLOR_CRIT)),
            }
        } else {
            ("等待拉取", rgb(theme::TEXT_MUTED))
        };

        let prev_interval = prev_poll_preset(interval);
        let next_interval = next_poll_preset(interval);
        let id_dec = id.clone();
        let id_inc = id.clone();
        let id_toggle = id.clone();
        let id_pool = id;

        let main_row = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .min_w(px(0.0))
            .py(px(6.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(provider.display_name().to_string()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba(BG_CONTROL))
                            .text_size(px(10.5))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(provider.kind_label()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(status_color)
                            .child(status_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(12.0))
                    .child(stepper_control(
                        ElementId::named_usize("prov-int-dec", idx),
                        ElementId::named_usize("prov-int-inc", idx),
                        format_interval(interval),
                        prev_interval.is_some(),
                        next_interval.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            if let Some(secs) = prev_interval
                                && this.ui_state.set_provider_poll_interval(&id_dec, secs)
                            {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                        cx.listener(move |this, _, _, cx| {
                            if let Some(secs) = next_interval
                                && this.ui_state.set_provider_poll_interval(&id_inc, secs)
                            {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    ))
                    .child(toggle_switch(
                        ElementId::named_usize("prov-toggle", idx),
                        enabled,
                        cx.listener(move |this, _, _, cx| {
                            if this.ui_state.set_provider_enabled(&id_toggle, !enabled) {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    )),
            );

        let mut container = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .child(main_row);
        if let ProviderConfig::Agy {
            show_claude_pool, ..
        } = provider
        {
            let show = *show_claude_pool;
            container = container.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(14.0))
                    .pt(px(2.0))
                    .pb(px(6.0))
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child("Claude/GPT 池子"),
                    )
                    .child(toggle_switch(
                        ElementId::named_usize("prov-agy-claude-pool", idx),
                        show,
                        cx.listener(move |this, _, _, cx| {
                            if this.ui_state.set_agy_show_claude_pool(&id_pool, !show) {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    )),
            );
        }

        container.into_any_element()
    }

    fn render_about(&self, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.ui_state.config_snapshot().update.github_repo;
        let repo_display = if repo.trim().is_empty() {
            "未配置".to_string()
        } else {
            repo.trim().to_string()
        };
        let status = self.update_manager.status();

        let mut current_version_row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(format!("v{}", status.current_version)),
            );
        if app_identity::IS_DEV {
            current_version_row =
                current_version_row.child(theme::dev_badge(&theme::TextPalette::LIGHT));
        }

        let info_card = section_card()
            .child(setting_row(
                "当前版本",
                current_version_row.into_any_element(),
            ))
            .child(row_divider())
            .child(setting_row(
                "更新仓库",
                div()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(repo_display)
                    .into_any_element(),
            ));

        let busy = matches!(
            status.phase,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
        ) || self.update_manager.is_busy();
        let check_label = if status.phase == UpdatePhase::Checking {
            "检查中..."
        } else {
            "检查更新"
        };
        let check_btn = action_button_enabled(
            "btn-check-update",
            check_label,
            false,
            !busy,
            cx.listener(|this, _, _, cx| {
                this.start_update_check(cx);
            }),
        );

        let (status_text, status_color) = match status.phase {
            UpdatePhase::Idle => ("可手动检查新版本".to_string(), rgb(theme::TEXT_SECONDARY)),
            UpdatePhase::Checking => ("正在检查更新...".to_string(), rgb(theme::TEXT_SECONDARY)),
            UpdatePhase::UpToDate => ("当前已是最新版本".to_string(), rgb(theme::COLOR_OK)),
            UpdatePhase::Available => ("发现新版本".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Downloading => ("正在下载更新...".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Ready => ("更新已下载，等待安装".to_string(), rgb(theme::COLOR_OK)),
            UpdatePhase::Installing => ("正在安装更新...".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Error => match status.error_code {
                Some(UpdateErrorCode::RepoNotConfigured) => {
                    ("未配置更新仓库".to_string(), rgb(theme::COLOR_WARN))
                }
                Some(UpdateErrorCode::NoReleaseYet) => {
                    ("暂无已发布版本".to_string(), rgb(theme::TEXT_SECONDARY))
                }
                Some(UpdateErrorCode::Busy) => {
                    ("更新操作正在进行".to_string(), rgb(theme::TEXT_SECONDARY))
                }
                _ => ("更新未完成".to_string(), rgb(theme::COLOR_CRIT)),
            },
        };

        let mut update_card = section_card()
            .child(setting_row("版本更新", check_btn))
            .child(row_divider())
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(status_color)
                    .child(status_text),
            );

        if let Some(latest) = status.latest_version.as_deref()
            && !matches!(status.phase, UpdatePhase::Idle | UpdatePhase::UpToDate)
        {
            let mut label = format!("新版本 v{latest}");
            if let Some(date) = status.published_at.as_deref().and_then(|s| s.get(..10)) {
                label.push_str(&format!("（{date}）"));
            }
            update_card = update_card.child(row_divider()).child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(rgb(theme::COLOR_INFO))
                    .child(label),
            );
        }

        if let Some(notes) = status
            .notes
            .as_deref()
            .filter(|notes| !notes.trim().is_empty())
        {
            update_card = update_card.child(row_divider()).child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w(px(0.0))
                    .gap(px(6.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("更新说明"),
                    )
                    .child(
                        div()
                            .id("update-notes-scroll")
                            .w_full()
                            .min_w(px(0.0))
                            .max_h(px(220.0))
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
                                    .child(notes.to_string()),
                            ),
                    ),
            );
        }

        if status.phase == UpdatePhase::Downloading {
            let total = status.total_bytes.unwrap_or(0);
            let ratio = if total > 0 {
                (status.downloaded_bytes as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let progress_text = match status.total_bytes {
                Some(total) if total > 0 => format!(
                    "{:.1} / {:.1} MiB",
                    status.downloaded_bytes as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0
                ),
                _ => format!(
                    "已下载 {:.1} MiB",
                    status.downloaded_bytes as f64 / 1_048_576.0
                ),
            };
            update_card = update_card.child(row_divider()).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(rgba(theme::BG_TRACK))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ratio))
                                    .rounded(px(3.0))
                                    .bg(rgb(theme::COLOR_INFO)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(progress_text),
                    ),
            );
        }

        if status.phase == UpdatePhase::Error {
            let simple_error = matches!(
                status.error_code,
                Some(UpdateErrorCode::NoReleaseYet) | Some(UpdateErrorCode::RepoNotConfigured)
            );
            if !simple_error
                && let Some(message) = status
                    .error_message
                    .as_deref()
                    .filter(|message| !message.trim().is_empty())
            {
                update_card = update_card.child(row_divider()).child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .py(px(6.0))
                        .text_size(px(12.0))
                        .text_color(rgb(theme::COLOR_CRIT))
                        .child(message.to_string()),
                );
            }
        }

        let install_retry = status.phase == UpdatePhase::Error
            && status.error_code == Some(UpdateErrorCode::InstallFailed)
            && status.staged_path.is_some();
        let primary_install = install_retry || status.phase == UpdatePhase::Ready;
        let primary_label = if primary_install {
            Some("安装并重启")
        } else if !primary_install
            && (status.phase == UpdatePhase::Available
                || (status.phase == UpdatePhase::Error && status.can_download))
        {
            Some("下载并更新")
        } else {
            None
        };

        let mut action_row = div().flex().items_center().gap(px(8.0)).py(px(8.0));
        if let Some(label) = primary_label {
            action_row = action_row.child(action_button_enabled(
                "btn-update-primary",
                label,
                true,
                !busy,
                cx.listener(move |this, _, _, cx| {
                    if primary_install {
                        this.install_staged_update(cx);
                    } else {
                        this.start_update_download(cx);
                    }
                }),
            ));
        }
        let releases_url = status.release_url.clone().unwrap_or_else(|| {
            let repo_trim = repo.trim().trim_matches('/');
            if repo_trim.is_empty() {
                "https://github.com/kentxxq/peek-panel/releases".to_string()
            } else {
                format!("https://github.com/{repo_trim}/releases")
            }
        });
        action_row = action_row.child(action_button(
            "btn-open-releases",
            "前往 Releases",
            false,
            cx.listener(move |_, _, _, _| {
                platform::open_external_url(&releases_url);
            }),
        ));
        update_card = update_card
            .child(row_divider())
            .child(action_row.into_any_element());

        section_page(
            "关于与更新",
            vec![info_card.into_any_element(), update_card.into_any_element()],
        )
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_section {
            SettingsSection::General => self.render_general(cx),
            SettingsSection::Overlay => self.render_overlay(cx),
            SettingsSection::Providers => self.render_providers(cx),
            SettingsSection::Advanced => self.render_advanced(cx),
            SettingsSection::About => self.render_about(cx),
        };

        div()
            .flex()
            .flex_row()
            .size_full()
            .bg(rgb(BG_WINDOW))
            .text_color(rgb(theme::TEXT_PRIMARY))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if let Some(kind) = this.dragging_slider {
                    if event.dragging() {
                        this.apply_slider_x(kind, event.position.x, cx);
                    } else {
                        this.dragging_slider = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging_slider = None;
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging_slider = None;
                }),
            )
            .child(self.render_sidebar(cx))
            .child(
                div()
                    .id("settings-content-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .p(px(20.0))
                    .child(content),
            )
    }
}

fn section_page(title: &'static str, blocks: Vec<AnyElement>) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .gap(px(14.0))
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(title),
        );
    for b in blocks {
        col = col.child(b);
    }
    col.into_any_element()
}

fn section_card() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(rgba(theme::BG_CARD))
        .border_1()
        .border_color(rgba(theme::BORDER_SUBTLE))
}

fn row_divider() -> gpui::Div {
    div()
        .w_full()
        .h(px(1.0))
        .bg(rgba(theme::BORDER_SUBTLE))
}

fn setting_row(label: &'static str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .min_w(px(0.0))
        .py(px(8.0))
        .gap(px(12.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.0))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(label),
        )
        .child(
            div()
                .min_w(px(0.0))
                .flex_shrink_1()
                .child(control),
        )
        .into_any_element()
}

fn disabled_toggle_switch(checked: bool) -> AnyElement {
    div()
        .flex()
        .items_center()
        .w(px(40.0))
        .h(px(22.0))
        .px(px(3.0))
        .rounded(px(11.0))
        .opacity(0.45)
        .when(checked, |el| el.bg(rgb(theme::COLOR_INFO)).justify_end())
        .when(!checked, |el| el.bg(rgba(BG_CONTROL)).justify_start())
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(rgb(theme::TEXT_MUTED)),
        )
        .into_any_element()
}

fn toggle_switch(
    id: impl Into<ElementId>,
    checked: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .w(px(40.0))
        .h(px(22.0))
        .px(px(3.0))
        .rounded(px(11.0))
        .cursor_pointer()
        .when(checked, |el| el.bg(rgb(theme::COLOR_INFO)).justify_end())
        .when(!checked, |el| el.bg(rgba(BG_CONTROL)).justify_start())
        .on_click(on_click)
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(rgb(theme::TEXT_PRIMARY)),
        )
        .into_any_element()
}

fn segment_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .text_size(px(12.0))
        .when(selected, |el| {
            el.bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |el| {
            el.bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
        })
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

fn segment_status(label: impl Into<SharedString>, selected: bool) -> AnyElement {
    div()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .text_size(px(12.0))
        .when(selected, |el| {
            el.bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |el| {
            el.bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_MUTED))
        })
        .child(label.into())
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn stepper_control(
    dec_id: impl Into<ElementId>,
    inc_id: impl Into<ElementId>,
    value: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    on_dec: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_inc: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let dec = div()
        .id(dec_id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .bg(rgba(BG_CONTROL))
        .text_size(px(13.0))
        .when(can_dec, |el| {
            el.cursor_pointer()
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
                .on_click(on_dec)
        })
        .when(!can_dec, |el| el.text_color(rgb(theme::TEXT_MUTED)))
        .child("-");

    let inc = div()
        .id(inc_id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .bg(rgba(BG_CONTROL))
        .text_size(px(13.0))
        .when(can_inc, |el| {
            el.cursor_pointer()
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
                .on_click(on_inc)
        })
        .when(!can_inc, |el| el.text_color(rgb(theme::TEXT_MUTED)))
        .child("+");

    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(dec)
        .child(
            div()
                .min_w(px(40.0))
                .flex()
                .justify_center()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(value.into()),
        )
        .child(inc)
        .into_any_element()
}

fn action_button(
    id: impl Into<ElementId>,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    action_button_enabled(id, label, primary, true, on_click)
}

fn action_button_enabled(
    id: impl Into<ElementId>,
    label: &'static str,
    primary: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut button = div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .text_size(px(12.0));
    if enabled {
        button = button.cursor_pointer();
        button = if primary {
            button
                .bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        } else {
            button
                .bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
        };
        button = button.on_click(on_click);
    } else {
        button = button
            .bg(rgba(BG_CONTROL))
            .text_color(rgb(theme::TEXT_MUTED));
    }
    button.child(label).into_any_element()
}

fn prev_poll_preset(current: u64) -> Option<u64> {
    POLL_PRESETS.iter().copied().rev().find(|&v| v < current)
}

fn next_poll_preset(current: u64) -> Option<u64> {
    POLL_PRESETS.iter().copied().find(|&v| v > current)
}

fn snap_slider_ms(bounds: Bounds<Pixels>, cursor_x: Pixels, max_ms: u64, step_ms: u64) -> u64 {
    let left = f32::from(bounds.origin.x);
    let width = f32::from(bounds.size.width).max(1.0);
    let ratio = ((f32::from(cursor_x) - left) / width).clamp(0.0, 1.0);
    let raw = ratio * max_ms as f32;
    let snapped = ((raw / step_ms as f32).round() as u64) * step_ms;
    snapped.min(max_ms)
}

fn format_interval(secs: u64) -> String {
    if secs >= 60 && secs % 60 == 0 {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}
