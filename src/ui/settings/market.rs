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

fn stock_display_name(stock: &crate::core::market::Stock) -> String {
    if stock.name.trim().is_empty() {
        stock.symbol.clone()
    } else {
        stock.name.clone()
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
        if let Err(error) = self.ui_state.update_market(cfg.clone(), true) {
            self.toast_config_error(error);
        }
        self.store.market.send_replace(cfg);
        cx.notify();
    }

    pub(super) fn market_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.store.market.borrow().clone();
        let weak = cx.weak_entity();

        if !cfg.enabled && !self.search_input.read(cx).value().is_empty() {
            self.search_input.update(cx, |input, cx| {
                input.set_value("", window, cx);
            });
        }

        let enabled = cfg.enabled;
        let enable_weak = weak.clone();
        let enable_item = SettingItem::new(
            crate::tr!("settings.market.enable").into_owned(),
            SettingField::switch(
                move |_| enabled,
                move |checked, cx| {
                    let _ = enable_weak.update(cx, |view, cx| {
                        view.change_market(cx, |c| c.enabled = checked);
                    });
                },
            ),
        );

        let mut market_items = vec![enable_item];
        if cfg.enabled {
            let source_labels = vec![
                crate::tr!("settings.market.source_auto").into_owned(),
                crate::tr!("settings.market.source_tencent").into_owned(),
                crate::tr!("settings.market.source_sina").into_owned(),
            ];
            let source_selected = Some(match cfg.source {
                Source::Auto => 0,
                Source::Tencent => 1,
                Source::Sina => 2,
            });
            let source_title = crate::tr!("settings.market.source").into_owned();
            let source_weak = weak.clone();
            market_items.push(SettingItem::new(
                source_title.clone(),
                SettingField::render({
                    let group_label = source_title.clone();
                    let weak = source_weak.clone();
                    move |_, _, _| {
                        let weak = weak.clone();
                        option_button_group(
                            "market-source",
                            group_label.clone(),
                            &source_labels,
                            source_selected,
                            move |ix, cx| {
                                let source = match ix {
                                    0 => Source::Auto,
                                    1 => Source::Tencent,
                                    _ => Source::Sina,
                                };
                                let _ = weak.update(cx, |view, cx| {
                                    view.change_market(cx, |c| c.source = source);
                                });
                            },
                        )
                        .into_any_element()
                    }
                }),
            ));

            let interval_labels: Vec<String> = INTERVALS
                .iter()
                .map(|&secs| {
                    crate::tr!(
                        "settings.market.interval_secs",
                        secs = secs.to_string()
                    )
                    .into_owned()
                })
                .collect();
            let interval_selected = INTERVALS
                .iter()
                .position(|&secs| secs == cfg.refresh_secs);
            let interval_title = crate::tr!("settings.market.interval").into_owned();
            let interval_weak = weak.clone();
            market_items.push(SettingItem::new(
                interval_title.clone(),
                SettingField::render({
                    let group_label = interval_title.clone();
                    let weak = interval_weak.clone();
                    move |_, _, _| {
                        let weak = weak.clone();
                        option_button_group(
                            "market-refresh-secs",
                            group_label.clone(),
                            &interval_labels,
                            interval_selected,
                            move |ix, cx| {
                                if let Some(&secs) = INTERVALS.get(ix) {
                                    let _ = weak.update(cx, |view, cx| {
                                        view.change_market(cx, |c| c.refresh_secs = secs);
                                    });
                                }
                            },
                        )
                        .into_any_element()
                    }
                }),
            ));

            let color_labels = vec![
                crate::tr!("settings.market.red_up").into_owned(),
                crate::tr!("settings.market.green_up").into_owned(),
            ];
            let color_selected = Some(match cfg.color_scheme {
                Colors::RedUp => 0,
                Colors::GreenUp => 1,
            });
            let color_title = crate::tr!("settings.market.color_scheme").into_owned();
            let color_weak = weak.clone();
            market_items.push(SettingItem::new(
                color_title.clone(),
                SettingField::render({
                    let group_label = color_title.clone();
                    let weak = color_weak.clone();
                    move |_, _, _| {
                        let weak = weak.clone();
                        option_button_group(
                            "market-color-scheme",
                            group_label.clone(),
                            &color_labels,
                            color_selected,
                            move |ix, cx| {
                                let scheme = if ix == 0 {
                                    Colors::RedUp
                                } else {
                                    Colors::GreenUp
                                };
                                let _ = weak.update(cx, |view, cx| {
                                    view.change_market(cx, |c| c.color_scheme = scheme);
                                });
                            },
                        )
                        .into_any_element()
                    }
                }),
            ));

            let show_chart = cfg.show_chart;
            let chart_weak = weak.clone();
            market_items.push(SettingItem::new(
                crate::tr!("settings.market.chart").into_owned(),
                SettingField::switch(
                    move |_| show_chart,
                    move |checked, cx| {
                        let _ = chart_weak.update(cx, |view, cx| {
                            view.change_market(cx, |c| c.show_chart = checked);
                        });
                    },
                ),
            ));

            let refresh_weak = weak.clone();
            market_items.push(SettingItem::new(
                crate::tr!("settings.market.data_group").into_owned(),
                SettingField::render(move |_, _, _| {
                    let weak = refresh_weak.clone();
                    Button::new("market-refresh")
                        .small()
                        .outline()
                        .label(crate::tr!("settings.tokens.refresh_now").into_owned())
                        .on_click(move |_, _, cx| {
                            let _ = weak.update(cx, |view, cx| view.start_market_refresh(cx));
                        })
                        .into_any_element()
                }),
            ));
        }

        // 短页面使用无标题分组保持侧栏一级直达
        let market_group = SettingGroup::new().items(market_items);
        let mut page = SettingPage::new(crate::tr!("settings.nav.market").into_owned())
            .icon(Icon::new(IconName::Globe).with_size(px(16.0)))
            .resettable(false)
            .group(market_group);

        if cfg.enabled {
            let watchlist_title = crate::tr!("settings.market.watchlist").into_owned();
            let search_label = crate::tr!("settings.market.search_stock").into_owned();
            let search_keyword = search_label.clone();
            let watchlist = cfg.watchlist;
            let search_results = self.search_results.clone();
            let search_empty = self.search_empty;
            let search_input = self.search_input.clone();
            let watchlist_weak = weak.clone();
            let watchlist_item = SettingItem::render(move |_, _, cx| {
                let muted = cx.theme().muted_foreground;
                let input = Input::new(&search_input)
                    .prefix(IconName::Search)
                    .cleanable(true)
                    .aria_label(search_label.clone())
                    .w_full();
                let search_form = h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(132.0))
                            .flex_shrink_0()
                            .text_sm()
                            .child(search_label.clone()),
                    )
                    .child(div().flex_1().min_w(px(0.0)).child(input));
                let mut group =
                    v_flex().w_full().min_w(px(0.0)).gap(px(8.0)).child(search_form);
                if search_empty {
                    group = group.child(
                        div()
                            .pl(px(132.0))
                            .text_sm()
                            .text_color(muted)
                            .child(crate::tr!("settings.market.no_match").into_owned()),
                    );
                }
                for (i, item) in search_results
                    .iter()
                    .filter(|s| !watchlist.iter().any(|v| v.symbol == s.symbol))
                    .enumerate()
                {
                    let stock = item.clone();
                    let add_weak = watchlist_weak.clone();
                    let add_label = crate::tr!(
                        "a11y.market.add",
                        name = stock_display_name(item)
                    )
                    .into_owned();
                    group = group.child(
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
                                    .accessibility_label(add_label)
                                    .on_click(move |_, _, cx| {
                                        let stock = stock.clone();
                                        let _ = add_weak.update(cx, |view, cx| {
                                            view.change_market(cx, |c| {
                                                if !c
                                                    .watchlist
                                                    .iter()
                                                    .any(|s| s.symbol == stock.symbol)
                                                {
                                                    c.watchlist.push(stock.clone());
                                                }
                                            });
                                        });
                                    }),
                            ),
                    );
                }

                let len = watchlist.len();
                for (i, stock) in watchlist.iter().enumerate() {
                    let label = format!("{}  {}", stock.name, stock.symbol);
                    let name = stock_display_name(stock);
                    let pinned = stock.taskbar;
                    let drag_label = label.clone();
                    let drop_weak = watchlist_weak.clone();
                    let up_weak = watchlist_weak.clone();
                    let down_weak = watchlist_weak.clone();
                    let pin_weak = watchlist_weak.clone();
                    let delete_weak = watchlist_weak.clone();
                    let move_up_label = crate::tr!(
                        "a11y.market.move_up",
                        name = name.clone()
                    )
                    .into_owned();
                    let move_down_label = crate::tr!(
                        "a11y.market.move_down",
                        name = name.clone()
                    )
                    .into_owned();
                    let pin_label = crate::tr!(
                        "a11y.market.pin_taskbar",
                        name = name.clone()
                    )
                    .into_owned();
                    let delete_label = crate::tr!(
                        "a11y.market.delete",
                        name = name.clone()
                    )
                    .into_owned();

                    let row = h_flex()
                        .id(ElementId::named_usize("stock", i))
                        .w_full()
                        .items_center()
                        .gap(px(8.0))
                        .py(px(4.0))
                        .on_drop(move |from: &usize, _, cx| {
                            let _ = drop_weak.update(cx, |view, cx| {
                                view.change_market(cx, |c| {
                                    if *from < c.watchlist.len() && i < c.watchlist.len() {
                                        let item = c.watchlist.remove(*from);
                                        c.watchlist.insert(i, item);
                                    }
                                });
                            });
                        })
                        .child(
                            div()
                                .id(ElementId::named_usize("drag-stock", i))
                                .flex_1()
                                .min_w(px(0.0))
                                .cursor_move()
                                .child(label)
                                .on_drag(i, move |_, _, _, cx| {
                                    cx.new(|_| DragStock(drag_label.clone()))
                                }),
                        )
                        .child(
                            h_flex()
                                .items_center()
                                .flex_shrink_0()
                                .gap(px(2.0))
                                .child(
                                    Button::new(ElementId::named_usize("stock-up", i))
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::ChevronUp)
                                        .disabled(i == 0)
                                        .accessibility_label(move_up_label)
                                        .on_click(move |_, _, cx| {
                                            let _ = up_weak.update(cx, |view, cx| {
                                                view.change_market(cx, |c| {
                                                    if i > 0 && i < c.watchlist.len() {
                                                        c.watchlist.swap(i - 1, i);
                                                    }
                                                });
                                            });
                                        }),
                                )
                                .child(
                                    Button::new(ElementId::named_usize("stock-down", i))
                                        .xsmall()
                                        .ghost()
                                        .icon(IconName::ChevronDown)
                                        .disabled(i + 1 == len)
                                        .accessibility_label(move_down_label)
                                        .on_click(move |_, _, cx| {
                                            let _ = down_weak.update(cx, |view, cx| {
                                                view.change_market(cx, |c| {
                                                    if i + 1 < c.watchlist.len() {
                                                        c.watchlist.swap(i, i + 1);
                                                    }
                                                });
                                            });
                                        }),
                                ),
                        )
                        .when(cfg!(target_os = "windows"), |row| {
                            row.child(
                                div()
                                    .flex_shrink_0()
                                    .text_sm()
                                    .child(crate::tr!("settings.market.pin_taskbar").into_owned()),
                            )
                            .child(
                                Switch::new(ElementId::named_usize("pin-stock", i))
                                    .checked(pinned)
                                    .accessibility_label(pin_label)
                                    .on_click(move |checked: &bool, _, cx: &mut App| {
                                        let _ = pin_weak.update(cx, |view, cx| {
                                            view.change_market(cx, |c| {
                                                if let Some(s) = c.watchlist.get_mut(i) {
                                                    s.taskbar = *checked;
                                                }
                                            });
                                        });
                                    }),
                            )
                        })
                        .child(
                            Button::new(ElementId::named_usize("delete-stock", i))
                                .small()
                                .outline()
                                .label(crate::tr!("settings.market.delete").into_owned())
                                .accessibility_label(delete_label)
                                .on_click(move |_, _, cx| {
                                    let _ = delete_weak.update(cx, |view, cx| {
                                        view.change_market(cx, |c| {
                                            if i < c.watchlist.len() {
                                                c.watchlist.remove(i);
                                            }
                                        });
                                    });
                                }),
                        );
                    group = group
                        .child(Separator::horizontal().w_full().h(px(1.0)))
                        .child(row);
                }
                group.into_any_element()
            })
            .keywords([watchlist_title.clone(), search_keyword]);
            page = page.group(SettingGroup::new().item(watchlist_item));
        }

        // 主动提醒分组卡片固定位于页面最底部（搜索与自选列表之后）
        page = page.group(self.market_alerts_group(cx));
        page
    }
}
