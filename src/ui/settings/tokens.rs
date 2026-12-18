use std::collections::HashMap;

use super::*;
use gpui_kit::component::IndexPath;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};

struct ProviderPollSelect {
    state: Entity<SelectState<SearchableVec<SharedString>>>,
    _subscription: gpui::Subscription,
}

impl SettingsView {
    pub(super) fn providers_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let weak = cx.weak_entity();
        let ui_state = Arc::clone(&self.ui_state);
        let store = Arc::clone(&self.store);
        let metric_mode = self.ui_state.primary_metric();
        let metric_labels = vec![
            crate::tr!("settings.tokens.metric_five_hour").into_owned(),
            crate::tr!("settings.tokens.metric_highest").into_owned(),
        ];
        let metric_selected = Some(match metric_mode {
            PrimaryMetricMode::FiveHour => 0,
            PrimaryMetricMode::Highest => 1,
        });
        let metric_title = crate::tr!("settings.tokens.metric").into_owned();
        let metric_ui = Arc::clone(&ui_state);
        let metric_weak = weak.clone();
        let metric_item = SettingItem::new(
            metric_title.clone(),
            SettingField::render({
                let group_label = metric_title.clone();
                let ui_state = Arc::clone(&metric_ui);
                let weak = metric_weak.clone();
                move |_, _, _| {
                    let ui_state = Arc::clone(&ui_state);
                    let weak = weak.clone();
                    option_button_group(
                        "primary-metric",
                        group_label.clone(),
                        &metric_labels,
                        metric_selected,
                        move |ix, cx| {
                            let mode = if ix == 0 {
                                PrimaryMetricMode::FiveHour
                            } else {
                                PrimaryMetricMode::Highest
                            };
                            ui_state.set_primary_metric(mode);
                            let _ = weak.update(cx, |_view, cx| cx.notify());
                        },
                    )
                    .into_any_element()
                }
            }),
        );

        let refresh_weak = weak.clone();
        let refresh_label = crate::tr!("settings.tokens.refresh_now").into_owned();
        let refresh_item = SettingItem::new(
            crate::tr!("settings.tokens.data_group").into_owned(),
            SettingField::render(move |_, _, _| {
                let weak = refresh_weak.clone();
                let label = refresh_label.clone();
                Button::new("btn-refresh-now")
                    .small()
                    .outline()
                    .label(label)
                    .on_click(move |_, _, cx| {
                        let _ = weak.update(cx, |view, cx| view.start_quota_refresh(cx));
                    })
                    .into_any_element()
            }),
        );

        let tokens_enabled = self.ui_state.is_tokens_enabled();
        let tokens_ui = Arc::clone(&ui_state);
        let tokens_store = Arc::clone(&store);
        let tokens_weak = weak.clone();
        let tokens_item = SettingItem::new(
            crate::tr!("settings.tokens.enabled").into_owned(),
            SettingField::switch(
                move |_| tokens_enabled,
                move |checked, cx| {
                    let result = tokens_ui.set_tokens_enabled(checked);
                    tokens_store.trigger_reload();
                    let _ = tokens_weak.update(cx, |view, cx| {
                        if let Err(error) = result {
                            view.toast_config_error(error);
                        }
                        cx.notify();
                    });
                },
            ),
        );

        // 短页面使用无标题分组保持侧栏一级直达
        let controls_group = SettingGroup::new().items([tokens_item, metric_item, refresh_item]);

        let snap_map: HashMap<String, QuotaSnapshot> = store
            .list()
            .into_iter()
            .map(|s| (s.provider_id.clone(), s))
            .collect();
        let cfg = self.ui_state.config_snapshot();
        let mut provider_items = Vec::new();
        for (idx, provider) in cfg.providers.into_iter().enumerate() {
            let snapshot = snap_map.get(provider.id()).cloned();
            provider_items.push(self.provider_item(idx, provider, snapshot, cx));
        }
        let providers_group = SettingGroup::new().items(provider_items);

