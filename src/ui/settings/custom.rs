use super::*;
use crate::core::custom::{
    self, CUSTOM_PRESETS, CustomAuth, CustomConfig, CustomExtractor, CustomHeader, CustomMethod,
    CustomPreset, CustomSourceConfig, CustomTestResult,
};
use gpui_kit::component::IndexPath;
use gpui_kit::component::select::{SearchableVec, Select, SelectEvent, SelectState};

struct CustomPresetSelect {
    state: Entity<SelectState<SearchableVec<SharedString>>>,
    _subscription: gpui::Subscription,
}

struct CustomInputBinding {
    state: Entity<InputState>,
    _subscription: gpui::Subscription,
}

/// 绑定一条自定义源文本输入：输入变化时写回配置并持久化，Keyed 状态跨重绘保留
fn bound_custom_input(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    source_id: &str,
    initial: String,
    aria_label: String,
    view_weak: WeakEntity<SettingsView>,
    updater: impl Fn(&mut CustomSourceConfig, &str) + 'static,
) -> AnyElement {
    bound_custom_input_with_mask(
        window,
        cx,
        key_suffix,
        source_id,
        initial,
        aria_label,
        view_weak,
        false,
        updater,
    )
}

/// 绑定敏感凭据输入：默认掩码显示，并提供可见切换按钮
#[allow(clippy::too_many_arguments)]
fn bound_custom_secret_input(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    source_id: &str,
    initial: String,
    aria_label: String,
    view_weak: WeakEntity<SettingsView>,
    updater: impl Fn(&mut CustomSourceConfig, &str) + 'static,
) -> AnyElement {
    bound_custom_input_with_mask(
        window,
        cx,
        key_suffix,
        source_id,
        initial,
        aria_label,
        view_weak,
        true,
        updater,
    )
}

#[allow(clippy::too_many_arguments)]
fn bound_custom_input_with_mask(
    window: &mut Window,
    cx: &mut App,
    key_suffix: String,
    source_id: &str,
    initial: String,
    aria_label: String,
    view_weak: WeakEntity<SettingsView>,
    masked: bool,
    updater: impl Fn(&mut CustomSourceConfig, &str) + 'static,
) -> AnyElement {
    let key = SharedString::from(format!("custom-input-{source_id}-{key_suffix}"));
    let source_id_init = source_id.to_string();
    let binding = window.use_keyed_state(key, cx, move |window, cx| {
        let state = cx.new(|cx| {
            let state = InputState::new(window, cx);
            if masked {
                state.masked(true)
            } else {
                state
            }
        });
        if !initial.is_empty() {
            state.update(cx, |state, cx| {
                state.set_value(initial.clone(), window, cx);
            });
        }
        let weak = view_weak.clone();
        let sid = source_id_init.clone();
        let subscription = cx.subscribe(
            &state,
            move |_this: &mut CustomInputBinding,
                  input: Entity<InputState>,
                  event: &InputEvent,
                  cx: &mut Context<CustomInputBinding>| {
                if matches!(event, InputEvent::Change) {
                    let text = input.read(cx).value().to_string();
                    let _ = weak.update(cx, |view, cx| {
                        view.update_custom_source(cx, &sid, |source| {
                            updater(source, &text);
                        });
                    });
                }
            },
        );
        CustomInputBinding {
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

fn labeled_row(label: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .min_w(px(0.0))
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(132.0))
                .flex_shrink_0()
                .text_sm()
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.0)).child(control))
        .into_any_element()
}

