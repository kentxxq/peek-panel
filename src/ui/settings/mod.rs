use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AsyncApp, Context, ElementId, Entity, IntoElement, Render, ScrollHandle, Task,
    WeakEntity, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Sizable, Selectable, StyledExt,
    button::{Button, ButtonGroup, ButtonVariants},
    form::{Field, Form},
    group_box::{GroupBox, GroupBoxVariants},
    h_flex,
    input::{Input, InputEvent, InputState},
    progress::Progress,
    scroll::ScrollableElement,
    separator::Separator,
    sidebar::{Sidebar, SidebarItem, SidebarMenu, SidebarMenuItem},
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
    tag::Tag,
    v_flex,
};

use crate::core::app_identity;
use crate::core::config::{
    AnimationStyle, AppLanguage, AppTheme, DragModifier, ProviderConfig, TASKBAR_OFFSET_X_MAX,
    TASKBAR_OFFSET_X_MIN, TaskbarBoundsMode,
};
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::core::scheduler::SnapshotStore;
use crate::core::updater::{self, CURRENT_VERSION, UpdateErrorCode, UpdateManager, UpdatePhase};
use crate::platform::{self, UiRuntimeState};
use crate::ui::theme;

const POLL_PRESETS: &[u64] = &[30, 60, 120, 180, 300, 600];
const PAGE_FADE_DURATION: Duration = Duration::from_millis(150);
const DELAY_SLIDER_MAX_MS: [u64; 3] = [300, 500, 300];

mod about;
mod components;
mod general;
mod market;
mod navigation;
mod overlay;
mod taskbar;
mod tokens;
use components::*;
use navigation::SettingsSection;

/// 延迟滑动条类型（索引对应 SettingsView::delay_sliders 下标）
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
        DELAY_SLIDER_MAX_MS[self.index()]
    }
}

