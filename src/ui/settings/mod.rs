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
    AnimationStyle, DragModifier, OverlayTextTheme, ProviderConfig, TASKBAR_OFFSET_X_MAX,
    TASKBAR_OFFSET_X_MIN, TaskbarBoundsMode,
};
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::core::scheduler::SnapshotStore;
use crate::core::updater::{
    self, CURRENT_VERSION, UpdateErrorCode, UpdateManager, UpdatePhase,
};
use crate::platform::{self, UiRuntimeState};
use crate::ui::theme;

const BG_WINDOW: u32 = 0x0F121B;
const BG_SIDEBAR: u32 = 0x141824;
const BG_CONTROL: u32 = 0x2329_3DFF;
const BG_CONTROL_HOVER: u32 = 0x2F37_52FF;
const BG_ACCENT_SOFT: u32 = 0x60A5_FA26;
const TEXT_ON_ACCENT: u32 = 0x0B1020;

const POLL_PRESETS: &[u64] = &[30, 60, 120, 180, 300, 600];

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
    search: market::Search,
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
            search: market::Search::new(cx),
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

}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match self.active_section {
            SettingsSection::General => self.render_general(cx),
            SettingsSection::Overlay => self.render_overlay(cx),
            SettingsSection::Providers => self.render_providers(cx),
            SettingsSection::Taskbar => self.render_taskbar(cx),
            SettingsSection::Market => self.render_market(cx),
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

