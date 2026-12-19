use super::*;
use crate::core::config::{BOSS_HOTKEY_PRESETS, BossKeyConfig};
use gpui_kit::component::alert::{Alert, AlertVariant};

impl SettingsView {
    fn change_boss_key(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut BossKeyConfig),
    ) {
        let mut cfg = self.ui_state.config_snapshot().boss_key;
        change(&mut cfg);
        if let Err(error) = self.ui_state.update_boss_key_config(cfg.clone()) {
            self.toast_config_error(error);
        }
        self.store.boss_key.send_replace(cfg);
        cx.notify();
    }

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

        // 一键隐匿（老板键）：运行时隐藏全部面板且不修改持久化配置
        let boss_cfg = self.ui_state.config_snapshot().boss_key;
        let boss_enabled = boss_cfg.enabled;
        let boss_weak = cx.weak_entity();
        let boss_enabled_item = SettingItem::new(
            crate::tr!("settings.boss_key.enabled").into_owned(),
            SettingField::switch(
                move |_| boss_enabled,
                move |checked, cx| {
                    let weak = boss_weak.clone();
                    let _ = weak.update(cx, |view, cx| {
                        view.change_boss_key(cx, |cfg| cfg.enabled = checked);
                    });
                },
            ),
        );

        let presets: Vec<String> = BOSS_HOTKEY_PRESETS
            .iter()
            .map(|spec| (*spec).to_string())
            .collect();
        let selected_preset = BOSS_HOTKEY_PRESETS
            .iter()
            .position(|spec| *spec == boss_cfg.hotkey);
        let is_custom_hotkey = selected_preset.is_none();
        let boss_hotkey_title = crate::tr!("settings.boss_key.hotkey").into_owned();
        let boss_hotkey_weak = cx.weak_entity();
        let boss_hotkey_item = SettingItem::new(
            boss_hotkey_title.clone(),
            SettingField::render({
                let group_label = boss_hotkey_title.clone();
                move |_, _, _| {
                    let weak = boss_hotkey_weak.clone();
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_wrap()
                        .child(option_button_group(
                            "boss-key-hotkey",
                            group_label.clone(),
                            &presets,
                            selected_preset,
                            move |ix, cx| {
                                if let Some(spec) = BOSS_HOTKEY_PRESETS.get(ix) {
                                    let weak = weak.clone();
                                    let _ = weak.update(cx, |view, cx| {
                                        view.change_boss_key(cx, |cfg| {
                                            cfg.hotkey = (*spec).to_string();
                                        });
                                    });
                                }
                            },
                        ))
                        .when(is_custom_hotkey, |el| {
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

        let mut page = SettingPage::new(crate::tr!("settings.nav.general").into_owned())
            .icon(Icon::new(IconName::Settings2).with_size(px(16.0)))
            .resettable(false)
            .group(SettingGroup::new().items([language_item, theme_item]))
            .group(SettingGroup::new().item(autostart_item))
            .group(SettingGroup::new().items([overlay_item, tray_item]))
            .group(SettingGroup::new().items([boss_enabled_item, boss_hotkey_item]));

        let boss_warnings = self.ui_state.hotkey_status().boss_warnings;
        if !boss_warnings.is_empty() {
            let message = boss_warnings.join("; ");
            page = page.group(
                SettingGroup::new().item(SettingItem::new(
                    crate::tr!("settings.boss_key.status").into_owned(),
                    SettingField::render(move |_, _, _| {
                        Alert::new("boss-key-warning", message.clone())
                            .with_variant(AlertVariant::Warning)
                            .icon(IconName::TriangleAlert)
                            .into_any_element()
                    }),
                )),
            );
        }
        page
    }
}
