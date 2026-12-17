use super::*;
use crate::core::market::{Colors, MarketConfig, Source, INTERVALS};

struct DragStock(String);

impl Render for DragStock {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .bg(cx.theme().popover)
            .text_color(cx.theme().popover_foreground)
            .border_1()
            .border_color(cx.theme().border)
            .rounded(cx.theme().radius)
            .px(px(8.0))
            .py(px(4.0))
            .child(self.0.clone())
    }
}

impl SettingsView {
    fn change_market(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut MarketConfig)) {
        let mut cfg = self.store.market.borrow().clone();
        change(&mut cfg);
        if !cfg.enabled {
            self.search_pending = None;
            self.search_results.clear();
            self.search_empty = false;
        }
        self.ui_state.update_market(cfg.clone(), true);
        self.store.market.send_replace(cfg);
        cx.notify();
    }

    pub(super) fn render_market(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let cfg = self.store.market.borrow().clone();
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let market_group = form_group(
            "group-market-general",
            crate::tr!("settings.market.settings"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.market.enable"),
                    switch_control(
                        "market",
                        cfg.enabled,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.change_market(cx, |c| c.enabled = !c.enabled);
                        }),
                    )
                    .into_any_element(),
                ),
            ],
        );
        if !cfg.enabled {
            if !self.search_input.read(cx).value().is_empty() {
                self.search_input.update(cx, |input, cx| {
                    input.set_value("", window, cx);
                });
            }
            return section_page(crate::tr!("settings.market.page"), vec![market_group]);
        }

        let sources = [Source::Auto, Source::Tencent, Source::Sina];
        let source_selected = sources.iter().position(|&source| source == cfg.source);
        let source_labels = [
            crate::tr!("settings.market.source_auto").into_owned(),
            crate::tr!("settings.market.source_tencent").into_owned(),
            crate::tr!("settings.market.source_sina").into_owned(),
        ];
        let source_group = button_group(
            "market-source",
            &source_labels,
            source_selected,
            cx,
            move |this, ix, cx| {
                let source = sources[ix];
                this.change_market(cx, |c| c.source = source);
            },
        )
        .into_any_element();

        let intervals = INTERVALS;
        let interval_selected = intervals
            .iter()
            .position(|&secs| secs == cfg.refresh_secs);
        let interval_labels: Vec<String> = intervals
            .iter()
            .map(|&secs| {
                crate::tr!("settings.market.interval_secs", secs = secs.to_string()).into_owned()
            })
            .collect();
        let interval_group = button_group(
            "market-refresh-secs",
            &interval_labels,
            interval_selected,
            cx,
            move |this, ix, cx| {
                let secs = intervals[ix];
                this.change_market(cx, |c| c.refresh_secs = secs);
            },
        )
        .into_any_element();

        let color_schemes = [Colors::RedUp, Colors::GreenUp];
        let color_selected = color_schemes
            .iter()
            .position(|&scheme| scheme == cfg.color_scheme);
        let color_labels = [
            crate::tr!("settings.market.red_up").into_owned(),
            crate::tr!("settings.market.green_up").into_owned(),
        ];
        let color_group = button_group(
            "market-color-scheme",
            &color_labels,
            color_selected,
            cx,
            move |this, ix, cx| {
                let scheme = color_schemes[ix];
                this.change_market(cx, |c| c.color_scheme = scheme);
            },
        )
        .into_any_element();

        let market_group = form_group(
            "group-market-general",
            crate::tr!("settings.market.settings"),
            foreground,
            vec![
                field_right(
                    crate::tr!("settings.market.enable"),
                    switch_control(
                        "market",
                        cfg.enabled,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.change_market(cx, |c| c.enabled = !c.enabled);
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(crate::tr!("settings.market.source"), source_group),
                field_right(crate::tr!("settings.market.interval"), interval_group),
                field_right(crate::tr!("settings.market.color_scheme"), color_group),
                field_right(
                    crate::tr!("settings.market.chart"),
                    switch_control(
                        "market-chart",
                        cfg.show_chart,
                        false,
                        cx.listener(|this, _, _, cx| {
                            this.change_market(cx, |c| c.show_chart = !c.show_chart);
                        }),
                    )
                    .into_any_element(),
                ),
                field_right(
                    crate::tr!("settings.market.data_group"),
                    Button::new("market-refresh")
                        .small()
                        .outline()
                        .label(crate::tr!("settings.tokens.refresh_now").into_owned())
                        .on_click(cx.listener(|this, _, _, _| {
                            this.store.market_refresh.notify_one();
                        }))
                        .into_any_element(),
                ),
            ],
        );

        let search_label = crate::tr!("settings.market.search_stock").into_owned();
        let input = Input::new(&self.search_input)
            .prefix(IconName::Search)
            .cleanable(true)
            .aria_label(search_label.clone())
            .w_full();
        let search_form = Form::horizontal()
            .label_width(px(132.0))
            .child(field_full(search_label, input.into_any_element()));

        let mut watchlist_group = group_box(
            "group-market-watchlist",
            crate::tr!("settings.market.watchlist"),
            foreground,
        )
        .child(search_form.into_any_element());
        if self.search_empty {
            watchlist_group = watchlist_group.child(
                div()
                    .pl(px(132.0))
                    .text_sm()
                    .text_color(muted)
                    .child(crate::tr!("settings.market.no_match").into_owned()),
            );
        }
        for (i, item) in self
            .search_results
            .iter()
            .filter(|s| !cfg.watchlist.iter().any(|v| v.symbol == s.symbol))
            .enumerate()
        {
            let stock = item.clone();
            watchlist_group = watchlist_group.child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .gap(px(12.0))
                    .pl(px(132.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .truncate()
                            .text_sm()
                            .child(format!("{}  {}", item.name, item.symbol)),
                    )
                    .child(
                        Button::new(ElementId::named_usize("add-stock", i))
                            .small()
                            .primary()
                            .label(crate::tr!("settings.market.add").into_owned())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.change_market(cx, |c| {
                                    if !c.watchlist.iter().any(|s| s.symbol == stock.symbol) {
                                        c.watchlist.push(stock.clone());
                                    }
                                });
                            })),
                    ),
            );
        }

        for (i, stock) in cfg.watchlist.iter().enumerate() {
            let label = format!("{}  {}", stock.name, stock.symbol);
            let row = h_flex()
                .id(ElementId::named_usize("stock", i))
                .w_full()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .on_drop(cx.listener(move |this, from: &usize, _, cx| {
                    this.change_market(cx, |c| {
                        if *from < c.watchlist.len() && i < c.watchlist.len() {
                            let item = c.watchlist.remove(*from);
                            c.watchlist.insert(i, item);
                        }
                    });
                }))
                .child(
                    div()
                        .id(ElementId::named_usize("drag-stock", i))
                        .flex_1()
                        .min_w(px(0.0))
                        .cursor_move()
                        .child(label.clone())
                        .on_drag(i, move |_, _, _, cx| cx.new(|_| DragStock(label.clone()))),
                )
                .when(cfg!(target_os = "windows"), |row| {
                    row.child(
                        div()
                            .flex_shrink_0()
                            .text_sm()
                            .child(crate::tr!("settings.market.pin_taskbar").into_owned()),
                    )
                    .child(switch_control(
                        ElementId::named_usize("pin-stock", i),
                        stock.taskbar,
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.change_market(cx, |c| {
                                if let Some(s) = c.watchlist.get_mut(i) {
                                    s.taskbar = !s.taskbar;
                                }
                            });
                        }),
                    ))
                })
                .child(
                    Button::new(ElementId::named_usize("delete-stock", i))
                        .small()
                        .outline()
                        .label(crate::tr!("settings.market.delete").into_owned())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.change_market(cx, |c| {
                                if i < c.watchlist.len() {
                                    c.watchlist.remove(i);
                                }
                            });
                        })),
                );
            watchlist_group = watchlist_group
                .child(Separator::horizontal().w_full().h(px(1.0)))
                .child(row);
        }

        section_page(
            crate::tr!("settings.market.page"),
            vec![market_group, watchlist_group.into_any_element()],
        )
    }
}
