use super::*;

impl SettingsView {
    pub(super) fn render_overlay(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let foreground = cx.theme().foreground;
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

        sync_slider(&self.opacity_slider, opacity_pct as f32, window, cx);
        sync_slider(&self.background_slider, bg_opacity_pct as f32, window, cx);
        sync_slider(
            &self.delay_sliders[DelaySliderKind::Trigger.index()],
            trigger_ms.min(DelaySliderKind::Trigger.max_ms()) as f32,
            window,
            cx,
        );
        sync_slider(
            &self.delay_sliders[DelaySliderKind::Leave.index()],
            leave_ms.min(DelaySliderKind::Leave.max_ms()) as f32,
            window,
            cx,
        );
        sync_slider(
            &self.delay_sliders[DelaySliderKind::TrayHover.index()],
            tray_hover_ms.min(DelaySliderKind::TrayHover.max_ms()) as f32,
            window,
            cx,
        );

        let opacity_selected = OPACITY_PRESETS
            .iter()
            .position(|&pct| (opacity_pct - pct).abs() <= 2);
        let opacity_presets = button_group(
            "opacity-preset",
            &["55%", "70%", "85%", "100%"],
            opacity_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state
                    .set_opacity_ratio(OPACITY_PRESETS[ix] as f32 / 100.0);
                cx.notify();
            },
        )
        .into_any_element();
        let opacity_control = v_flex()
            .items_end()
            .gap(px(6.0))
            .child(opacity_presets)
            .child(slider_control(
                &self.opacity_slider,
                "整体透明度",
                format!("{opacity_pct}%"),
                200.0,
            ))
            .into_any_element();

        let bg_opacity_selected = BG_OPACITY_PRESETS
            .iter()
            .position(|&pct| (bg_opacity_pct - pct).abs() <= 2);
        let bg_opacity_presets = button_group(
            "bg-opacity-preset",
            &["0%", "35%", "70%", "100%"],
            bg_opacity_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state
                    .set_background_opacity_ratio(BG_OPACITY_PRESETS[ix] as f32 / 100.0);
                cx.notify();
            },
        )
        .into_any_element();
        let bg_opacity_control = v_flex()
            .items_end()
            .gap(px(6.0))
            .child(bg_opacity_presets)
            .child(slider_control(
                &self.background_slider,
                "背景透明度",
                format!("{bg_opacity_pct}%"),
                200.0,
            ))
            .into_any_element();

        let themes = [
            OverlayTextTheme::Auto,
            OverlayTextTheme::Light,
            OverlayTextTheme::Dark,
        ];
        let theme_selected = themes.iter().position(|&theme| theme == text_theme);
        let text_theme_group = button_group(
            "text-theme",
            &["自动", "浅色", "深色"],
            theme_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state.set_text_theme(themes[ix]);
                cx.notify();
            },
        )
        .into_any_element();

        let modifiers = [
            DragModifier::Alt,
            DragModifier::Ctrl,
            DragModifier::Shift,
            DragModifier::CtrlAlt,
        ];
        let modifier_selected = modifiers.iter().position(|&item| item == modifier);
        let modifier_group = button_group(
            "drag-mod",
            &["Alt", "Ctrl", "Shift", "Ctrl+Alt"],
            modifier_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state.set_drag_modifier(modifiers[ix]);
                cx.notify();
            },
        )
        .into_any_element();

        let appearance_group = form_group(
            "group-overlay-appearance",
            "外观",
            foreground,
            vec![
                field_right("整体透明度", opacity_control),
                field_right("背景透明度", bg_opacity_control),
                field_right(
                    "显示标题栏",
                    switch_control(
                        "toggle-show-header",
                        show_header,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.show_header();
                            this.ui_state.set_show_header(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(
                    "纯文字模式",
                    switch_control(
                        "toggle-text-only",
                        text_only,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.is_text_only();
                            this.ui_state.set_text_only(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right("文字配色", text_theme_group),
            ],
        );

        let interaction_group = form_group(
            "group-overlay-interaction",
            "交互",
            foreground,
            vec![
                field_right(
                    "点击穿透",
                    switch_control(
                        "toggle-click-through",
                        click_through,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.is_click_through();
                            this.ui_state.set_click_through(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right("拖拽解锁键", modifier_group),
                field_right(
                    "靠边自动隐藏",
                    switch_control(
                        "toggle-dock-enabled",
                        dock_enabled,
                        false,
                        cx.listener(|this, _, _, cx| {
                            let next = !this.ui_state.is_dock_enabled();
                            this.ui_state.set_dock_enabled(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
            ],
        );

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
        let speed_selected = if is_standard {
            Some(0)
        } else if is_fast {
            Some(1)
        } else if is_turbo {
            Some(2)
        } else {
            None
        };
        let speed_group = button_group(
            "speed-preset",
            &["标准", "快速", "极速"],
            speed_selected,
            cx,
            move |this, ix, cx| {
                let (trigger, leave, tray) = match ix {
                    0 => (90, 260, 120),
                    1 => (40, 150, 50),
                    _ => (0, 0, 0),
                };
                this.ui_state.apply_speed_preset(trigger, leave, tray);
                cx.notify();
            },
        );
        let mut speed_control = h_flex().items_center().gap(px(8.0)).child(speed_group);
        if is_custom {
            speed_control = speed_control.child(Tag::secondary().xsmall().child("自定义"));
        }

        let anim_styles = [
            AnimationStyle::Smooth,
            AnimationStyle::Snappy,
            AnimationStyle::None,
        ];
        let anim_selected = anim_styles.iter().position(|&style| style == anim_style);
        let anim_group = button_group(
            "anim-style",
            &["顺滑", "疾速", "关闭"],
            anim_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state.set_animation_style(anim_styles[ix]);
                cx.notify();
            },
        )
        .into_any_element();

        let trigger_slider = slider_control(
            &self.delay_sliders[DelaySliderKind::Trigger.index()],
            "贴边滑出延迟",
            format!("{trigger_ms}ms"),
            210.0,
        );
        let leave_slider = slider_control(
            &self.delay_sliders[DelaySliderKind::Leave.index()],
            "移出收起延迟",
            format!("{leave_ms}ms"),
            210.0,
        );
        let tray_delay_slider = slider_control(
            &self.delay_sliders[DelaySliderKind::TrayHover.index()],
            "托盘弹窗延迟",
            format!("{tray_hover_ms}ms"),
            210.0,
        );

        let delay_group = form_group(
            "group-overlay-delay",
            "贴边动画与延迟",
            foreground,
            vec![
                field_right("响应速度预设", speed_control.into_any_element()),
                field_right("动画效果", anim_group),
                field_right("贴边滑出延迟", trigger_slider),
                field_right("移出收起延迟", leave_slider),
                field_right("托盘弹窗延迟", tray_delay_slider),
            ],
        );

        section_page(
            "展板与贴边",
            vec![appearance_group, interaction_group, delay_group],
        )
    }
}
