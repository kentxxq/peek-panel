use std::collections::HashMap;

use super::*;
use crate::core::config::{BuiltinPlatform, ProviderRegion};
use gpui_kit::component::IndexPath;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};

struct ProviderPollSelect {
    state: Entity<SelectState<SearchableVec<SharedString>>>,
    _subscription: gpui::Subscription,
}

struct ProviderAddPlatformSelect {
    state: Entity<SelectState<SearchableVec<SharedString>>>,
    platforms: Vec<BuiltinPlatform>,
}

struct ProviderInputBinding {
    state: Entity<InputState>,
    _subscription: gpui::Subscription,
}

#[allow(clippy::too_many_arguments)]
fn bound_provider_input_with_options(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    provider_id: &str,
    initial: String,
    aria_label: String,
    placeholder: Option<String>,
    masked: bool,
    view_weak: WeakEntity<SettingsView>,
    updater: impl Fn(&mut ProviderConfig, &str) + 'static,
) -> AnyElement {
    let key = SharedString::from(format!("provider-input-{provider_id}-{key_suffix}"));
    let provider_id_init = provider_id.to_string();
    let binding = window.use_keyed_state(key, cx, move |window, cx| {
        let placeholder = placeholder.filter(|p| !p.is_empty());
        let state = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            if masked {
                state = state.masked(true);
            }
            if let Some(placeholder) = placeholder {
                state = state.placeholder(placeholder);
            }
            state
        });
        if !initial.is_empty() {
            state.update(cx, |state, cx| {
                state.set_value(initial.clone(), window, cx);
            });
        }
        let weak = view_weak.clone();
        let sid = provider_id_init.clone();
        let subscription = cx.subscribe(
            &state,
            move |_this: &mut ProviderInputBinding,
                  input: Entity<InputState>,
                  event: &InputEvent,
                  cx: &mut Context<ProviderInputBinding>| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    let _ = weak.update(cx, |view, cx| {
                        view.update_provider_config(cx, &sid, |provider| {
                            updater(provider, &text);
                        });
                    });
                }
            },
        );
        ProviderInputBinding {
            state,
            _subscription: subscription,
        }
    });
    let state = binding.read(cx).state.clone();
    let mut input = Input::new(&state).aria_label(aria_label);
    if masked {
        input = input.mask_toggle();
    }
    input.w_full().into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn bound_provider_input(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    provider_id: &str,
    initial: String,
    aria_label: String,
    placeholder: Option<String>,
    view_weak: WeakEntity<SettingsView>,
    updater: impl Fn(&mut ProviderConfig, &str) + 'static,
) -> AnyElement {
    bound_provider_input_with_options(
        window,
        cx,
        key_suffix,
        provider_id,
        initial,
        aria_label,
        placeholder,
        false,
        view_weak,
        updater,
    )
}

#[allow(clippy::too_many_arguments)]
fn bound_provider_secret_input(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    provider_id: &str,
    initial: String,
    aria_label: String,
    placeholder: Option<String>,
    view_weak: WeakEntity<SettingsView>,
    updater: impl Fn(&mut ProviderConfig, &str) + 'static,
) -> AnyElement {
    bound_provider_input_with_options(
        window,
        cx,
        key_suffix,
        provider_id,
        initial,
        aria_label,
        placeholder,
        true,
        view_weak,
        updater,
    )
}

