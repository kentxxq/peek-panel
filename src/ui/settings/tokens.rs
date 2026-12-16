use super::*;

impl SettingsView {
    pub(super) fn render_providers(&self, cx: &mut Context<Self>) -> AnyElement {
        let cfg = self.ui_state.config_snapshot();
        let metric_mode = self.ui_state.primary_metric();

        let metric_modes = [
            (PrimaryMetricMode::FiveHour, "5h 窗口", 0),
            (PrimaryMetricMode::Highest, "最高值", 1),
        ];
        let mut metric_group = div().flex().items_center().gap(px(4.0));
        for (mode, label, idx) in metric_modes {
            metric_group = metric_group.child(segment_button(
                ElementId::named_usize("primary-metric", idx),
                label.to_string(),
                metric_mode == mode,
                cx.listener(move |this, _, _, cx| {
                    this.ui_state.set_primary_metric(mode);
                    cx.notify();
                }),
            ));
        }

        let controls = section_card()
            .child(setting_row("默认展示指标", metric_group.into_any_element()))
            .child(row_divider())
            .child(setting_row(
                "额度数据",
                action_button(
                    "btn-refresh-now",
                    "立即刷新",
                    false,
                    cx.listener(|this, _, _, cx| {
                        this.store.trigger_refresh();
                        cx.notify();
                    }),
                ),
            ));
        let snap_map: HashMap<String, QuotaSnapshot> = self
            .store
            .list()
            .into_iter()
            .map(|s| (s.provider_id.clone(), s))
            .collect();

        let mut list = section_card();
        for (idx, provider) in cfg.providers.iter().enumerate() {
            if idx > 0 {
                list = list.child(row_divider());
            }
            list = list.child(self.render_provider_row(idx, provider, snap_map.get(provider.id()), cx));
        }

        section_page("Token 数据", vec![controls.into_any_element(), list.into_any_element()])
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

        let (status_text, status_color) = if !enabled {
            ("已停用", rgb(theme::TEXT_MUTED))
        } else if let Some(snap) = snapshot {
            match &snap.status {
                ProviderStatus::Ok => ("正常", rgb(theme::COLOR_OK)),
                ProviderStatus::AuthMissing => ("未登录", rgb(theme::COLOR_WARN)),
                ProviderStatus::RateLimited => ("429 限流", rgb(theme::COLOR_CRIT)),
                ProviderStatus::Error(_) => ("异常", rgb(theme::COLOR_CRIT)),
            }
        } else {
            ("等待拉取", rgb(theme::TEXT_MUTED))
        };

        let plan_tag = snapshot
            .and_then(|s| s.plan.as_deref())
            .map(|plan| theme::plan_tag(plan, &theme::TextPalette::LIGHT));

        let prev_interval = prev_poll_preset(interval);
        let next_interval = next_poll_preset(interval);
        let id_dec = id.clone();
        let id_inc = id.clone();
        let id_toggle = id.clone();
        let id_pool = id;

        let main_row = div()
            .flex()
            .items_center()
            .justify_between()
            .w_full()
            .min_w(px(0.0))
            .py(px(6.0))
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .min_w(px(0.0))
                    .flex_shrink_1()
                    .child(
                        div()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child(provider.display_name().to_string()),
                    )
                    .when_some(plan_tag, |el, tag| el.child(tag))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(4.0))
                            .bg(rgba(BG_CONTROL))
                            .text_size(px(10.5))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child(provider.kind_label()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(status_color)
                            .child(status_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(12.0))
                    .child(stepper_control(
                        ElementId::named_usize("prov-int-dec", idx),
                        ElementId::named_usize("prov-int-inc", idx),
                        format_interval(interval),
                        prev_interval.is_some(),
                        next_interval.is_some(),
                        cx.listener(move |this, _, _, cx| {
                            if let Some(secs) = prev_interval
                                && this.ui_state.set_provider_poll_interval(&id_dec, secs)
                            {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                        cx.listener(move |this, _, _, cx| {
                            if let Some(secs) = next_interval
                                && this.ui_state.set_provider_poll_interval(&id_inc, secs)
                            {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    ))
                    .child(toggle_switch(
                        ElementId::named_usize("prov-toggle", idx),
                        enabled,
                        cx.listener(move |this, _, _, cx| {
                            if this.ui_state.set_provider_enabled(&id_toggle, !enabled) {
                                this.store.trigger_reload();
                                cx.notify();
                            }
                        }),
                    )),
            );

        let mut container = div()
            .flex()
            .flex_col()
            .w_full()
            .min_w(px(0.0))
            .child(main_row);
        if let ProviderConfig::Agy {
            show_claude_pool, ..
        } = provider
        {
            let show = *show_claude_pool;
            container = container.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(14.0))
                    .pt(px(2.0))
                    .pb(px(6.0))
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
                            .child("Claude/GPT 池子"),
                    )
                    .child(toggle_switch(
                        ElementId::named_usize("prov-agy-claude-pool", idx),
                        show,
                        cx.listener(move |this, _, _, cx| {
                            if this.ui_state.set_agy_show_claude_pool(&id_pool, !show) {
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
