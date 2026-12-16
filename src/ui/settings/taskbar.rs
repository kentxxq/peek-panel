use super::*;

impl SettingsView {
    pub(super) fn render_taskbar(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let taskbar_on = self.ui_state.is_taskbar_enabled();
        let avoid_overlap = self.ui_state.is_taskbar_avoid_overlap();
        let max_items = cfg.taskbar.max_items.clamp(1, 5);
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
            .child(setting_row("任务栏边界探测", mode_group.into_any_element()))
            .child(row_divider())
            .child(setting_row("任务栏水平偏移", offset_control));

        section_page("Windows 任务栏", vec![card.into_any_element()])
    }

}