impl SettingsView {
    pub(super) fn change_custom(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut CustomConfig),
    ) {
        let before = self.store.custom.borrow().clone();
        let mut cfg = before.clone();
        change(&mut cfg);
        if cfg == before {
            return;
        }
        if let Err(error) = self.ui_state.update_custom_config(cfg.clone(), true) {
            self.toast_config_error(error);
        }
        self.store.custom.send_replace(cfg);
        cx.notify();
    }

    pub(super) fn update_custom_source(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        change: impl FnOnce(&mut CustomSourceConfig),
    ) {
        let source_id = source_id.to_string();
        self.change_custom(cx, move |cfg| {
            if let Some(source) = cfg.sources.iter_mut().find(|s| s.id == source_id) {
                change(source);
            }
        });
    }

    fn custom_source_snapshot(&self, source_id: &str) -> Option<CustomSourceConfig> {
        self.store
            .custom
            .borrow()
            .sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
    }

    fn reset_custom_source_validation(&mut self, source_id: &str) {
        let source_id = source_id.to_string();
        for field in [
            ValidatedField::CustomUrl {
                source_id: source_id.clone(),
            },
            ValidatedField::CustomJsonPath {
                source_id: source_id.clone(),
            },
            ValidatedField::CustomRegexPattern {
                source_id: source_id.clone(),
            },
            ValidatedField::CustomRegexGroup {
                source_id: source_id.clone(),
            },
            ValidatedField::CustomPollInterval { source_id },
        ] {
            self.reset_validated_field(&field);
        }
    }

    pub(super) fn commit_custom_url(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        text: &str,
    ) -> Result<(), String> {
        if self.custom_source_snapshot(source_id).is_none() {
            return Ok(());
        }
        custom::validate_url(text)?;
        self.update_custom_source(cx, source_id, |source| {
            source.url = text.to_string();
        });
        Ok(())
    }

    pub(super) fn commit_custom_jsonpath(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let Some(source) = self.custom_source_snapshot(source_id) else {
            return Ok(());
        };
        if !matches!(source.extractor, CustomExtractor::JsonPath { .. }) {
            return Ok(());
        }
        serde_json_path::JsonPath::parse(text).map_err(|err| {
            crate::tr!(
                "custom.error.invalid_jsonpath",
                error = err.to_string()
            )
            .into_owned()
        })?;
        self.update_custom_source(cx, source_id, |source| {
            if let CustomExtractor::JsonPath { expression } = &mut source.extractor {
                *expression = text.to_string();
            }
        });
        Ok(())
    }

    pub(super) fn commit_custom_regex_pattern(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let Some(source) = self.custom_source_snapshot(source_id) else {
            return Ok(());
        };
        if !matches!(source.extractor, CustomExtractor::Regex { .. }) {
            return Ok(());
        }
        regex::Regex::new(text).map_err(|err| {
            crate::tr!("custom.error.invalid_regex", error = err.to_string()).into_owned()
        })?;
        self.update_custom_source(cx, source_id, |source| {
            if let CustomExtractor::Regex { pattern, .. } = &mut source.extractor {
                *pattern = text.to_string();
            }
        });
        Ok(())
    }

    pub(super) fn commit_custom_regex_group(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let Some(source) = self.custom_source_snapshot(source_id) else {
            return Ok(());
        };
        if !matches!(source.extractor, CustomExtractor::Regex { .. }) {
            return Ok(());
        }
        let group: u32 = text.trim().parse().map_err(|_| {
            crate::tr!("settings.custom.error_regex_group").into_owned()
        })?;
        self.update_custom_source(cx, source_id, |source| {
            if let CustomExtractor::Regex { group: current, .. } = &mut source.extractor {
                *current = group;
            }
        });
        Ok(())
    }

    pub(super) fn commit_custom_poll_interval(
        &mut self,
        cx: &mut Context<Self>,
        source_id: &str,
        text: &str,
    ) -> Result<(), String> {
        if self.custom_source_snapshot(source_id).is_none() {
            return Ok(());
        }
        let poll_error = || {
            crate::tr!(
                "settings.custom.error_poll_interval",
                min = custom::CUSTOM_POLL_MIN_SECS.to_string()
            )
            .into_owned()
        };
        let secs: u64 = text.trim().parse().map_err(|_| poll_error())?;
        if secs < custom::CUSTOM_POLL_MIN_SECS {
            return Err(poll_error());
        }
        self.update_custom_source(cx, source_id, |source| {
            source.poll_interval_secs = secs;
        });
        Ok(())
    }

    fn next_custom_source_id(cfg: &CustomConfig) -> String {
        let mut index = cfg.sources.len() + 1;
        loop {
            let candidate = format!("custom-{index}");
            if !cfg.sources.iter().any(|source| source.id == candidate) {
                return candidate;
            }
            index += 1;
        }
    }

    fn start_custom_test(&mut self, source_id: &str, cx: &mut Context<Self>) {
        let cfg = self.store.custom.borrow().clone();
        let Some(source) = cfg
            .sources
            .iter()
            .find(|source| source.id == source_id)
            .cloned()
        else {
            return;
        };
        let id = source_id.to_string();
        {
            let mut pending = self
                .custom_test_pending
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if !pending.insert(id.clone()) {
                return;
            }
        }
        let results = Arc::clone(&self.custom_test_results);
        let pending = Arc::clone(&self.custom_test_pending);
        let runtime = self.store.runtime.get().cloned();
        cx.spawn(async move |this, cx| {
            let outcome = if let Some(runtime) = runtime {
                runtime
                    .spawn(async move { custom::execute_source(&source).await })
                    .await
                    .unwrap_or_else(|err| CustomTestResult {
                        error: Some(err.to_string()),
                        ..Default::default()
                    })
            } else {
                CustomTestResult {
                    error: Some(crate::tr!("custom.error.no_runtime").into_owned()),
                    ..Default::default()
                }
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
        self.custom_test_results
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(source_id);
        cx.notify();
    }

    pub(super) fn custom_page(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.store.custom.borrow().clone();
        let weak = cx.weak_entity();

        let enabled = cfg.enabled;
        let enabled_weak = weak.clone();
        let enabled_item = SettingItem::new(
            crate::tr!("settings.custom.enabled").into_owned(),
            SettingField::switch(
                move |_| enabled,
                move |checked, cx| {
                    let _ = enabled_weak.update(cx, |view, cx| {
                        view.change_custom(cx, |cfg| cfg.enabled = checked);
                    });
                },
            ),
        );

        let add_weak = weak.clone();
        let add_item = SettingItem::new(
            crate::tr!("settings.custom.sources").into_owned(),
            SettingField::render(move |_, _, _| {
                let add_weak = add_weak.clone();
                Button::new("custom-add-source")
                    .small()
                    .primary()
                    .label(crate::tr!("settings.custom.add").into_owned())
                    .accessibility_label(crate::tr!("settings.custom.add").into_owned())
                    .on_click(move |_, _, cx| {
                        let _ = add_weak.update(cx, |view, cx| {
                            view.change_custom(cx, |cfg| {
                                let id = SettingsView::next_custom_source_id(cfg);
                                let index = cfg.sources.len() + 1;
                                cfg.sources.push(CustomSourceConfig {
                                    id,
                                    name: crate::tr!(
                                        "settings.custom.default_name",
                                        index = index.to_string()
                                    )
                                    .into_owned(),
                                    ..Default::default()
                                });
                            });
                        });
                    })
                    .into_any_element()
            }),
        );

        let mut items = vec![enabled_item];
        // 内置预设卡片（集中注册表驱动；预设源与用户自定义源分开管理）
        for preset in CUSTOM_PRESETS {
            let preset_on = cfg.is_preset_enabled(preset.id);
            let existing = cfg.preset_source(preset.id);
            let has_source = existing.is_some();
            let taskbar = existing.is_some_and(|source| source.taskbar);
            let endpoint_id = cfg
                .preset_endpoint_id(preset.id)
                .or_else(|| preset.default_endpoint().map(|endpoint| endpoint.id.to_string()))
                .unwrap_or_default();
            let source_id = existing
                .map(|source| source.id.clone())
                .unwrap_or_else(|| preset.source_id.to_string());
            let endpoints: Vec<(&'static str, String)> = preset
                .endpoints
                .iter()
                .map(|endpoint| (endpoint.id, endpoint.label()))
                .collect();
            items.push(self.custom_preset_item(
                preset,
                preset_on,
                has_source,
                taskbar,
                endpoint_id,
                source_id,
                endpoints,
                weak.clone(),
            ));
        }
        items.push(add_item);
        let custom_entries: Vec<(usize, CustomSourceConfig)> = cfg
            .sources
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, source)| source.preset.is_none())
            .collect();
        let indices: Vec<usize> = custom_entries.iter().map(|(index, _)| *index).collect();
        for (pos, (index, source)) in custom_entries.into_iter().enumerate() {
            let prev_index = pos.checked_sub(1).and_then(|p| indices.get(p).copied());
            let next_index = indices.get(pos + 1).copied();
            items.push(self.custom_source_item(
                cfg.clone(),
                index,
                prev_index,
                next_index,
                source,
                weak.clone(),
                cx,
            ));
        }

        SettingPage::new(crate::tr!("settings.nav.custom").into_owned())
            .icon(Icon::new(IconName::SquareTerminal).with_size(px(16.0)))
            .resettable(false)
            .group(SettingGroup::new().items(items))
    }

    #[allow(clippy::too_many_arguments)]
    fn custom_preset_item(
        &self,
        preset: &'static CustomPreset,
        preset_on: bool,
        has_source: bool,
        taskbar: bool,
        endpoint_id: String,
        source_id: String,
        endpoints: Vec<(&'static str, String)>,
        weak: WeakEntity<SettingsView>,
    ) -> SettingItem {
        let item_name = preset.display_name();
        let item_desc = preset.description();
        let keywords = [item_name.clone(), item_desc.clone()];
        let results = Arc::clone(&self.custom_test_results);
        let pending = Arc::clone(&self.custom_test_pending);
        let preset_id = preset.id.to_string();
        SettingItem::render(move |_, window, cx| {
            let name = item_name.clone();
            let desc = item_desc.clone();
            let muted = cx.theme().muted_foreground;
            let preset_id_enable = preset_id.clone();
            let preset_id_taskbar = preset_id.clone();
            let enable_label = crate::tr!(
                "a11y.custom.preset_enable",
                name = name.clone()
            )
            .into_owned();
            let taskbar_label = crate::tr!(
                "a11y.custom.taskbar",
                name = name.clone()
            )
            .into_owned();
            let endpoint_label = crate::tr!(
                "a11y.custom.preset_endpoint",
                name = name.clone()
            )
            .into_owned();
            let test_label = crate::tr!(
                "a11y.custom.preset_test",
                name = name.clone()
            )
            .into_owned();
            let enable_weak = weak.clone();
            let enable_switch = Switch::new(ElementId::from(SharedString::from(format!(
                "custom-preset-enabled-{preset_id}"
            ))))
            .checked(preset_on)
            .accessibility_label(enable_label)
            .on_click(move |checked: &bool, _, cx: &mut App| {
                let pid = preset_id_enable.clone();
                let _ = enable_weak.update(cx, |view, cx| {
                    view.change_custom(cx, |cfg| {
                        cfg.set_preset_enabled(&pid, *checked);
                    });
                });
            });
            let taskbar_weak = weak.clone();
            let taskbar_switch = Switch::new(ElementId::from(SharedString::from(format!(
                "custom-preset-taskbar-{preset_id}"
            ))))
            .checked(taskbar)
            .accessibility_label(taskbar_label)
            .disabled(!has_source)
            .on_click(move |checked: &bool, _, cx: &mut App| {
                let pid = preset_id_taskbar.clone();
                let _ = taskbar_weak.update(cx, |view, cx| {
                    view.change_custom(cx, |cfg| {
                        cfg.set_preset_taskbar(&pid, *checked);
                    });
                });
            });

            // 接口地址下拉选择：切换时按预设定义自动更新 URL 与提取规则
            let labels: Vec<SharedString> = endpoints
                .iter()
                .map(|(_, label)| SharedString::from(label.clone()))
                .collect();
            let labels_init = labels.clone();
            let endpoints_init = endpoints.clone();
            let endpoint_init = endpoint_id.clone();
            let preset_id_select = preset_id.clone();
            let weak_select = weak.clone();
            let select_entity = window.use_keyed_state(
                SharedString::from(format!("custom-preset-endpoint-select-{}", preset.id)),
                cx,
                move |window, cx| {
                    let selected_ix = endpoints_init
                        .iter()
                        .position(|(id, _)| *id == endpoint_init.as_str())
                        .map(IndexPath::new);
                    let state = cx.new(|cx| {
                        SelectState::new(
                            SearchableVec::new(labels_init.clone()),
                            selected_ix,
                            window,
                            cx,
                        )
                    });
                    let endpoints_cb = endpoints_init;
                    let preset_id_cb = preset_id_select;
                    let weak_cb = weak_select;
                    let subscription = cx.subscribe(
                        &state,
                        move |_this,
                              _select,
                              event: &SelectEvent<SearchableVec<SharedString>>,
                              cx| {
                            if let SelectEvent::Confirm(Some(value)) = event {
                                let label = value.to_string();
                                if let Some((endpoint_id, _)) =
                                    endpoints_cb.iter().find(|(_, label_text)| *label_text == label)
                                {
                                    let endpoint_id = (*endpoint_id).to_string();
                                    let preset_id = preset_id_cb.clone();
                                    let _ = weak_cb.update(cx, |view, cx| {
                                        view.change_custom(cx, |cfg| {
                                            cfg.set_preset_endpoint(&preset_id, &endpoint_id);
                                        });
                                    });
                                }
                            }
                        },
                    );
                    CustomPresetSelect {
                        state,
                        _subscription: subscription,
                    }
                },
            );
            let select_state = select_entity.read(cx).state.clone();
            let desired_label = endpoints
                .iter()
                .find(|(id, _)| *id == endpoint_id.as_str())
                .map(|(_, label)| SharedString::from(label.clone()));
            let current_label = select_state
                .read(cx)
                .selected_value()
                .map(|value| SharedString::from(value.to_string()));
            if current_label != desired_label {
                select_state.update(cx, |state, cx| match &desired_label {
                    Some(label) => state.set_selected_value(label, window, cx),
                    None => state.set_selected_index(None, window, cx),
                });
            }
            let select_el = Select::new(&select_state)
                .small()
                .w(px(220.0))
                .accessibility_label(endpoint_label)
                .into_any_element();

            let header = h_flex()
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .flex_wrap()
                .child(
                    v_flex()
                        .min_w(px(0.0))
                        .gap(px(2.0))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(div().text_sm().font_medium().child(name.clone()))
                                .child(
                                    Tag::secondary()
                                        .xsmall()
                                        .child(crate::tr!("settings.custom.preset_tag").into_owned()),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child(desc.clone()),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(12.0))
                        .flex_wrap()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .child(crate::tr!("settings.custom.source_enabled").into_owned()),
                                )
                                .child(enable_switch),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .child(crate::tr!("settings.custom.taskbar").into_owned()),
                                )
                                .child(taskbar_switch),
                        ),
                );

            let mut card = v_flex()
                .w_full()
                .min_w(px(0.0))
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .child(header)
                .child(labeled_row(
                    crate::tr!("settings.custom.preset_endpoint").into_owned(),
                    select_el,
                ));

            let is_pending = pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&source_id);
            let test_weak = weak.clone();
            let test_sid = source_id.clone();
            let test_button = Button::new(ElementId::from(SharedString::from(format!(
                "custom-preset-test-{source_id}"
            ))))
            .small()
            .primary()
            .label(if is_pending {
                crate::tr!("settings.custom.testing").into_owned()
            } else {
                crate::tr!("settings.custom.test_request").into_owned()
            })
            .disabled(is_pending || !has_source)
            .accessibility_label(test_label)
            .on_click(move |_, _, cx| {
                let sid = test_sid.clone();
                let _ = test_weak.update(cx, |view, cx| {
                    view.start_custom_test(&sid, cx);
                });
            });
            card = card.child(h_flex().w_full().justify_end().child(test_button));

            if has_source {
                if is_pending {
                    card = card.child(
                        div()
                            .text_sm()
                            .text_color(muted)
                            .child(crate::tr!("settings.custom.testing").into_owned()),
                    );
                } else if let Some(result) = results
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&source_id)
                    .cloned()
                {
                    let status_text = match result.status_code {
                        Some(code) => crate::tr!(
                            "settings.custom.test_status",
                            status = code.to_string(),
                            elapsed = result.elapsed_ms.to_string()
                        )
                        .into_owned(),
                        None => crate::tr!(
                            "settings.custom.test_status_none",
                            elapsed = result.elapsed_ms.to_string()
                        )
                        .into_owned(),
                    };
                    let mut result_block = v_flex()
                        .w_full()
                        .min_w(px(0.0))
                        .gap(px(4.0))
                        .child(div().text_sm().child(status_text));
                    if let Some(extracted) = result.extracted.as_deref() {
                        result_block = result_block.child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().success)
                                .child(
                                    crate::tr!(
                                        "settings.custom.test_extracted",
                                        value = extracted.to_string()
                                    )
                                    .into_owned(),
                                ),
                        );
                    }
                    if let Some(error) = result.error.as_deref() {
                        result_block = result_block.child(
                            div()
                                .w_full()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_sm()
                                .text_color(cx.theme().danger)
                                .child(
                                    crate::tr!(
                                        "settings.custom.test_error",
                                        error = error.to_string()
                                    )
                                    .into_owned(),
                                ),
                        );
                    }
                    if !result.preview.is_empty() {
                        result_block = result_block.child(
                            div()
                                .w_full()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_sm()
                                .text_color(muted)
                                .child(
                                    crate::tr!(
                                        "settings.custom.test_preview",
                                        preview = result.preview.clone()
                                    )
                                    .into_owned(),
                                ),
                        );
                    }
                    card = card.child(result_block);
                }
            }
            card.into_any_element()
        })
        .keywords(keywords)
    }

    fn custom_source_item(
        &self,
        cfg: CustomConfig,
        index: usize,
        prev_index: Option<usize>,
        next_index: Option<usize>,
        source: CustomSourceConfig,
        weak: WeakEntity<SettingsView>,
        _cx: &mut Context<SettingsView>,
    ) -> SettingItem {
        let item_name = source.display_name();
        let keyword = item_name.clone();
        let results = Arc::clone(&self.custom_test_results);
        let pending = Arc::clone(&self.custom_test_pending);
        let _ = cfg;
        let url_error = self.field_error(
            &ValidatedField::CustomUrl {
                source_id: source.id.clone(),
            }
            .error_key(),
        );
        let jsonpath_error = self.field_error(
            &ValidatedField::CustomJsonPath {
                source_id: source.id.clone(),
            }
            .error_key(),
        );
        let regex_pattern_error = self.field_error(
            &ValidatedField::CustomRegexPattern {
                source_id: source.id.clone(),
            }
            .error_key(),
        );
        let regex_group_error = self.field_error(
            &ValidatedField::CustomRegexGroup {
                source_id: source.id.clone(),
            }
            .error_key(),
        );
        let poll_error = self.field_error(
            &ValidatedField::CustomPollInterval {
                source_id: source.id.clone(),
            }
            .error_key(),
        );
        SettingItem::render(move |_, window, cx| {
            let source_id = source.id.clone();
            let display_name = source.display_name();
            let muted = cx.theme().muted_foreground;
            let enabled = source.enabled;
            let taskbar = source.taskbar;
            let source_id_enabled = source_id.clone();
            let source_id_taskbar = source_id.clone();
            let enabled_label = crate::tr!(
                "a11y.custom.enable",
                name = display_name.clone()
            )
            .into_owned();
            let taskbar_label = crate::tr!(
                "a11y.custom.taskbar",
                name = display_name.clone()
            )
            .into_owned();
            let toggle_weak = weak.clone();
            let taskbar_weak = weak.clone();
            let enabled_switch = Switch::new(ElementId::from(SharedString::from(format!(
                "custom-enabled-{source_id}"
            ))))
            .checked(enabled)
            .accessibility_label(enabled_label)
            .on_click(move |checked: &bool, _, cx: &mut App| {
                let sid = source_id_enabled.clone();
                let _ = toggle_weak.update(cx, |view, cx| {
                    view.change_custom(cx, |cfg| {
                        if let Some(src) = cfg.sources.iter_mut().find(|s| s.id == sid) {
                            src.enabled = *checked;
                        }
                    });
                });
            });
            let taskbar_switch = Switch::new(ElementId::from(SharedString::from(format!(
                "custom-taskbar-{source_id}"
            ))))
            .checked(taskbar)
            .accessibility_label(taskbar_label)
            .on_click(move |checked: &bool, _, cx: &mut App| {
                let sid = source_id_taskbar.clone();
                let _ = taskbar_weak.update(cx, |view, cx| {
                    view.change_custom(cx, |cfg| {
                        if let Some(src) = cfg.sources.iter_mut().find(|s| s.id == sid) {
                            src.taskbar = *checked;
                        }
                    });
                });
            });

            let header = h_flex()
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .flex_wrap()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_wrap()
                        .child(
                            div()
                                .text_sm()
                                .font_medium()
                                .child(display_name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(muted)
                                .child(format!("id: {source_id}")),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(12.0))
                        .flex_wrap()
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .child(crate::tr!("settings.custom.source_enabled").into_owned()),
                                )
                                .child(enabled_switch),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .child(crate::tr!("settings.custom.taskbar").into_owned()),
                                )
                                .child(taskbar_switch),
                        ),
                );

            let mut card = v_flex()
                .w_full()
                .min_w(px(0.0))
                .gap(px(8.0))
                .p(px(10.0))
                .rounded(px(8.0))
                .border_1()
                .border_color(cx.theme().border)
                .child(header);

            // 名称与 URL
            let name_input = bound_custom_input(
                window,
                cx,
                "name".to_string(),
                &source_id,
                source.name.clone(),
                crate::tr!("settings.custom.name").into_owned(),
                weak.clone(),
                |source, value| source.name = value.to_string(),
            );
            card = card.child(labeled_row(
                crate::tr!("settings.custom.name").into_owned(),
                name_input,
            ));
            let url_input = bound_validated_input(
                window,
                cx,
                ValidatedField::CustomUrl {
                    source_id: source_id.clone(),
                },
                source.url.clone(),
                crate::tr!("settings.custom.url").into_owned(),
                None,
                false,
                url_error.clone(),
                weak.clone(),
            );
            card = card.child(labeled_row(
                crate::tr!("settings.custom.url").into_owned(),
                url_input,
            ));

            // Method
            let method_labels: Vec<String> = CustomMethod::ALL
                .iter()
                .map(|method| method.label().to_string())
                .collect();
            let method_selected = CustomMethod::ALL
                .iter()
                .position(|method| *method == source.method);
            let method_title = crate::tr!("settings.custom.method").into_owned();
            let method_weak = weak.clone();
            let method_sid = source_id.clone();
            let method_control = option_button_group(
                "custom-method",
                format!("{} {display_name}", method_title),
                &method_labels,
                method_selected,
                move |ix, cx| {
                    let sid = method_sid.clone();
                    if let Some(method) = CustomMethod::ALL.get(ix).copied() {
                        let _ = method_weak.update(cx, |view, cx| {
                            view.update_custom_source(cx, &sid, |source| {
                                source.method = method;
                            });
                        });
                    }
                },
            );
            card = card.child(labeled_row(method_title, method_control));

            // Auth
            let auth_labels = vec![
                crate::tr!("settings.custom.auth_none").into_owned(),
                crate::tr!("settings.custom.auth_bearer").into_owned(),
                crate::tr!("settings.custom.auth_api_key").into_owned(),
            ];
            let auth_selected = Some(match source.auth {
                CustomAuth::None => 0,
                CustomAuth::Bearer { .. } => 1,
                CustomAuth::ApiKey { .. } => 2,
            });
            let auth_title = crate::tr!("settings.custom.auth").into_owned();
            let auth_weak = weak.clone();
            let auth_sid = source_id.clone();
            let auth_control = option_button_group(
                "custom-auth",
                format!("{} {display_name}", auth_title),
                &auth_labels,
                auth_selected,
                move |ix, cx| {
                    let sid = auth_sid.clone();
                    let _ = auth_weak.update(cx, |view, cx| {
                        view.update_custom_source(cx, &sid, |source| {
                            let old = source.auth.clone();
                            source.auth = match ix {
                                1 => CustomAuth::Bearer {
                                    token: match old {
                                        CustomAuth::Bearer { token } => token,
                                        _ => String::new(),
                                    },
                                },
                                2 => {
                                    let (header_name, value) = match old {
                                        CustomAuth::ApiKey { header_name, value } => {
                                            (header_name, value)
                                        }
                                        _ => ("X-API-Key".to_string(), String::new()),
                                    };
                                    CustomAuth::ApiKey { header_name, value }
                                }
                                _ => CustomAuth::None,
                            };
                        });
                    });
                },
            );
            card = card.child(labeled_row(auth_title, auth_control));
            match &source.auth {
                CustomAuth::Bearer { token } => {
                    let token_input = bound_custom_secret_input(
                        window,
                        cx,
                        "auth-token".to_string(),
                        &source_id,
                        token.clone(),
                        format!("{} {} Token", display_name, crate::tr!("settings.custom.auth_bearer")),
                        weak.clone(),
                        |source, value| {
                            if let CustomAuth::Bearer { token } = &mut source.auth {
                                *token = value.to_string();
                            }
                        },
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.token").into_owned(),
                        token_input,
                    ));
                }
                CustomAuth::ApiKey { header_name, value } => {
                    let hn_input = bound_custom_input(
                        window,
                        cx,
                        "auth-header-name".to_string(),
                        &source_id,
                        header_name.clone(),
                        crate::tr!("settings.custom.api_key_header").into_owned(),
                        weak.clone(),
                        |source, value| {
                            if let CustomAuth::ApiKey { header_name, .. } = &mut source.auth {
                                *header_name = value.to_string();
                            }
                        },
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.api_key_header").into_owned(),
                        hn_input,
                    ));
                    let val_input = bound_custom_secret_input(
                        window,
                        cx,
                        "auth-header-value".to_string(),
                        &source_id,
                        value.clone(),
                        crate::tr!("settings.custom.api_key_value").into_owned(),
                        weak.clone(),
                        |source, value| {
                            if let CustomAuth::ApiKey { value: key_value, .. } = &mut source.auth {
                                *key_value = value.to_string();
                            }
                        },
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.api_key_value").into_owned(),
                        val_input,
                    ));
                }
                CustomAuth::None => {}
            }

            // Headers 列表
            let headers_total = source.headers.len();
            let headers_sid = source_id.clone();
            let headers_weak_add = weak.clone();
            let headers_title = crate::tr!("settings.custom.headers").into_owned();
            let mut headers_block = v_flex()
                .w_full()
                .min_w(px(0.0))
                .gap(px(6.0))
                .child(
                    h_flex()
                        .w_full()
                        .justify_between()
                        .items_center()
                        .child(div().text_sm().child(headers_title.clone()))
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-add-header-{source_id}"
                            ))))
                            .xsmall()
                            .outline()
                            .label(crate::tr!("settings.custom.add_header").into_owned())
                            .accessibility_label(format!(
                                "{} {}",
                                crate::tr!("settings.custom.add_header").into_owned(),
                                display_name
                            ))
                            .on_click(move |_, _, cx| {
                                let sid = headers_sid.clone();
                                let _ = headers_weak_add.update(cx, |view, cx| {
                                    view.update_custom_source(cx, &sid, |source| {
                                        source.headers.push(CustomHeader::default());
                                    });
                                });
                            }),
                        ),
                );
            for (header_index, header) in source.headers.iter().enumerate() {
                let key_input = bound_custom_input(
                    window,
                    cx,
                    format!("hdr-{headers_total}-{header_index}-key"),
                    &source_id,
                    header.key.clone(),
                    format!("{} {display_name} #{} key", headers_title, header_index + 1),
                    weak.clone(),
                    move |source, value| {
                        if let Some(h) = source.headers.get_mut(header_index) {
                            h.key = value.to_string();
                        }
                    },
                );
                let value_input = bound_custom_input(
                    window,
                    cx,
                    format!("hdr-{headers_total}-{header_index}-value"),
                    &source_id,
                    header.value.clone(),
                    format!("{} {display_name} #{} value", headers_title, header_index + 1),
                    weak.clone(),
                    move |source, value| {
                        if let Some(h) = source.headers.get_mut(header_index) {
                            h.value = value.to_string();
                        }
                    },
                );
                let delete_weak = weak.clone();
                let delete_sid = source_id.clone();
                let delete_label = format!(
                    "{} {} #{}",
                    crate::tr!("settings.custom.delete_header").into_owned(),
                    display_name,
                    header_index + 1
                );
                headers_block = headers_block.child(
                    h_flex()
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .gap(px(6.0))
                        .child(div().flex_1().min_w(px(0.0)).child(key_input))
                        .child(div().flex_1().min_w(px(0.0)).child(value_input))
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-del-header-{source_id}-{headers_total}-{header_index}"
                            ))))
                            .xsmall()
                            .outline()
                            .label(crate::tr!("settings.custom.delete").into_owned())
                            .accessibility_label(delete_label)
                            .on_click(move |_, _, cx| {
                                let sid = delete_sid.clone();
                                let _ = delete_weak.update(cx, |view, cx| {
                                    view.update_custom_source(cx, &sid, |source| {
                                        if header_index < source.headers.len() {
                                            source.headers.remove(header_index);
                                        }
                                    });
                                });
                            }),
                        ),
                );
            }
            card = card.child(headers_block);

            // 仅支持请求体的方法（POST/PUT/PATCH）渲染请求体行，GET/DELETE 隐藏以减少冗余高度
            if source.method.supports_body() {
                let body_input = bound_custom_input(
                    window,
                    cx,
                    "body".to_string(),
                    &source_id,
                    source.body.clone(),
                    crate::tr!("settings.custom.body").into_owned(),
                    weak.clone(),
                    |source, value| source.body = value.to_string(),
                );
                card = card.child(labeled_row(
                    crate::tr!("settings.custom.body").into_owned(),
                    body_input,
                ));
            }

            let extractor_labels = vec![
                "JSONPath".to_string(),
                "Regex".to_string(),
            ];
            let extractor_selected = Some(match source.extractor {
                CustomExtractor::JsonPath { .. } => 0,
                CustomExtractor::Regex { .. } => 1,
            });
            let extractor_title = crate::tr!("settings.custom.extractor").into_owned();
            let extractor_weak = weak.clone();
            let extractor_sid = source_id.clone();
            let extractor_control = option_button_group(
                "custom-extractor",
                format!("{} {display_name}", extractor_title),
                &extractor_labels,
                extractor_selected,
                move |ix, cx| {
                    let sid = extractor_sid.clone();
                    let _ = extractor_weak.update(cx, |view, cx| {
                        view.update_custom_source(cx, &sid, |source| {
                            let old = source.extractor.clone();
                            source.extractor = match ix {
                                0 => CustomExtractor::JsonPath {
                                    expression: match old {
                                        CustomExtractor::JsonPath { expression } => expression,
                                        _ => "$".to_string(),
                                    },
                                },
                                _ => CustomExtractor::Regex {
                                    pattern: match old {
                                        CustomExtractor::Regex { pattern, .. } => pattern,
                                        _ => String::new(),
                                    },
                                    group: 1,
                                },
                            };
                        });
                        let reset_sid = sid.clone();
                        view.reset_validated_field(&ValidatedField::CustomJsonPath {
                            source_id: reset_sid.clone(),
                        });
                        view.reset_validated_field(&ValidatedField::CustomRegexPattern {
                            source_id: reset_sid.clone(),
                        });
                        view.reset_validated_field(&ValidatedField::CustomRegexGroup {
                            source_id: reset_sid,
                        });
                    });
                },
            );
            card = card.child(labeled_row(extractor_title, extractor_control));
            match &source.extractor {
                CustomExtractor::JsonPath { expression } => {
                    let expr_input = bound_validated_input(
                        window,
                        cx,
                        ValidatedField::CustomJsonPath {
                            source_id: source_id.clone(),
                        },
                        expression.clone(),
                        crate::tr!("settings.custom.jsonpath_expression").into_owned(),
                        None,
                        false,
                        jsonpath_error.clone(),
                        weak.clone(),
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.jsonpath_expression").into_owned(),
                        expr_input,
                    ));
                }
                CustomExtractor::Regex { pattern, group } => {
                    let pattern_input = bound_validated_input(
                        window,
                        cx,
                        ValidatedField::CustomRegexPattern {
                            source_id: source_id.clone(),
                        },
                        pattern.clone(),
                        crate::tr!("settings.custom.regex_pattern").into_owned(),
                        None,
                        false,
                        regex_pattern_error.clone(),
                        weak.clone(),
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.regex_pattern").into_owned(),
                        pattern_input,
                    ));
                    let group_input = bound_validated_input(
                        window,
                        cx,
                        ValidatedField::CustomRegexGroup {
                            source_id: source_id.clone(),
                        },
                        group.to_string(),
                        crate::tr!("settings.custom.regex_group").into_owned(),
                        None,
                        false,
                        regex_group_error.clone(),
                        weak.clone(),
                    );
                    card = card.child(labeled_row(
                        crate::tr!("settings.custom.regex_group").into_owned(),
                        group_input,
                    ));
                }
            }

            let prefix_input = bound_custom_input(
                window,
                cx,
                "prefix".to_string(),
                &source_id,
                source.prefix.clone(),
                crate::tr!("settings.custom.prefix").into_owned(),
                weak.clone(),
                |source, value| source.prefix = value.to_string(),
            );
            card = card.child(labeled_row(
                crate::tr!("settings.custom.prefix").into_owned(),
                prefix_input,
            ));
            let suffix_input = bound_custom_input(
                window,
                cx,
                "suffix".to_string(),
                &source_id,
                source.suffix.clone(),
                crate::tr!("settings.custom.suffix").into_owned(),
                weak.clone(),
                |source, value| source.suffix = value.to_string(),
            );
            card = card.child(labeled_row(
                crate::tr!("settings.custom.suffix").into_owned(),
                suffix_input,
            ));
            let poll_input = bound_validated_input(
                window,
                cx,
                ValidatedField::CustomPollInterval {
                    source_id: source_id.clone(),
                },
                source.poll_interval_secs.to_string(),
                crate::tr!("settings.custom.poll_interval").into_owned(),
                None,
                false,
                poll_error.clone(),
                weak.clone(),
            );
            card = card.child(labeled_row(
                crate::tr!("settings.custom.poll_interval").into_owned(),
                poll_input,
            ));

            // 操作按钮行：上移/下移/测试请求/删除
            let move_up_label = crate::tr!(
                "a11y.custom.move_up",
                name = display_name.clone()
            )
            .into_owned();
            let move_down_label = crate::tr!(
                "a11y.custom.move_down",
                name = display_name.clone()
            )
            .into_owned();
            let delete_label = crate::tr!(
                "a11y.custom.delete",
                name = display_name.clone()
            )
            .into_owned();
            let test_label = crate::tr!(
                "a11y.custom.test",
                name = display_name.clone()
            )
            .into_owned();

            let up_weak = weak.clone();
            let down_weak = weak.clone();
            let delete_weak = weak.clone();
            let delete_sid = source_id.clone();
            let test_weak = weak.clone();
            let test_sid = source_id.clone();
            let is_pending = pending
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .contains(&source_id);

            let action_row = h_flex()
                .w_full()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .flex_wrap()
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(4.0))
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-up-{source_id}"
                            ))))
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronUp)
                            .disabled(prev_index.is_none())
                            .accessibility_label(move_up_label)
                            .on_click(move |_, _, cx| {
                                let _ = up_weak.update(cx, |view, cx| {
                                    view.change_custom(cx, |cfg| {
                                        if let Some(prev) = prev_index
                                            && prev < cfg.sources.len()
                                            && index < cfg.sources.len()
                                        {
                                            cfg.sources.swap(prev, index);
                                        }
                                    });
                                });
                            }),
                        )
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-down-{source_id}"
                            ))))
                            .xsmall()
                            .ghost()
                            .icon(IconName::ChevronDown)
                            .disabled(next_index.is_none())
                            .accessibility_label(move_down_label)
                            .on_click(move |_, _, cx| {
                                let _ = down_weak.update(cx, |view, cx| {
                                    view.change_custom(cx, |cfg| {
                                        if let Some(next) = next_index
                                            && next < cfg.sources.len()
                                            && index < cfg.sources.len()
                                        {
                                            cfg.sources.swap(index, next);
                                        }
                                    });
                                });
                            }),
                        ),
                )
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-test-{source_id}"
                            ))))
                            .small()
                            .primary()
                            .label(if is_pending {
                                crate::tr!("settings.custom.testing").into_owned()
                            } else {
                                crate::tr!("settings.custom.test_request").into_owned()
                            })
                            .disabled(is_pending)
                            .accessibility_label(test_label)
                            .on_click(move |_, _, cx| {
                                let sid = test_sid.clone();
                                let _ = test_weak.update(cx, |view, cx| {
                                    view.start_custom_test(&sid, cx);
                                });
                            }),
                        )
                        .child(
                            Button::new(ElementId::from(SharedString::from(format!(
                                "custom-delete-{source_id}"
                            ))))
                            .small()
                            .outline()
                            .label(crate::tr!("settings.custom.delete").into_owned())
                            .accessibility_label(delete_label)
                            .on_click(move |_, _, cx| {
                                let _ = delete_weak.update(cx, |view, cx| {
                                    view.reset_custom_source_validation(&delete_sid);
                                    view.change_custom(cx, |cfg| {
                                        if index < cfg.sources.len() {
                                            cfg.sources.remove(index);
                                        }
                                    });
                                });
                            }),
                        ),
                );
            card = card.child(action_row);

            // 测试请求结果展示
            let test_result = results
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&source_id)
                .cloned();
            if is_pending {
                card = card.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(crate::tr!("settings.custom.testing").into_owned()),
                );
            } else if let Some(result) = test_result {
                let status_text = match result.status_code {
                    Some(code) => crate::tr!(
                        "settings.custom.test_status",
                        status = code.to_string(),
                        elapsed = result.elapsed_ms.to_string()
                    )
                    .into_owned(),
                    None => crate::tr!(
                        "settings.custom.test_status_none",
                        elapsed = result.elapsed_ms.to_string()
                    )
                    .into_owned(),
                };
                let mut result_block = v_flex()
                    .w_full()
                    .min_w(px(0.0))
                    .gap(px(4.0))
                    .child(div().text_sm().child(status_text));
                if let Some(extracted) = result.extracted.as_deref() {
                    result_block = result_block.child(
                        div()
                            .text_sm()
                            .text_color(cx.theme().success)
                            .child(
                                crate::tr!(
                                    "settings.custom.test_extracted",
                                    value = extracted.to_string()
                                )
                                .into_owned(),
                            ),
                    );
                }
                if let Some(error) = result.error.as_deref() {
                    result_block = result_block.child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(cx.theme().danger)
                            .child(
                                crate::tr!(
                                    "settings.custom.test_error",
                                    error = error.to_string()
                                )
                                .into_owned(),
                            ),
                    );
                }
                if !result.preview.is_empty() {
                    result_block = result_block.child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(muted)
                            .child(
                                crate::tr!(
                                    "settings.custom.test_preview",
                                    preview = result.preview.clone()
                                )
                                .into_owned(),
                            ),
                    );
                }
                card = card.child(result_block);
            }

            card.into_any_element()
        })
        .keywords([item_name, keyword])
    }
}
