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

        let opacity_control = slider_control(
            &self.opacity_slider,
            crate::tr!("settings.overlay.opacity").into_owned(),
            format!("{opacity_pct}%"),
            210.0,
        );
        let bg_opacity_control = slider_control(
            &self.background_slider,
            crate::tr!("settings.overlay.background_opacity").into_owned(),
            format!("{bg_opacity_pct}%"),
            210.0,
        );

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
            crate::tr!("settings.overlay.appearance"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.overlay.opacity"),
                    opacity_control,
                ),
                field_right(
                    crate::tr!("settings.overlay.background_opacity"),
                    bg_opacity_control,
                ),
                field_right(
                    crate::tr!("settings.overlay.show_header"),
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
                    crate::tr!("settings.overlay.text_only"),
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
            ],
        );

        let interaction_group = form_group(
            "group-overlay-interaction",
            crate::tr!("settings.overlay.interaction"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.overlay.click_through"),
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
                field_right(
                    crate::tr!("settings.overlay.drag_modifier"),
                    modifier_group,
                ),
                field_right(
                    crate::tr!("settings.overlay.dock_enabled"),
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
        let speed_labels = [
            crate::tr!("settings.overlay.speed_standard").into_owned(),
            crate::tr!("settings.overlay.speed_fast").into_owned(),
            crate::tr!("settings.overlay.speed_turbo").into_owned(),
        ];
        let speed_group = button_group(
            "speed-preset",
            &speed_labels,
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
            speed_control = speed_control
                .child(Tag::secondary().xsmall().child(crate::tr!("common.custom").into_owned()));
        }

        let anim_styles = [
            AnimationStyle::Smooth,
            AnimationStyle::Snappy,
            AnimationStyle::None,
        ];
        let anim_selected = anim_styles.iter().position(|&style| style == anim_style);
        let anim_labels = [
            crate::tr!("settings.overlay.anim_smooth").into_owned(),
            crate::tr!("settings.overlay.anim_snappy").into_owned(),
            crate::tr!("settings.overlay.anim_off").into_owned(),
        ];
        let anim_group = button_group(
            "anim-style",
            &anim_labels,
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
            crate::tr!("settings.overlay.show_delay").into_owned(),
            format!("{trigger_ms}ms"),
            210.0,
        );
        let leave_slider = slider_control(
            &self.delay_sliders[DelaySliderKind::Leave.index()],
            crate::tr!("settings.overlay.hide_delay").into_owned(),
            format!("{leave_ms}ms"),
            210.0,
        );
        let tray_delay_slider = slider_control(
            &self.delay_sliders[DelaySliderKind::TrayHover.index()],
            crate::tr!("settings.overlay.tray_hover_delay").into_owned(),
            format!("{tray_hover_ms}ms"),
            210.0,
        );

        let delay_group = form_group(
            "group-overlay-delay",
            crate::tr!("settings.overlay.animation_delay"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.overlay.speed_preset"),
                    speed_control.into_any_element(),
                ),
                field_right(
                    crate::tr!("settings.overlay.animation_effect"),
                    anim_group,
                ),
                field_right(
                    crate::tr!("settings.overlay.show_delay"),
                    trigger_slider,
                ),
                field_right(
                    crate::tr!("settings.overlay.hide_delay"),
                    leave_slider,
                ),
                field_right(
                    crate::tr!("settings.overlay.tray_hover_delay"),
                    tray_delay_slider,
                ),
            ],
        );

        section_page(
            crate::tr!("settings.overlay.page"),
            vec![appearance_group, interaction_group, delay_group],
        )
    }
}
