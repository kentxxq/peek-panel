use super::*;

impl SettingsView {
    pub(super) fn general_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let autostart = self.autostart_enabled;
        let autostart_available = platform::is_autostart_available();

        let language_selected = match self.ui_state.app_language() {
            AppLanguage::Auto => 0,
            AppLanguage::ZhCn => 1,
            AppLanguage::En => 2,
        };
        let language_labels = vec![
            crate::tr!("settings.general.language_system").into_owned(),
            crate::tr!("settings.general.language_zh_cn").into_owned(),
            crate::tr!("settings.general.language_en").into_owned(),
        ];
        let language_title = crate::tr!("settings.general.language").into_owned();
        let language_ui = Arc::clone(&self.ui_state);
        let language_weak = cx.weak_entity();
        let language_item = SettingItem::new(
            language_title.clone(),
            SettingField::render({
                let title = language_title.clone();
                let ui_state = Arc::clone(&language_ui);
                let weak = language_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "app-language",
                        title.clone(),
                        &language_labels,
                        Some(language_selected),
                        move |ix, cx| {
                            let language = match ix {
                                1 => AppLanguage::ZhCn,
                                2 => AppLanguage::En,
                                _ => AppLanguage::Auto,
                            };
                            // 先切换语言资源再递增状态版本，确保托盘等后台刷新读取到新文案
                            theme::apply_language(crate::i18n::resolve(language));
                            ui_state.set_app_language(language);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let theme_selected = match self.ui_state.app_theme() {
            AppTheme::Auto => 0,
            AppTheme::Light => 1,
            AppTheme::Dark => 2,
        };
        let theme_labels = vec![
            crate::tr!("settings.general.theme_system").into_owned(),
            crate::tr!("settings.general.theme_light").into_owned(),
            crate::tr!("settings.general.theme_dark").into_owned(),
        ];
        let theme_title = crate::tr!("settings.general.theme").into_owned();
        let theme_ui = Arc::clone(&self.ui_state);
        let theme_weak = cx.weak_entity();
        let theme_item = SettingItem::new(
            theme_title.clone(),
            SettingField::render({
                let title = theme_title.clone();
                let ui_state = Arc::clone(&theme_ui);
                let weak = theme_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "app-theme",
                        title.clone(),
                        &theme_labels,
                        Some(theme_selected),
                        move |ix, cx| {
                            let theme = match ix {
                                1 => AppTheme::Light,
                                2 => AppTheme::Dark,
                                _ => AppTheme::Auto,
                            };
                            ui_state.set_app_theme(theme);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let autostart_weak = cx.weak_entity();
        let autostart_item = SettingItem::new(
            crate::tr!("settings.general.autostart").into_owned(),
            SettingField::switch(
                move |_| autostart,
                move |checked, cx| {
                    let result = platform::set_autostart_enabled(checked);
                    let _ = autostart_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_operation_error(
                                crate::tr!(
                                    "notify.settings.autostart_failed",
                                    error = error
                                )
                                .into_owned(),
                            );
                        }
                        view.autostart_enabled = platform::is_autostart_enabled();
                        cx.notify();
                    });
                },
            ),
        )
        .disabled(!autostart_available);

        let overlay_on = self.ui_state.is_overlay_enabled();
        let overlay_ui = Arc::clone(&self.ui_state);
        let overlay_weak = cx.weak_entity();
        let overlay_item = SettingItem::new(
            crate::tr!("settings.general.overlay_enabled").into_owned(),
            SettingField::switch(
                move |_| overlay_on,
                move |checked, cx| {
                    let result = overlay_ui.set_overlay_enabled(checked);
                    let _ = overlay_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        let tray_on = self.ui_state.config_snapshot().tray.enabled;
        let tray_ui = Arc::clone(&self.ui_state);
        let tray_weak = cx.weak_entity();
        let tray_item = SettingItem::new(
            crate::tr!("settings.general.tray_hover").into_owned(),
            SettingField::switch(
                move |_| tray_on,
                move |checked, cx| {
                    let result = tray_ui.set_tray_enabled(checked);
                    let _ = tray_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        // 短页面使用无标题分组保持侧栏一级直达
        SettingPage::new(crate::tr!("settings.nav.general").into_owned())
            .icon(Icon::new(IconName::Settings2).with_size(px(16.0)))
            .resettable(false)
            .group(SettingGroup::new().items([language_item, theme_item]))
            .group(SettingGroup::new().item(autostart_item))
            .group(SettingGroup::new().items([overlay_item, tray_item]))
    }
}
