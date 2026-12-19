use gpui_kit::component::setting::NumberFieldOptions;

use super::*;
use crate::core::alerts::AlertConfig;

/// 告警设置项搜索关键字：条目标题 + 分组名称，便于内置搜索按「主动提醒」检索
pub(super) fn alert_item_search_keywords(title: &str) -> [String; 2] {
    [
        title.to_string(),
        crate::tr!("settings.alerts.group_title").into_owned(),
    ]
}

fn master_switch_item(
    checked: bool,
    weak: WeakEntity<SettingsView>,
    apply: impl Fn(&mut AlertConfig, bool) + 'static,
) -> SettingItem {
    switch_item(
        crate::tr!("settings.alerts.group_title").into_owned(),
        checked,
        weak,
        apply,
    )
}

fn switch_item(
    title: String,
    checked: bool,
    weak: WeakEntity<SettingsView>,
    apply: impl Fn(&mut AlertConfig, bool) + 'static,
) -> SettingItem {
    let keywords = alert_item_search_keywords(&title);
    SettingItem::new(
        title,
        SettingField::switch(
            move |_| checked,
            move |value, cx| {
                let weak = weak.clone();
                let _ = weak.update(cx, |view, cx| {
                    view.change_alerts(cx, |cfg| apply(cfg, value));
                });
            },
        ),
    )
    .keywords(keywords)
}

fn number_item(
    title: String,
    value: f64,
    min: f64,
    max: f64,
    step: f64,
    weak: WeakEntity<SettingsView>,
    apply: impl Fn(&mut AlertConfig, f64) + 'static,
) -> SettingItem {
    let keywords = alert_item_search_keywords(&title);
    SettingItem::new(
        title,
        SettingField::number_input(
            NumberFieldOptions { min, max, step },
            move |_| value,
            move |input, cx| {
                let weak = weak.clone();
                let _ = weak.update(cx, |view, cx| {
                    view.change_alerts(cx, |cfg| apply(cfg, input));
                });
            },
        ),
    )
    .keywords(keywords)
}

fn cooldown_item(cfg: &AlertConfig, weak: WeakEntity<SettingsView>) -> SettingItem {
    number_item(
        crate::tr!("settings.alerts.cooldown_secs").into_owned(),
        cfg.cooldown_secs as f64,
        10.0,
        86400.0,
        10.0,
        weak,
        |cfg, value| cfg.cooldown_secs = value.round() as u64,
    )
}

impl SettingsView {
    pub(super) fn change_alerts(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut AlertConfig),
    ) {
        let mut cfg = self.store.alerts.borrow().clone();
        change(&mut cfg);
        let cfg = cfg.clamped();
        if let Err(error) = self.ui_state.update_alerts_config(cfg.clone()) {
            self.toast_config_error(error);
        }
        self.store.alerts.send_replace(cfg);
        cx.notify();
    }

    /// Token 额度页最底部「主动提醒」分组卡片：首行为总开关，关闭时仅显示该行，开启后才展开详细项
    pub(super) fn token_alerts_group(&self, cx: &mut Context<Self>) -> SettingGroup {
        let cfg = self.store.alerts.borrow().clone().clamped();
        let weak = cx.weak_entity();
        let mut items = vec![master_switch_item(
            cfg.token_alerts_enabled,
            weak.clone(),
            |cfg, value| cfg.token_alerts_enabled = value,
        )];
        if cfg.token_alerts_enabled {
            items.extend([
                switch_item(
                    crate::tr!("settings.alerts.token_threshold_enabled").into_owned(),
                    cfg.token_threshold_enabled,
                    weak.clone(),
                    |cfg, value| cfg.token_threshold_enabled = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.token_threshold_percent").into_owned(),
                    cfg.token_threshold_percent,
                    1.0,
                    100.0,
                    1.0,
                    weak.clone(),
                    |cfg, value| cfg.token_threshold_percent = value,
                ),
                switch_item(
                    crate::tr!("settings.alerts.token_delta_enabled").into_owned(),
                    cfg.token_delta_enabled,
                    weak.clone(),
                    |cfg, value| cfg.token_delta_enabled = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.token_delta_percent").into_owned(),
                    cfg.token_delta_percent,
                    0.5,
                    100.0,
                    0.5,
                    weak.clone(),
                    |cfg, value| cfg.token_delta_percent = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.token_delta_window_secs").into_owned(),
                    cfg.token_delta_window_secs as f64,
                    10.0,
                    3600.0,
                    10.0,
                    weak.clone(),
                    |cfg, value| cfg.token_delta_window_secs = value.round() as u64,
                ),
                cooldown_item(&cfg, weak),
            ]);
        }
        SettingGroup::new().items(items)
    }

    /// 股票行情页最底部「主动提醒」分组卡片：首行为总开关，关闭时仅显示该行，开启后才展开详细项
    pub(super) fn market_alerts_group(&self, cx: &mut Context<Self>) -> SettingGroup {
        let cfg = self.store.alerts.borrow().clone().clamped();
        let weak = cx.weak_entity();
        let mut items = vec![master_switch_item(
            cfg.market_alerts_enabled,
            weak.clone(),
            |cfg, value| cfg.market_alerts_enabled = value,
        )];
        if cfg.market_alerts_enabled {
            items.extend([
                switch_item(
                    crate::tr!("settings.alerts.market_change_enabled").into_owned(),
                    cfg.market_change_enabled,
                    weak.clone(),
                    |cfg, value| cfg.market_change_enabled = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.market_change_percent").into_owned(),
                    cfg.market_change_percent,
                    0.1,
                    100.0,
                    0.5,
                    weak.clone(),
                    |cfg, value| cfg.market_change_percent = value,
                ),
                switch_item(
                    crate::tr!("settings.alerts.market_move_enabled").into_owned(),
                    cfg.market_move_enabled,
                    weak.clone(),
                    |cfg, value| cfg.market_move_enabled = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.market_move_percent").into_owned(),
                    cfg.market_move_percent,
                    0.1,
                    100.0,
                    0.5,
                    weak.clone(),
                    |cfg, value| cfg.market_move_percent = value,
                ),
                number_item(
                    crate::tr!("settings.alerts.market_move_window_secs").into_owned(),
                    cfg.market_move_window_secs as f64,
                    10.0,
                    3600.0,
                    10.0,
                    weak.clone(),
                    |cfg, value| cfg.market_move_window_secs = value.round() as u64,
                ),
                cooldown_item(&cfg, weak),
            ]);
        }
        SettingGroup::new().items(items)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_item_search_keywords_include_group_title_and_item_title() {
        let title = crate::tr!("settings.alerts.token_threshold_enabled").into_owned();
        let keywords = alert_item_search_keywords(&title);
        assert_eq!(keywords[0], title);
        assert_eq!(keywords[1], crate::tr!("settings.alerts.group_title").into_owned());
        assert!(!keywords[1].is_empty());
    }
}
