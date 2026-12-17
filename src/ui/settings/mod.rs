use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, App, AsyncApp, Context, ElementId, Entity, IntoElement, Render, ScrollHandle,
    SharedString, Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Sizable, Selectable, StyledExt,
    button::{Button, ButtonGroup, ButtonVariants},
    group_box::GroupBoxVariant,
    h_flex,
    input::{Input, InputEvent, InputState},
    progress::Progress,
    scroll::ScrollableElement,
    separator::Separator,
    setting::{
        SettingField, SettingGroup, SettingItem, SettingPage, SettingSection, Settings,
        SettingsState, SelectIndex,
    },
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
use crate::core::updater::{self, UpdateErrorCode, UpdateManager, UpdatePhase};
use crate::platform::{self, UiRuntimeState};
use crate::ui::theme;

const POLL_PRESETS: &[u64] = &[30, 60, 120, 180, 300, 600];
const DELAY_SLIDER_MAX_MS: [u64; 3] = [300, 500, 300];

mod about;
mod components;
mod general;
mod market;
mod overlay;
mod taskbar;
mod tokens;
use components::*;

/// Windows 下多一个任务栏页，关于页下标后移一位
#[cfg(target_os = "windows")]
const fn about_page_ix() -> usize {
    5
}

#[cfg(not(target_os = "windows"))]
const fn about_page_ix() -> usize {
    4
}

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
    settings_state: Entity<SettingsState>,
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
    notes_scroll: ScrollHandle,
    /// 托盘直达「关于与更新」后，下一帧渲染时清空可能残留的侧栏搜索词
    pending_clear_settings_search: bool,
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
        let settings_state = cx.new(|cx| SettingsState::new(window, cx));
        if open_about {
            settings_state.update(cx, |state, cx| {
                state.set_selected_index(
                    SelectIndex {
                        page_ix: about_page_ix(),
                        group_ix: None,
                    },
                    cx,
                );
            });
        }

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
            settings_state,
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
            notes_scroll: ScrollHandle::new(),
            pending_clear_settings_search: false,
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
        self.settings_state.update(cx, |state, cx| {
            state.set_selected_index(
                SelectIndex {
                    page_ix: about_page_ix(),
                    group_ix: None,
                },
                cx,
            );
        });
        self.pending_clear_settings_search = true;
        cx.notify();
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
        // 托盘直达关于页时清除残留搜索词，避免目标页被搜索过滤隐藏
        if self.pending_clear_settings_search {
            self.pending_clear_settings_search = false;
            let has_query = !self.settings_state.read(cx).query(cx).is_empty();
            if has_query {
                self.settings_state
                    .update(cx, |state, cx| state.set_query("", window, cx));
            }
        }

        let general_page = self.general_page(cx);
        let overlay_page = self.overlay_page(window, cx);
        #[cfg(target_os = "windows")]
        let taskbar_page = self.taskbar_page(window, cx);
        let providers_page = self.providers_page(cx);
        let market_page = self.market_page(window, cx);
        let about_page = self.about_page(cx);

        let mut general_section = SettingSection::new(crate::tr!("settings.section.general").into_owned())
            .page(general_page)
            .page(overlay_page);
        #[cfg(target_os = "windows")]
        {
            general_section = general_section.page(taskbar_page);
        }
        let data_section = SettingSection::new(crate::tr!("settings.section.data").into_owned())
            .pages([providers_page, market_page]);
        let system_section = SettingSection::new(crate::tr!("settings.section.system").into_owned())
            .page(about_page);

        Settings::new("peek-panel-settings")
            .state(&self.settings_state)
            .searchable(true)
            .sidebar_width(px(220.0))
            .with_group_variant(GroupBoxVariant::Fill)
            .section(general_section)
            .section(data_section)
            .section(system_section)
    }
}
