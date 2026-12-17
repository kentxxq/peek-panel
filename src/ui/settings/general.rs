use super::*;

impl SettingsView {
    pub(super) fn render_general(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let foreground = cx.theme().foreground;
        let autostart = self.autostart_enabled;
        let autostart_available = platform::is_autostart_available();
        let overlay_on = self.ui_state.is_overlay_enabled();
        let tray_on = cfg.tray.enabled;

        let languages = [AppLanguage::Auto, AppLanguage::ZhCn, AppLanguage::En];
        let language = self.ui_state.app_language();
        let language_selected = languages.iter().position(|&item| item == language);
        let language_labels = [
            crate::tr!("settings.general.language_system").into_owned(),
            crate::tr!("settings.general.language_zh_cn").into_owned(),
            crate::tr!("settings.general.language_en").into_owned(),
        ];
        let language_group = button_group(
            "app-language",
            &language_labels,
            language_selected,
            cx,
            move |this, ix, cx| {
                let language = languages[ix];
                this.ui_state.set_app_language(language);
                theme::apply_language(crate::i18n::resolve(language));
                cx.notify();
            },
        )
        .into_any_element();

        let themes = [AppTheme::Auto, AppTheme::Light, AppTheme::Dark];
        let theme_selected = themes
            .iter()
            .position(|&item| item == self.ui_state.app_theme());
        let theme_labels = [
            crate::tr!("settings.general.theme_system").into_owned(),
            crate::tr!("settings.general.theme_light").into_owned(),
            crate::tr!("settings.general.theme_dark").into_owned(),
        ];
        let theme_group = button_group(
            "app-theme",
            &theme_labels,
            theme_selected,
            cx,
            move |this, ix, cx| {
                let theme = themes[ix];
                this.ui_state.set_app_theme(theme);
                theme::apply_gpui_theme(this.ui_state.is_app_light_theme(), None, cx);
                cx.notify();
            },
        )
        .into_any_element();

        let appearance_group = form_group(
            "group-general-appearance",
            crate::tr!("settings.general.appearance"),
            foreground,
            vec![
                field_right(crate::tr!("settings.general.language"), language_group),
                field_right(crate::tr!("settings.general.theme"), theme_group),
            ],
        );

        let startup_group = form_group(
            "group-general-startup",
            crate::tr!("settings.general.startup"),
            foreground,
            vec![field_right(
                crate::tr!("settings.general.autostart"),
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
            crate::tr!("settings.general.display"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.general.overlay_enabled"),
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
                    crate::tr!("settings.general.tray_hover"),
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

        section_page(
            crate::tr!("settings.general.page"),
            vec![appearance_group, startup_group, display_group],
        )
    }
}
