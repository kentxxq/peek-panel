use super::*;

impl SettingsView {
    pub(super) fn apply_slider_x(&mut self, kind: DelaySliderKind, cursor_x: Pixels, cx: &mut Context<Self>) {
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

    pub(super) fn render_delay_slider(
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

    pub(super) fn render_overlay(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let opacity_pct = (self.ui_state.opacity_ratio() * 100.0).round() as i32;
        let bg_opacity_pct = (self.ui_state.background_opacity_ratio() * 100.0).round() as i32;
        let show_header = self.ui_state.show_header();
        let text_only = self.ui_state.is_text_only();
        let text_theme = self.ui_state.text_theme();
        let click_through = self.ui_state.is_click_through();
        let modifier = cfg.overlay.drag_modifier;
        let dock_enabled = self.ui_state.is_dock_enabled();
        let anim_style = self.ui_state.animation_style();

        let trigger_ms = cfg.dock.show_delay_ms;
        let leave_ms = cfg.dock.hide_delay_ms;
        let tray_hover_ms = cfg.tray.hover_delay_ms;
        let tray_leave_ms = cfg.tray.hide_delay_ms;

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

        // 响应速度预设（仅联动有效响应延迟，与动画效果解耦）
        let is_standard = trigger_ms == 90
            && leave_ms == 260
            && tray_hover_ms == 120
            && tray_leave_ms == 260;
        let is_fast = trigger_ms == 40
            && leave_ms == 150
            && tray_hover_ms == 50
            && tray_leave_ms == 150;
        let is_turbo = trigger_ms == 0
            && leave_ms == 0
            && tray_hover_ms == 0
            && tray_leave_ms == 0;
        let is_custom = !is_standard && !is_fast && !is_turbo;

        let speed_presets = [
            ("标准", is_standard, 90_u64, 260_u64, 120_u64, 0_usize),
            ("快速", is_fast, 40, 150, 50, 1),
            ("极速", is_turbo, 0, 0, 0, 2),
        ];
        let mut speed_group = div().flex().items_center().gap(px(4.0));
        for (label, selected, t_ms, leave_ms, tr_ms, idx) in speed_presets {
            speed_group = speed_group.child(segment_button(
                ElementId::named_usize("speed-preset", idx),
                label.to_string(),
                selected,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.apply_speed_preset(t_ms, leave_ms, tr_ms);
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
            ));

        let speed_card = section_card()
            .child(setting_row("响应速度预设", speed_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("动画效果", anim_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("贴边滑出延迟", trigger_slider))
            .child(row_divider())
            .child(setting_row("移出收起延迟", leave_slider))
            .child(row_divider())
            .child(setting_row("托盘弹窗延迟", tray_delay_slider));

        section_page(
            "展板与贴边",
            vec![base_card.into_any_element(), speed_card.into_any_element()],
        )
    }

}
