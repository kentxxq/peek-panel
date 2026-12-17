use super::*;

impl SettingsView {
    pub(super) fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let foreground = cx.theme().foreground;
        let autostart = self.autostart_enabled;
        let autostart_available = platform::is_autostart_available();
        let overlay_on = self.ui_state.is_overlay_enabled();
        let tray_on = cfg.tray.enabled;

        let startup_group = form_group(
            "group-general-startup",
            "启动",
            foreground,
            vec![field_right(
                "开机自启",
                switch_control(
                    "toggle-autostart",
                    autostart,
                    !autostart_available,
                    cx.listener(|this, _, _, cx| {
                        let next = !this.autostart_enabled;
                        platform::set_autostart_enabled(next);
                        this.autostart_enabled = platform::is_autostart_enabled();
                        cx.notify();
                    }),
                )
                .into_any_element(),
            )],
        );

        let display_group = form_group(
            "group-general-display",
            "显示",
            foreground,
            vec![
                field_right(
                    "桌面悬浮展板",
                    switch_control(
                        "toggle-overlay-enabled",
                        overlay_on,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            let next = !this.ui_state.is_overlay_enabled();
                            this.ui_state.set_overlay_enabled(next);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(
                    "托盘悬停卡片",
                    switch_control(
                        "toggle-tray-hover",
                        tray_on,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.ui_state.set_tray_enabled(!tray_on);
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
                ),
            ],
        );

        section_page("常规", vec![startup_group, display_group])
    }
}
