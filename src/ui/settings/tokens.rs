use std::collections::HashMap;

use super::*;
use gpui_kit::component::menu::{DropdownMenu, PopupMenu, PopupMenuItem};

impl SettingsView {
    pub(super) fn render_providers(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let foreground = cx.theme().foreground;
        let metric_mode = self.ui_state.primary_metric();
        let metric_modes = [PrimaryMetricMode::FiveHour, PrimaryMetricMode::Highest];
        let metric_selected = metric_modes.iter().position(|&mode| mode == metric_mode);
        let metric_labels = [
            crate::tr!("settings.tokens.metric_five_hour").into_owned(),
            crate::tr!("settings.tokens.metric_highest").into_owned(),
        ];
        let metric_group = button_group(
            "primary-metric",
            &metric_labels,
            metric_selected,
            cx,
            move |this, ix, cx| {
                this.ui_state.set_primary_metric(metric_modes[ix]);
                cx.notify();
            },
        )
        .into_any_element();

        let controls_group = form_group(
            "group-tokens-controls",
            crate::tr!("settings.tokens.controls"),
            foreground,
            vec![
                field_right(crate::tr!("settings.tokens.metric"), metric_group),
                field_right(
                    crate::tr!("settings.tokens.data_group"),
                    Button::new("btn-refresh-now")
                        .small()
                        .outline()
                        .label(crate::tr!("settings.tokens.refresh_now").into_owned())
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.store.trigger_refresh();
                            cx.notify();
                        }))
                        .into_any_element(),
                ),
            ],
        );

        let snap_map: HashMap<String, QuotaSnapshot> = self
            .store
            .list()
            .into_iter()
            .map(|s| (s.provider_id.clone(), s))
            .collect();

        let mut list = group_box(
            "group-tokens-providers",
            crate::tr!("settings.tokens.providers"),
            foreground,
        );
        for (idx, provider) in cfg.providers.iter().enumerate() {
            if idx > 0 {
                list = list.child(Separator::horizontal().w_full().h(px(1.0)));
            }
            list = list.child(self.render_provider_row(idx, provider, snap_map.get(provider.id()), cx));
        }

        section_page(
            crate::tr!("settings.tokens.page"),
            vec![controls_group, list.into_any_element()],
        )
    }

    pub(super) fn render_provider_row(
        &self,
        idx: usize,
        provider: &ProviderConfig,
        snapshot: Option<&QuotaSnapshot>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = provider.id().to_string();
        let enabled = provider.enabled();
        let interval = provider.poll_interval_secs();

        let status_tag = if !enabled {
            Tag::secondary()
                .xsmall()
                .child(crate::tr!("status.disabled").into_owned())
        } else if let Some(snap) = snapshot {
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

        let plan_tag = snapshot
            .and_then(|s| s.plan.clone())
            .map(|plan| Tag::secondary().xsmall().child(plan).into_any_element());

        let id_toggle = id.clone();
        let id_pool = id.clone();
        let id_poll = id.clone();
        let ui_state = Arc::clone(&self.ui_state);
        let store = Arc::clone(&self.store);

        let poll_button = Button::new(ElementId::named_usize("prov-int", idx))
            .small()
            .outline()
            .label(format_interval(interval))
            .dropdown_caret(true)
            .dropdown_menu(move |menu: PopupMenu, _window, _cx| {
                POLL_PRESETS.iter().fold(menu, |menu, &secs| {
                    let ui_state = Arc::clone(&ui_state);
                    let store = Arc::clone(&store);
                    let provider_id = id_poll.clone();
                    menu.item(
                        PopupMenuItem::new(format_interval(secs))
                            .checked(secs == interval)
                            .on_click(move |_, _, _| {
                                if ui_state.set_provider_poll_interval(&provider_id, secs) {
                                    store.trigger_reload();
                                }
                            }),
                    )
                })
            })
            .into_any_element();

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
                            .child(provider.display_name().to_string()),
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
                    .child(switch_control(
                        ElementId::named_usize("prov-toggle", idx),
                        enabled,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            if this.ui_state.set_provider_enabled(&id_toggle, !enabled) {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    )),
            );

        let mut container = v_flex().w_full().min_w(px(0.0)).child(main_row);
        if let ProviderConfig::Agy {
            show_claude_pool, ..
        } = provider
        {
            let show = *show_claude_pool;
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
                            .text_color(cx.theme().muted_foreground)
                            .child(crate::tr!("settings.tokens.agy_claude_pool").into_owned()),
                    )
                    .child(switch_control(
                        ElementId::named_usize("prov-agy-claude-pool", idx),
                        show,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            if this
                                .ui_state
                                .set_agy_show_claude_pool(&id_pool, !show)
                            {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    )),
            );
        }

        container.into_any_element()
    }
}
