use super::*;

impl SettingsView {
    pub(super) fn overlay_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.ui_state.config_snapshot();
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

        let opacity_label = crate::tr!("settings.overlay.opacity").into_owned();
        let opacity_item = SettingItem::new(
            opacity_label.clone(),
            SettingField::render({
                let slider = self.opacity_slider.clone();
                let value_text = format!("{opacity_pct}%");
                move |_, _, _| slider_control(&slider, opacity_label.clone(), value_text.clone(), 210.0)
            }),
        );
        let bg_opacity_label = crate::tr!("settings.overlay.background_opacity").into_owned();
        let bg_opacity_item = SettingItem::new(
            bg_opacity_label.clone(),
            SettingField::render({
                let slider = self.background_slider.clone();
                let value_text = format!("{bg_opacity_pct}%");
                move |_, _, _| {
                    slider_control(&slider, bg_opacity_label.clone(), value_text.clone(), 210.0)
                }
            }),
        );

        let show_header_ui = Arc::clone(&self.ui_state);
        let show_header_weak = cx.weak_entity();
        let show_header_item = SettingItem::new(
            crate::tr!("settings.overlay.show_header").into_owned(),
            SettingField::switch(
                move |_| show_header,
                move |checked, cx| {
                    let result = show_header_ui.set_show_header(checked);
                    let _ = show_header_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );
        let text_only_ui = Arc::clone(&self.ui_state);
        let text_only_weak = cx.weak_entity();
        let text_only_item = SettingItem::new(
            crate::tr!("settings.overlay.text_only").into_owned(),
            SettingField::switch(
                move |_| text_only,
                move |checked, cx| {
                    let result = text_only_ui.set_text_only(checked);
                    let _ = text_only_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let appearance_group =
            SettingGroup::new().items([opacity_item, bg_opacity_item, show_header_item, text_only_item]);

        let click_through_ui = Arc::clone(&self.ui_state);
        let click_through_weak = cx.weak_entity();
        let click_through_item = SettingItem::new(
            crate::tr!("settings.overlay.click_through").into_owned(),
            SettingField::switch(
                move |_| click_through,
                move |checked, cx| {
                    let result = click_through_ui.set_click_through(checked);
                    let _ = click_through_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let modifier_labels = vec![
            DragModifier::Alt.label().to_string(),
            DragModifier::Ctrl.label().to_string(),
            DragModifier::Shift.label().to_string(),
            DragModifier::CtrlAlt.label().to_string(),
        ];
        let modifier_selected = Some(match modifier {
            DragModifier::Alt => 0,
            DragModifier::Ctrl => 1,
            DragModifier::Shift => 2,
            DragModifier::CtrlAlt => 3,
        });
        let modifier_title = crate::tr!("settings.overlay.drag_modifier").into_owned();
        let modifier_ui = Arc::clone(&self.ui_state);
        let modifier_weak = cx.weak_entity();
        let modifier_item = SettingItem::new(
            modifier_title.clone(),
            SettingField::render({
                let group_label = modifier_title.clone();
                let ui_state = Arc::clone(&modifier_ui);
                let weak = modifier_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "drag-mod",
                        group_label.clone(),
                        &modifier_labels,
                        modifier_selected,
                        move |ix, cx| {
                            let modifier = match ix {
                                0 => DragModifier::Alt,
                                1 => DragModifier::Ctrl,
                                2 => DragModifier::Shift,
                                _ => DragModifier::CtrlAlt,
                            };
                            ui_state.set_drag_modifier(modifier);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let dock_ui = Arc::clone(&self.ui_state);
        let dock_weak = cx.weak_entity();
        let dock_item = SettingItem::new(
            crate::tr!("settings.overlay.dock_enabled").into_owned(),
            SettingField::switch(
                move |_| dock_enabled,
                move |checked, cx| {
                    let result = dock_ui.set_dock_enabled(checked);
                    let _ = dock_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let interaction_group =
            SettingGroup::new().items([click_through_item, modifier_item, dock_item]);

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
        let speed_labels = vec![
            crate::tr!("settings.overlay.speed_standard").into_owned(),
            crate::tr!("settings.overlay.speed_fast").into_owned(),
            crate::tr!("settings.overlay.speed_turbo").into_owned(),
        ];
        let speed_title = crate::tr!("settings.overlay.speed_preset").into_owned();
        let speed_ui = Arc::clone(&self.ui_state);
        let speed_weak = cx.weak_entity();
        let speed_item = SettingItem::new(
            speed_title.clone(),
            SettingField::render({
                let group_label = speed_title.clone();
                let ui_state = Arc::clone(&speed_ui);
                let weak = speed_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(option_button_group(
                            "speed-preset",
                            group_label.clone(),
                            &speed_labels,
                            speed_selected,
                            move |ix, cx| {
                                let (trigger, leave, tray) = match ix {
                                    0 => (90, 260, 120),
                                    1 => (40, 150, 50),
                                    _ => (0, 0, 0),
                                };
                                ui_state.apply_speed_preset(trigger, leave, tray);
                                let _ = weak.update(cx, |_view, cx| cx.notify());
                            },
                        ))
                        .when(is_custom, |el| {
                            el.child(
                                Tag::secondary()
                                    .xsmall()
                                    .child(crate::tr!("common.custom").into_owned()),
                            )
                        })
                        .into_any_element()
                }
            }),
        );

        let anim_labels = vec![
            crate::tr!("settings.overlay.anim_smooth").into_owned(),
            crate::tr!("settings.overlay.anim_snappy").into_owned(),
            crate::tr!("settings.overlay.anim_off").into_owned(),
        ];
        let anim_selected = Some(match anim_style {
            AnimationStyle::Smooth => 0,
            AnimationStyle::Snappy => 1,
            AnimationStyle::None => 2,
        });
        let anim_title = crate::tr!("settings.overlay.animation_effect").into_owned();
        let anim_ui = Arc::clone(&self.ui_state);
        let anim_weak = cx.weak_entity();
        let anim_item = SettingItem::new(
            anim_title.clone(),
            SettingField::render({
                let group_label = anim_title.clone();
                let ui_state = Arc::clone(&anim_ui);
                let weak = anim_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "anim-style",
                        group_label.clone(),
                        &anim_labels,
                        anim_selected,
                        move |ix, cx| {
                            let style = match ix {
                                0 => AnimationStyle::Smooth,
                                1 => AnimationStyle::Snappy,
                                _ => AnimationStyle::None,
                            };
                            ui_state.set_animation_style(style);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let trigger_label = crate::tr!("settings.overlay.show_delay").into_owned();
        let trigger_item = SettingItem::new(
            trigger_label.clone(),
            SettingField::render({
                let slider = self.delay_sliders[DelaySliderKind::Trigger.index()].clone();
                let value_text = format!("{trigger_ms}ms");
                move |_, _, _| {
                    slider_control(&slider, trigger_label.clone(), value_text.clone(), 210.0)
                }
            }),
        );
        let leave_label = crate::tr!("settings.overlay.hide_delay").into_owned();
        let leave_item = SettingItem::new(
            leave_label.clone(),
            SettingField::render({
                let slider = self.delay_sliders[DelaySliderKind::Leave.index()].clone();
                let value_text = format!("{leave_ms}ms");
                move |_, _, _| {
                    slider_control(&slider, leave_label.clone(), value_text.clone(), 210.0)
                }
            }),
        );
        let tray_label = crate::tr!("settings.overlay.tray_hover_delay").into_owned();
        let tray_item = SettingItem::new(
            tray_label.clone(),
            SettingField::render({
                let slider = self.delay_sliders[DelaySliderKind::TrayHover.index()].clone();
                let value_text = format!("{tray_hover_ms}ms");
                move |_, _, _| {
                    slider_control(&slider, tray_label.clone(), value_text.clone(), 210.0)
                }
            }),
        );

        let delay_group = SettingGroup::new().items([
            speed_item,
            anim_item,
            trigger_item,
            leave_item,
            tray_item,
        ]);

        SettingPage::new(crate::tr!("settings.nav.overlay").into_owned())
            .icon(Icon::new(IconName::LayoutDashboard).with_size(px(16.0)))
            .resettable(false)
            .groups([appearance_group, interaction_group, delay_group])
    }
}
