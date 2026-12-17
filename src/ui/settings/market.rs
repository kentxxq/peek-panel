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
            "行情设置",
            foreground,
            vec![
                field_right(
                    "启用行情",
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
            return section_page("股票行情", vec![market_group]);
        }

        let sources = [Source::Auto, Source::Tencent, Source::Sina];
        let source_selected = sources.iter().position(|&source| source == cfg.source);
        let source_group = button_group(
            "market-source",
            &["自动", "腾讯", "新浪"],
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
        let interval_group = button_group(
            "market-refresh-secs",
            &["5 秒", "10 秒", "15 秒", "30 秒", "60 秒"],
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
        let color_group = button_group(
            "market-color-scheme",
            &["红涨绿跌", "绿涨红跌"],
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
            "行情设置",
            foreground,
            vec![
                field_right(
                    "启用行情",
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
                field_right("报价源", source_group),
                field_right("刷新间隔", interval_group),
                field_right("涨跌颜色", color_group),
                field_right(
                    "分时图",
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
                    "行情数据",
                    Button::new("market-refresh")
                        .small()
                        .outline()
                        .label("立即刷新")
                        .on_click(cx.listener(|this, _, _, _| {
                            this.store.market_refresh.notify_one();
                        }))
                        .into_any_element(),
                ),
            ],
        );

        let input = Input::new(&self.search_input)
            .prefix(IconName::Search)
            .cleanable(true)
            .aria_label("搜索股票")
            .w_full();
        let search_form = Form::horizontal()
            .label_width(px(132.0))
            .child(field_full("搜索股票", input.into_any_element()));

        let mut watchlist_group = group_box("group-market-watchlist", "自选管理", foreground)
            .child(search_form.into_any_element());
        if self.search_empty {
            watchlist_group = watchlist_group.child(
                div()
                    .pl(px(132.0))
                    .text_sm()
                    .text_color(muted)
                    .child("未找到匹配股票"),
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
                            .label("添加")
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
                            .child("任务栏置顶"),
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
                        .label("删除")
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
            "股票行情",
            vec![market_group, watchlist_group.into_any_element()],
        )
    }
}
