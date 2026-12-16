use super::*;

impl SettingsView {
    pub(super) fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let autostart = self.autostart_enabled;
        let overlay_on = self.ui_state.is_overlay_enabled();
        let tray_on = cfg.tray.enabled;
        let autostart_control = if platform::is_autostart_available() {
            toggle_switch(
                "toggle-autostart",
                autostart,
                cx.listener(|this, _, _, cx| {
                    let next = !this.autostart_enabled;
                    platform::set_autostart_enabled(next);
                    this.autostart_enabled = platform::is_autostart_enabled();
                    cx.notify();
                }),
            )
        } else {
            disabled_toggle_switch(autostart)
        };

        let card = section_card()
            .child(setting_row("开机自启", autostart_control))
            .child(row_divider())
            .child(setting_row(
                "桌面悬浮展板",
                toggle_switch(
                    "toggle-overlay-enabled",
                    overlay_on,
                    cx.listener(move |this, _, _, cx| {
                        let next = !this.ui_state.is_overlay_enabled();
                        this.ui_state.set_overlay_enabled(next);
                        cx.notify();
                    }),
                ),
            ))
            .child(row_divider())
            .child(setting_row(
                "托盘悬停卡片",
                toggle_switch(
                    "toggle-tray-hover",
                    tray_on,
                    cx.listener(move |this, _, _, cx| {
                        this.ui_state.set_tray_enabled(!tray_on);
                        cx.notify();
                    }),
                ),
            ));

        section_page("常规", vec![card.into_any_element()])
    }

}