fn slider_event_value(event: &SliderEvent) -> f32 {
    match event {
        SliderEvent::Change(value) | SliderEvent::Release(value) => value.end(),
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
    search_input: Entity<InputState>,
    search_results: Vec<crate::core::market::Stock>,
    search_pending: Option<Task<()>>,
    search_empty: bool,
    opacity_slider: Entity<SliderState>,
    background_slider: Entity<SliderState>,
    delay_sliders: [Entity<SliderState>; 3],
    taskbar_offset_slider: Entity<SliderState>,
    page_scroll: ScrollHandle,
    notes_scroll: ScrollHandle,
    page_fade_from: f32,
    page_fade_start: Option<Instant>,
    last_window_title: String,
    /// 已同步到原生标题栏的 (浅色主题, 标题栏底色 0xRRGGBB)
    last_applied_titlebar: Option<(bool, u32)>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl SettingsView {
    pub fn new(
        store: Arc<SnapshotStore>,
        ui_state: Arc<UiRuntimeState>,
        update_manager: Arc<UpdateManager>,
        open_about: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = ui_state.config_snapshot();
        theme::apply_language(crate::i18n::resolve(ui_state.app_language()));
        theme::apply_gpui_theme(ui_state.is_app_light_theme(), Some(window), cx);
        let search_input = cx.new(|cx| InputState::new(window, cx));
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    this.lookup(query, cx);
                }
            },
        );

        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(20.0)
                .max(100.0)
                .step(5.0)
                .default_value((ui_state.opacity_ratio() * 100.0).round())
        });
        let background_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(5.0)
                .default_value((ui_state.background_opacity_ratio() * 100.0).round())
        });
        let trigger_ms = cfg.dock.show_delay_ms;
        let leave_ms = cfg.dock.hide_delay_ms;
        let tray_hover_ms = cfg.tray.hover_delay_ms;
        let delay_sliders = [
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[0] as f32)
                    .step(10.0)
                    .default_value(trigger_ms.min(DELAY_SLIDER_MAX_MS[0]) as f32)
            }),
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[1] as f32)
                    .step(10.0)
                    .default_value(leave_ms.min(DELAY_SLIDER_MAX_MS[1]) as f32)
            }),
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[2] as f32)
                    .step(10.0)
                    .default_value(tray_hover_ms.min(DELAY_SLIDER_MAX_MS[2]) as f32)
            }),
        ];
        let offset_x = cfg
            .taskbar
            .offset_x
            .clamp(TASKBAR_OFFSET_X_MIN, TASKBAR_OFFSET_X_MAX);
        let taskbar_offset_slider = cx.new(|_| {
            SliderState::new()
                .min(TASKBAR_OFFSET_X_MIN as f32)
                .max(TASKBAR_OFFSET_X_MAX as f32)
                .step(8.0)
                .default_value(offset_x as f32)
        });

        let opacity_sub = cx.subscribe(&opacity_slider, |this, _, event: &SliderEvent, cx| {
            let pct = slider_event_value(event).round().clamp(20.0, 100.0);
            this.ui_state.set_opacity_ratio(pct / 100.0);
            cx.notify();
        });
        let background_sub =
            cx.subscribe(&background_slider, |this, _, event: &SliderEvent, cx| {
                let pct = slider_event_value(event).round().clamp(0.0, 100.0);
                this.ui_state.set_background_opacity_ratio(pct / 100.0);
                cx.notify();
            });
        let trigger_sub = cx.subscribe(&delay_sliders[0], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::Trigger.max_ms() as f32) as u64;
            this.ui_state.set_hover_trigger_delay_ms(ms);
            cx.notify();
        });
        let leave_sub = cx.subscribe(&delay_sliders[1], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::Leave.max_ms() as f32) as u64;
            this.ui_state.set_hover_leave_delay_ms(ms);
            cx.notify();
        });
        let tray_sub = cx.subscribe(&delay_sliders[2], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::TrayHover.max_ms() as f32) as u64;
            this.ui_state.set_tray_hover_delay_ms(ms);
            cx.notify();
        });
        let offset_sub = cx.subscribe(&taskbar_offset_slider, |this, _, event: &SliderEvent, cx| {
            let offset = slider_event_value(event)
                .round()
                .clamp(TASKBAR_OFFSET_X_MIN as f32, TASKBAR_OFFSET_X_MAX as f32)
                as i32;
            this.ui_state.set_taskbar_offset_x(offset);
            cx.notify();
        });
        let appearance_sub = cx.observe_window_appearance(window, |_this, _window, cx| {
            // 主题与标题栏统一在 render 中按当前解析后的应用主题收敛
            cx.notify();
        });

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
                    let ui_changed = view.last_ui_ver != uv;
                    if view.last_store_ver != sv
                        || ui_changed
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
            search_input,
            search_results: Vec::new(),
            search_pending: None,
            search_empty: false,
            opacity_slider,
            background_slider,
            delay_sliders,
            taskbar_offset_slider,
            page_scroll: ScrollHandle::new(),
            notes_scroll: ScrollHandle::new(),
            page_fade_from: 1.0,
            page_fade_start: None,
            last_window_title: app_identity::settings_window_title(),
            last_applied_titlebar: None,
            _subscriptions: vec![
                search_sub,
                opacity_sub,
                background_sub,
                trigger_sub,
                leave_sub,
                tray_sub,
                offset_sub,
                appearance_sub,
            ],
        }
    }

    /// 切换到「关于与更新」标签（供托盘快捷入口唤醒已打开设置窗时调用）
    pub fn show_about_section(&mut self, cx: &mut Context<Self>) {
        self.switch_section(SettingsSection::About, cx);
    }

    fn current_fade_opacity(&self) -> f32 {
        match self.page_fade_start {
            Some(start) => {
                let t = (start.elapsed().as_secs_f32() / PAGE_FADE_DURATION.as_secs_f32())
                    .clamp(0.0, 1.0);
                let eased = 1.0 - (1.0 - t).powi(3);
                self.page_fade_from + (1.0 - self.page_fade_from) * eased
            }
            None => 1.0,
        }
    }

    fn switch_section(&mut self, section: SettingsSection, cx: &mut Context<Self>) {
        if self.active_section == section {
            return;
        }
        self.page_fade_from = self.current_fade_opacity();
        self.page_fade_start = Some(Instant::now());
        self.active_section = section;
        self.page_scroll
            .set_offset(gpui::point(px(0.0), px(0.0)));
        cx.notify();
    }

    fn page_opacity(&mut self, window: &mut Window) -> f32 {
        let Some(start) = self.page_fade_start else {
            return 1.0;
        };
        let t = (start.elapsed().as_secs_f32() / PAGE_FADE_DURATION.as_secs_f32()).clamp(0.0, 1.0);
        let eased = 1.0 - (1.0 - t).powi(3);
        let opacity = self.page_fade_from + (1.0 - self.page_fade_from) * eased;
        if t >= 1.0 {
            self.page_fade_start = None;
            self.page_fade_from = 1.0;
        } else {
            window.request_animation_frame();
        }
        opacity
    }

    fn lookup(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_pending = None;
        self.search_results.clear();
        self.search_empty = false;
        cx.notify();
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let Some(runtime) = self.store.runtime.get().cloned() else {
            return;
        };
        let config = self.store.market.clone();
        self.search_pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let mut changes = config.subscribe();
            let results = runtime
                .spawn(async move {
                    let source = changes.borrow_and_update().source;
                    if !changes.borrow().enabled {
                        return vec![];
                    }
                    tokio::select! {
                        result = crate::core::market::search(&query, source) => result,
                        _ = changes.changed() => vec![],
                    }
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.search_empty = results.is_empty();
                view.search_results = results;
                cx.notify();
            });
        }));
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = app_identity::settings_window_title();
        if self.last_window_title != title {
            self.last_window_title = title.clone();
            window.set_window_title(&title);
        }
        // 应用主题与内容区底色实时同步到设置页主题与原生标题栏（单点收敛）
        let light = self.ui_state.is_app_light_theme();
        theme::apply_gpui_theme(light, Some(window), cx);
        let rgba: gpui::Rgba = cx.theme().background.into();
        let bg_rgb = ((rgba.r * 255.0).round() as u32) << 16
            | ((rgba.g * 255.0).round() as u32) << 8
            | (rgba.b * 255.0).round() as u32;
        if self.last_applied_titlebar != Some((light, bg_rgb)) {
            platform::sync_settings_window_theme(window, light, Some(bg_rgb));
            self.last_applied_titlebar = Some((light, bg_rgb));
        }
        let fade = self.page_opacity(window);
        let content = match self.active_section {
            SettingsSection::General => self.render_general(cx),
            SettingsSection::Overlay => self.render_overlay(window, cx),
            SettingsSection::Providers => self.render_providers(cx),
            SettingsSection::Taskbar => self.render_taskbar(window, cx),
            SettingsSection::Market => self.render_market(window, cx),
            SettingsSection::About => self.render_about(cx),
        };
        let sidebar = self.render_sidebar(window, cx);
        let page_scroll = self.page_scroll.clone();
        let theme_bg = cx.theme().background;
        let theme_fg = cx.theme().foreground;

        h_flex()
            .size_full()
            .bg(theme_bg)
            .text_color(theme_fg)
            .child(sidebar)
            .child(
                div()
                    .id("settings-content-scroll")
                    .flex_1()
                    .min_w(px(0.0))
                    .h_full()
                    .track_scroll(&page_scroll)
                    .overflow_y_scroll()
                    .overflow_x_hidden()
                    .vertical_scrollbar(&page_scroll)
                    .p(px(18.0))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .child(div().opacity(fade).child(content)),
                    ),
            )
    }
}