        SettingPage::new(crate::tr!("settings.nav.providers").into_owned())
            .icon(Icon::new(IconName::ChartPie).with_size(px(16.0)))
            .resettable(false)
            .groups([controls_group, providers_group])
    }

    fn provider_item(
        &self,
        idx: usize,
        provider: ProviderConfig,
        snapshot: Option<QuotaSnapshot>,
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let ui_state = Arc::clone(&self.ui_state);
        let store = Arc::clone(&self.store);
        let weak = cx.weak_entity();
        let item_name = provider.display_name().to_string();
        let display_name = item_name.clone();
        let providers_title = crate::tr!("settings.tokens.providers").into_owned();

        SettingItem::render(move |_, window, cx| {
            let id = provider.id().to_string();
            let enabled = provider.enabled();
            let interval = provider.poll_interval_secs();
            let snap = snapshot.as_ref();

            let status_tag = if !enabled {
                Tag::secondary()
                    .xsmall()
                    .child(crate::tr!("status.disabled").into_owned())
            } else if let Some(snap) = snap {
                match &snap.status {
                    ProviderStatus::Ok => Tag::success()
                        .xsmall()
                        .child(crate::tr!("status.ok").into_owned()),
                    ProviderStatus::AuthMissing => Tag::warning()
                        .xsmall()
                        .child(crate::tr!("status.auth_missing").into_owned()),
                    ProviderStatus::RateLimited => Tag::danger()
                        .xsmall()
                        .child(crate::tr!("status.rate_limited").into_owned()),
                    ProviderStatus::Error(_) => Tag::danger()
                        .xsmall()
                        .child(crate::tr!("status.error").into_owned()),
                }
            } else {
                Tag::secondary()
                    .xsmall()
                    .child(crate::tr!("status.waiting").into_owned())
            };

            let plan_tag = snap
                .and_then(|s| s.plan.clone())
                .map(|plan| Tag::secondary().xsmall().child(plan).into_any_element());

            let poll_label = format_interval(interval);
            let poll_accessibility = crate::tr!(
                "a11y.provider.interval",
                name = display_name.clone(),
                interval = poll_label.clone()
            )
            .into_owned();
            let init_id = id.clone();
            let init_label = poll_label.clone();
            let init_ui = Arc::clone(&ui_state);
            let init_store = Arc::clone(&store);
            let init_weak = weak.clone();
            let poll_select = window.use_keyed_state(
                SharedString::from(format!("prov-poll-select-{id}")),
                cx,
                move |window, cx| {
                    let items: Vec<SharedString> = POLL_PRESETS
                        .iter()
                        .map(|&secs| SharedString::from(format_interval(secs)))
                        .collect();
                    let selected_ix = items
                        .iter()
                        .position(|item| item.as_ref() == init_label.as_str())
                        .map(IndexPath::new);
                    let state = cx.new(|cx| {
                        SelectState::new(SearchableVec::new(items), selected_ix, window, cx)
                    });
                    let provider_id = init_id.clone();
                    let ui_state = Arc::clone(&init_ui);
                    let store = Arc::clone(&init_store);
                    let weak = init_weak.clone();
                    let subscription = cx.subscribe(
                        &state,
                        move |_this,
                              _select,
                              event: &SelectEvent<SearchableVec<SharedString>>,
                              cx| {
                            if let SelectEvent::Confirm(Some(value)) = event {
                                let selected_label = value.to_string();
                                if let Some(&secs) = POLL_PRESETS
                                    .iter()
                                    .find(|&&secs| format_interval(secs) == selected_label)
                                    && ui_state.set_provider_poll_interval(&provider_id, secs)
                                {
                                    store.trigger_reload();
                                    let _ = weak.update(cx, |_view, cx| cx.notify());
                                }
                            }
                        },
                    );
                    ProviderPollSelect {
                        state,
                        _subscription: subscription,
                    }
                },
            );
            let poll_select_state = poll_select.read(cx).state.clone();
            let desired_label = POLL_PRESETS
                .contains(&interval)
                .then(|| poll_label.clone());
            let selected_label = poll_select_state
                .read(cx)
                .selected_value()
                .map(|value| value.to_string());
            if selected_label != desired_label {
                let value = SharedString::from(desired_label.unwrap_or_default());
                poll_select_state.update(cx, |state, cx| {
                    state.set_selected_value(&value, window, cx);
                });
            }
            let poll_button = Select::new(&poll_select_state)
                .small()
                .w(px(78.0))
                .accessibility_label(poll_accessibility)
                .into_any_element();

            let toggle_label = crate::tr!(
                "a11y.provider.enable",
                name = display_name.clone()
            )
            .into_owned();
            let toggle_id = id.clone();
            let toggle_ui = Arc::clone(&ui_state);
            let toggle_store = Arc::clone(&store);
            let toggle_weak = weak.clone();
            let toggle_switch = Switch::new(ElementId::named_usize("prov-toggle", idx))
                .checked(enabled)
                .accessibility_label(toggle_label)
                .on_click(move |checked: &bool, _, cx: &mut App| {
                    match toggle_ui.set_provider_enabled(&toggle_id, *checked) {
                        Ok(true) => {
                            toggle_store.trigger_reload();
                            let _ = toggle_weak.update(cx, |_view, cx| cx.notify());
                        }
                        Ok(false) => {}
                        Err(error) => {
                            let _ = toggle_weak.update(cx, |view, cx| {
                                view.toast_config_error(error);
                                cx.notify();
                            });
                        }
                    }
                });

            let main_row = h_flex()
                .w_full()
                .min_w(px(0.0))
                .justify_between()
                .gap(px(12.0))
                .py(px(2.0))
                .child(
                    h_flex()
                        .flex_1()
                        .min_w(px(0.0))
                        .gap(px(8.0))
                        .flex_wrap()
                        .child(
                            div()
                                .min_w(px(0.0))
                                .text_sm()
                                .font_medium()
                                .child(display_name.clone()),
                        )
                        .when_some(plan_tag, |el, tag| el.child(tag))
                        .child(
                            Tag::secondary()
                                .xsmall()
                                .child(provider.kind_label()),
                        )
                        .child(status_tag),
                )
                .child(
                    h_flex()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(10.0))
                        .child(poll_button)
                        .child(toggle_switch),
                );

            let mut container = v_flex().w_full().min_w(px(0.0)).child(main_row);
            if let ProviderConfig::Agy {
                show_claude_pool,
                ..
            } = &provider
            {
                let show = *show_claude_pool;
                let pool_label = crate::tr!(
                    "a11y.provider.agy_claude_pool",
                    name = display_name.clone()
                )
                .into_owned();
                let pool_id = id.clone();
                let pool_ui = Arc::clone(&ui_state);
                let pool_store = Arc::clone(&store);
                let pool_weak = weak.clone();
                let pool_switch = Switch::new(ElementId::named_usize("prov-agy-claude-pool", idx))
                    .checked(show)
                    .accessibility_label(pool_label)
                    .on_click(move |checked: &bool, _, cx: &mut App| {
                        match pool_ui.set_agy_show_claude_pool(&pool_id, *checked) {
                            Ok(true) => {
                                pool_store.trigger_reload();
                                let _ = pool_weak.update(cx, |_view, cx| cx.notify());
                            }
                            Ok(false) => {}
                            Err(error) => {
                                let _ = pool_weak.update(cx, |view, cx| {
                                    view.toast_config_error(error);
                                    cx.notify();
                                });
                            }
                        }
                    });
                container = container.child(
                    h_flex()
                        .w_full()
                        .min_w(px(0.0))
                        .justify_between()
                        .pl(px(10.0))
                        .gap(px(12.0))
                        .child(
                            div()
                                .text_sm()
                                .child(crate::tr!("settings.tokens.agy_claude_pool").into_owned()),
                        )
                        .child(pool_switch),
                );
            }

            container.into_any_element()
        })
        .keywords([item_name, providers_title])
    }
}