fn provider_labeled_row(label: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .min_w(px(0.0))
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(148.0))
                .flex_shrink_0()
                .text_sm()
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.0)).child(control))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn change_provider(
        &mut self,
        cx: &mut Context<Self>,
        provider_id: &str,
        change: impl FnOnce(&mut ProviderConfig),
    ) {
        let cfg = self.ui_state.config_snapshot();
        let Some(mut provider) = cfg
            .providers
            .into_iter()
            .find(|provider| provider.id() == provider_id)
        else {
            return;
        };
        change(&mut provider);
        match self.ui_state.replace_provider_config(provider) {
            Ok(true) => {
                self.store.trigger_reload();
                cx.notify();
            }
            Ok(false) => {}
            Err(error) => {
                self.toast_config_error(error);
                cx.notify();
            }
        }
    }

    pub(super) fn update_provider_config(
        &mut self,
        cx: &mut Context<Self>,
        provider_id: &str,
        change: impl FnOnce(&mut ProviderConfig),
    ) {
        self.change_provider(cx, provider_id, change);
    }

    pub(super) fn commit_provider_base_url(
        &mut self,
        cx: &mut Context<Self>,
        provider_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            crate::core::custom::validate_url(trimmed)?;
        }
        let exists = self
            .ui_state
            .config_snapshot()
            .providers
            .iter()
            .any(|provider| provider.id() == provider_id && provider.supports_base_url());
        if !exists {
            return Ok(());
        }
        self.change_provider(cx, provider_id, |provider| {
            provider.set_base_url(Some(text.to_string()));
        });
        Ok(())
    }

    fn next_provider_id(providers: &[ProviderConfig], prefix: &str) -> String {
        let mut index = 1;
        loop {
            let candidate = if index == 1 {
                prefix.to_string()
            } else {
                format!("{prefix}-{index}")
            };
            if !providers.iter().any(|provider| provider.id() == candidate) {
                return candidate;
            }
            index += 1;
        }
    }

    fn add_builtin_provider(&mut self, platform: BuiltinPlatform, cx: &mut Context<Self>) {
        let cfg = self.ui_state.config_snapshot();
        if let Err(error) = platform.ensure_addable(&cfg.providers) {
            self.toast_operation_error(error);
            cx.notify();
            return;
        }
        let id = Self::next_provider_id(&cfg.providers, platform.id_prefix());
        let provider = platform.create_config(id);
        match self.ui_state.add_provider_config(provider) {
            Ok(()) => {
                self.store.trigger_reload();
                cx.notify();
            }
            Err(error) => {
                self.toast_config_error(error);
                cx.notify();
            }
        }
    }

    fn remove_provider(&mut self, provider_id: &str, cx: &mut Context<Self>) {
        match self.ui_state.remove_provider_config(provider_id) {
            Ok(true) => {
                self.reset_validated_field(&ValidatedField::ProviderBaseUrl {
                    provider_id: provider_id.to_string(),
                });
                self.expanded_providers.remove(provider_id);
                self.provider_test_results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(provider_id);
                self.provider_test_pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(provider_id);
                self.store.trigger_reload();
                cx.notify();
            }
            Ok(false) => {}
            Err(error) => {
                self.toast_config_error(error);
                cx.notify();
            }
        }
    }

    fn start_provider_test(&mut self, provider_id: &str, cx: &mut Context<Self>) {
        let cfg = self.ui_state.config_snapshot();
        let Some(provider) = cfg
            .providers
            .into_iter()
            .find(|provider| provider.id() == provider_id)
        else {
            return;
        };
        let id = provider_id.to_string();
        {
            let mut pending = self
                .provider_test_pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !pending.insert(id.clone()) {
                return;
            }
        }
        self.provider_test_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(provider_id);
        let results = Arc::clone(&self.provider_test_results);
        let pending = Arc::clone(&self.provider_test_pending);
        let runtime = self.store.runtime.get().cloned();
        let built = crate::providers::build_provider(&provider);
        cx.spawn(async move |this, cx| {
            let outcome = match (built, runtime) {
                (Some(provider), Some(runtime)) => {
                    match runtime.spawn(async move { provider.fetch().await }).await {
                        Ok(snapshot) => Ok(snapshot),
                        Err(err) => Err(err.to_string()),
                    }
                }
                (None, _) => Err(crate::tr!("settings.tokens.test_unavailable").into_owned()),
                (_, None) => Err(crate::tr!("custom.error.no_runtime").into_owned()),
            };
            pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(&id);
            results
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(id, outcome);
            let _ = this.update(cx, |_view, cx| cx.notify());
        })
        .detach();
        cx.notify();
    }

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

        let cfg = self.ui_state.config_snapshot();
        let available_platforms = BuiltinPlatform::available_for(&cfg.providers);
        let add_weak = weak.clone();
        let add_item = SettingItem::new(
            crate::tr!("settings.tokens.add_provider").into_owned(),
            SettingField::render(move |_, window, cx| {
                let add_weak = add_weak.clone();
                let available = available_platforms.clone();
                let new_labels: Vec<SharedString> = available
                    .iter()
                    .map(|platform| SharedString::from(platform.display_name()))
                    .collect();
                let init_labels = new_labels.clone();
                let init_platforms = available.clone();
                let select_entity = window.use_keyed_state(
                    SharedString::from("provider-add-platform-select"),
                    cx,
                    move |window, cx| {
                        let selected_ix =
                            (!init_labels.is_empty()).then(|| IndexPath::new(0));
                        let state = cx.new(|cx| {
                            SelectState::new(
                                SearchableVec::new(init_labels),
                                selected_ix,
                                window,
                                cx,
                            )
                        });
                        ProviderAddPlatformSelect {
                            state,
                            platforms: init_platforms,
                        }
                    },
                );
                let needs_sync = select_entity.read(cx).platforms != available;
                if needs_sync {
                    let old_selected = select_entity
                        .read(cx)
                        .state
                        .read(cx)
                        .selected_value()
                        .map(|value| value.to_string());
                    let sync_labels = new_labels.clone();
                    let sync_platforms = available.clone();
                    select_entity.update(cx, |binding, cx| {
                        binding.platforms = sync_platforms;
                        binding.state.update(cx, |state, cx| {
                            state.set_items(SearchableVec::new(sync_labels.clone()), window, cx);
                            let next_label = old_selected
                                .as_deref()
                                .filter(|selected| {
                                    sync_labels
                                        .iter()
                                        .any(|label| label.as_ref() == *selected)
                                })
                                .map(|selected| SharedString::from(selected.to_string()))
                                .or_else(|| sync_labels.first().cloned());
                            match next_label {
                                Some(label) => state.set_selected_value(&label, window, cx),
                                None => state.set_selected_index(None, window, cx),
                            }
                        });
                    });
                }
                let select_state = select_entity.read(cx).state.clone();
                let select_label = crate::tr!("settings.tokens.select_platform").into_owned();
                let select_el = Select::new(&select_state)
                    .small()
                    .w(px(170.0))
                    .accessibility_label(select_label)
                    .into_any_element();
                let add_label = crate::tr!("settings.tokens.add").into_owned();
                let add_platforms = available.clone();
                let add_button = Button::new("provider-add-submit")
                    .small()
                    .primary()
                    .label(add_label.clone())
                    .accessibility_label(add_label)
                    .on_click(move |_, _, cx| {
                        let selected = select_state
                            .read(cx)
                            .selected_value()
                            .map(|value| value.to_string());
                        let Some(selected) = selected else {
                            return;
                        };
                        if let Some(platform) = add_platforms
                            .iter()
                            .copied()
                            .find(|platform| platform.display_name() == selected)
                        {
                            let _ = add_weak.update(cx, |view, cx| {
                                view.add_builtin_provider(platform, cx);
                            });
                        }
                    });
                h_flex()
                    .w_full()
                    .min_w(px(0.0))
                    .items_center()
                    .gap(px(8.0))
                    .flex_wrap()
                    .child(div().w(px(170.0)).child(select_el))
                    .child(add_button)
                    .into_any_element()
            }),
        );

        let snap_map: HashMap<String, QuotaSnapshot> = store
            .list()
            .into_iter()
            .map(|s| (s.provider_id.clone(), s))
            .collect();
        let mut provider_items = vec![add_item];
        for (idx, provider) in cfg.providers.into_iter().enumerate() {
            let snapshot = snap_map.get(provider.id()).cloned();
            let expanded = self.expanded_providers.contains(provider.id());
            provider_items.push(self.provider_item(idx, provider, snapshot, expanded, cx));
        }
        let providers_group = SettingGroup::new().items(provider_items);
        let alerts_group = self.token_alerts_group(cx);

        SettingPage::new(crate::tr!("settings.nav.providers").into_owned())
            .icon(Icon::new(IconName::ChartPie).with_size(px(16.0)))
            .resettable(false)
            .groups([controls_group, providers_group, alerts_group])
    }

    fn provider_item(
        &self,
        idx: usize,
        provider: ProviderConfig,
        snapshot: Option<QuotaSnapshot>,
        expanded: bool,
        cx: &mut Context<Self>,
    ) -> SettingItem {
        let ui_state = Arc::clone(&self.ui_state);
        let store = Arc::clone(&self.store);
        let weak = cx.weak_entity();
        let item_name = provider.display_name().to_string();
        let kind_keyword = provider.kind_label().to_string();
        let display_name = item_name.clone();
        let providers_title = crate::tr!("settings.tokens.providers").into_owned();
        let test_results = Arc::clone(&self.provider_test_results);
        let test_pending = Arc::clone(&self.provider_test_pending);
        let base_url_error = self.field_error(
            &ValidatedField::ProviderBaseUrl {
                provider_id: provider.id().to_string(),
            }
            .error_key(),
        );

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

            let expand_label = if expanded {
                crate::tr!(
                    "settings.tokens.collapse",
                    name = display_name.clone()
                )
                .into_owned()
            } else {
                crate::tr!("settings.tokens.expand", name = display_name.clone()).into_owned()
            };
            let expand_id = id.clone();
            let expand_weak = weak.clone();
            let expand_button = Button::new(ElementId::from(SharedString::from(format!(
                "prov-expand-{id}"
            ))))
            .xsmall()
            .ghost()
            .icon(if expanded {
                IconName::ChevronUp
            } else {
                IconName::ChevronDown
            })
            .accessibility_label(expand_label)
            .on_click(move |_, _, cx| {
                let sid = expand_id.clone();
                let _ = expand_weak.update(cx, |view, cx| {
                    if view.expanded_providers.contains(&sid) {
                        view.expanded_providers.remove(&sid);
                    } else {
                        view.expanded_providers.insert(sid);
                    }
                    cx.notify();
                });
            });

            let remove_label = crate::tr!(
                "a11y.provider.remove",
                name = display_name.clone()
            )
            .into_owned();
            let remove_id = id.clone();
            let remove_weak = weak.clone();
            let remove_button = Button::new(ElementId::from(SharedString::from(format!(
                "prov-remove-{id}"
            ))))
            .xsmall()
            .outline()
            .label(crate::tr!("settings.tokens.remove").into_owned())
            .accessibility_label(remove_label)
            .on_click(move |_, _, cx| {
                let sid = remove_id.clone();
                let _ = remove_weak.update(cx, |view, cx| {
                    view.remove_provider(&sid, cx);
                });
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
                        .items_center()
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
                        .gap(px(8.0))
                        .child(poll_button)
                        .child(toggle_switch)
                        .child(expand_button)
                        .child(remove_button),
                );

            let mut container = v_flex()
                .w_full()
                .min_w(px(0.0))
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .child(main_row);

            if expanded {
                let name_input = bound_provider_input(
                    window,
                    cx,
                    "name".to_string(),
                    &id,
                    provider.display_name().to_string(),
                    crate::tr!("settings.tokens.name").into_owned(),
                    None,
                    weak.clone(),
                    |provider, value| {
                        provider.set_display_name(value.to_string());
                    },
                );
                container = container.child(provider_labeled_row(
                    crate::tr!("settings.tokens.name").into_owned(),
                    name_input,
                ));

                if provider.has_api_key_field() {
                    let label = match &provider {
                        ProviderConfig::ClaudeCode { .. } | ProviderConfig::Gemini { .. } => {
                            crate::tr!("settings.tokens.oauth_token_optional").into_owned()
                        }
                        ProviderConfig::Copilot { .. } => {
                            crate::tr!("settings.tokens.github_token_optional").into_owned()
                        }
                        _ => crate::tr!("settings.tokens.api_key").into_owned(),
                    };
                    let aria_label = format!("{display_name} {label}");
                    let secret_input = bound_provider_secret_input(
                        window,
                        cx,
                        "api-key".to_string(),
                        &id,
                        provider.api_key().unwrap_or("").to_string(),
                        aria_label,
                        Some(crate::tr!("settings.tokens.secret_placeholder").into_owned()),
                        weak.clone(),
                        |provider, value| {
                            provider.set_api_key(value.to_string());
                        },
                    );
                    container = container.child(provider_labeled_row(label, secret_input));
                }

                if provider.supports_region() {
                    let current_region = provider.region().unwrap_or(ProviderRegion::Cn);
                    let region_labels = vec![
                        crate::tr!("settings.tokens.region_cn").into_owned(),
                        crate::tr!("settings.tokens.region_global").into_owned(),
                    ];
                    let selected = Some(if current_region == ProviderRegion::Cn {
                        0
                    } else {
                        1
                    });
                    let region_title = crate::tr!("settings.tokens.region").into_owned();
                    let region_weak = weak.clone();
                    let region_id = id.clone();
                    let region_control = option_button_group(
                        "provider-region",
                        format!("{} {display_name}", region_title),
                        &region_labels,
                        selected,
                        move |ix, cx| {
                            let region = if ix == 0 {
                                ProviderRegion::Cn
                            } else {
                                ProviderRegion::Global
                            };
                            let sid = region_id.clone();
                            let _ = region_weak.update(cx, |view, cx| {
                                view.update_provider_config(cx, &sid, |provider| {
                                    provider.set_region(region);
                                });
                            });
                        },
                    );
                    container =
                        container.child(provider_labeled_row(region_title, region_control));
                }

                if provider.supports_base_url() {
                    let label = crate::tr!("settings.tokens.base_url").into_owned();
                    let aria_label = format!("{display_name} {label}");
                    let base_input = bound_validated_input(
                        window,
                        cx,
                        ValidatedField::ProviderBaseUrl {
                            provider_id: id.clone(),
                        },
                        provider.base_url().unwrap_or("").to_string(),
                        aria_label,
                        provider.default_base_url().map(str::to_string),
                        false,
                        base_url_error.clone(),
                        weak.clone(),
                    );
                    container = container.child(provider_labeled_row(label, base_input));
                }

                if let ProviderConfig::Agy {
                    show_claude_pool, ..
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

                let is_pending = test_pending
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .contains(&id);
                let test_label = crate::tr!("settings.tokens.test_connection").into_owned();
                let test_a11y = crate::tr!(
                    "a11y.provider.test",
                    name = display_name.clone()
                )
                .into_owned();
                let test_id = id.clone();
                let test_weak = weak.clone();
                let test_button = Button::new(ElementId::from(SharedString::from(format!(
                    "prov-test-{id}"
                ))))
                .small()
                .primary()
                .label(if is_pending {
                    crate::tr!("settings.tokens.testing").into_owned()
                } else {
                    test_label
                })
                .disabled(is_pending)
                .accessibility_label(test_a11y)
                .on_click(move |_, _, cx| {
                    let sid = test_id.clone();
                    let _ = test_weak.update(cx, |view, cx| {
                        view.start_provider_test(&sid, cx);
                    });
                });
                container = container.child(
                    h_flex()
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .gap(px(8.0))
                        .child(test_button),
                );

                if is_pending {
                    container = container.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(crate::tr!("settings.tokens.testing").into_owned()),
                    );
                } else {
                    let test_result = test_results
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .get(&id)
                        .cloned();
                    if let Some(result) = test_result {
                        let (text, color, wrap) = match result {
                            Ok(snapshot) => match snapshot.status {
                                ProviderStatus::Ok => (
                                    crate::tr!("settings.tokens.test_success").into_owned(),
                                    cx.theme().success,
                                    false,
                                ),
                                ProviderStatus::AuthMissing => (
                                    crate::tr!("settings.tokens.test_auth_missing").into_owned(),
                                    cx.theme().warning,
                                    false,
                                ),
                                ProviderStatus::RateLimited => (
                                    crate::tr!("status.rate_limited").into_owned(),
                                    cx.theme().danger,
                                    false,
                                ),
                                ProviderStatus::Error(error) => (
                                    crate::tr!(
                                        "settings.tokens.test_error",
                                        error = error
                                    )
                                    .into_owned(),
                                    cx.theme().danger,
                                    true,
                                ),
                            },
                            Err(error) => (
                                crate::tr!("settings.tokens.test_error", error = error)
                                    .into_owned(),
                                cx.theme().danger,
                                true,
                            ),
                        };
                        let mut row = div()
                            .w_full()
                            .min_w(px(0.0))
                            .text_sm()
                            .text_color(color)
                            .child(text);
                        if wrap {
                            row = row.whitespace_normal();
                        }
                        container = container.child(row);
                    }
                }
            }

            container.into_any_element()
        })
        .keywords([item_name, providers_title, kind_keyword])
    }
}
