use std::pin::pin;
use std::sync::Arc;

use gpui::{AsyncApp, Context, IntoElement, Render, WeakEntity, Window, div, prelude::*, px, rgb, rgba};

use crate::core::app_identity;
use crate::core::scheduler::SnapshotStore;
use crate::platform::{self, UiRuntimeState};
use crate::ui::theme;

/// 系统托盘图标悬停卡片（参考 Argus 实时读数卡片）
pub struct TrayCardView {
    store: Arc<SnapshotStore>,
    ui_state: Arc<UiRuntimeState>,
    last_store_ver: u64,
    last_ui_ver: u64,
}

impl TrayCardView {
    pub fn new(
        store: Arc<SnapshotStore>,
        ui_state: Arc<UiRuntimeState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let store_watch = Arc::clone(&store);
        let ui_watch = Arc::clone(&ui_state);
        let notify = ui_state.ui_notify();

        // 事件驱动即时唤醒，消除固定定时器轮询延迟
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                let mut notified = pin!(notify.notified());
                let _ = notified.as_mut().enable();

                if ui_watch.is_quit_requested() {
                    break;
                }

                let sv = store_watch.version();
                let uv = ui_watch.ui_version();
                let mut changed = false;
                let keep = this.update(cx, |view, cx| {
                    if view.last_store_ver != sv || view.last_ui_ver != uv {
                        view.last_store_ver = sv;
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

        let last_store_ver = store.version();
        let last_ui_ver = ui_state.ui_version();
        Self {
            store,
            ui_state,
            last_store_ver,
            last_ui_ver,
        }
    }
}

impl Render for TrayCardView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let snapshots = self.store.list();
        let layout_sig = platform::snapshots_layout_signature(&snapshots);
        let metric_mode = self.ui_state.primary_metric();
        let peak = theme::peak_from_snapshots(&snapshots, metric_mode);
        let palette = theme::ThemePalette::for_light_surface(self.ui_state.is_app_light_theme());
        let ui_for_settings = Arc::clone(&self.ui_state);
        let settings_btn = theme::settings_icon_button(
            "tray-card-settings-btn",
            palette,
            true,
            move |_, _, _| {
                ui_for_settings.request_open_settings();
                ui_for_settings.request_hide_tray_card();
            },
        );

        let mut content = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .w_full()
            .p(px(10.0))
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(rgb(palette.text.text_primary))
                                    .child("Peek Panel"),
                            )
                            .when(app_identity::IS_DEV, |el| {
                                el.child(theme::dev_badge(&palette.text))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(palette.text.usage_color(peak))
                                    .whitespace_nowrap()
                                    .when(!snapshots.is_empty(), |el| {
                                        el.child(crate::tr!(
                                            "common.peak",
                                            value = format!("{peak:.0}")
                                        )
                                        .into_owned())
                                    }),
                            )
                            .child(settings_btn),
                    ),
            );

        for snap in &snapshots {
            content = content.child(theme::detailed_provider_card(snap, palette, 1.0));
        }

        content = content.children(super::market::MarketCard::list(
            &self.store, palette, false, 1.,
            self.ui_state.is_tray_card_visible() && !self.ui_state.is_quit_requested()
                && self.ui_state.animation_style() != crate::core::config::AnimationStyle::None,
            super::market::ChartPointer::Tray, window, cx));

        if let Some(footer) = theme::updated_at_footer(&snapshots, palette) {
            content = content.child(footer);
        }

        let ui_for_measure = Arc::clone(&self.ui_state);
        div()
            .flex()
            .flex_col()
            .size_full()

            .rounded(px(10.0))
            .bg(rgba(palette.panel_bg))
            .border_1()
            .border_color(rgba(palette.border_subtle))
            .on_children_prepainted(move |bounds, _window, _app| {
                if let Some(child_bounds) = bounds.first() {
                    // 内容区自然高度 + 外层上下 border_1（2px）
                    let total_h = (f32::from(child_bounds.size.height) + 2.0).ceil() as i32;
                    ui_for_measure.set_measured_tray_card_height(layout_sig, total_h);
                }
            })
            .id("tray-scroll").overflow_y_scroll().overflow_x_hidden()
            .child(content)
    }
}
