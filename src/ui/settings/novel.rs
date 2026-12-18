use std::path::PathBuf;

use gpui_kit::component::alert::{Alert, AlertVariant};

use super::*;
use crate::core::novel::{HOTKEY_PRESETS, NovelTaskbarWidthMode, max_font_size_for_lines};

impl SettingsView {
    pub(super) fn change_novel(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut NovelConfig),
    ) {
        let mut novel = self.store.novel.borrow().clone();
        change(&mut novel);
        novel.page_chars = novel.clamped_page_chars();
        novel.auto_turn_secs = novel.clamped_auto_turn_secs();
        novel.clamp_taskbar_layout();
        if let Err(error) = self.ui_state.update_novel_config(novel.clone(), true) {
            self.toast_config_error(error);
        }
        self.store.apply_novel_config(novel);
        cx.notify();
    }

    pub(super) fn set_novel_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let is_txt = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("txt"));
        if !is_txt {
            self.toast_operation_error(crate::tr!("novel.error.not_txt").into_owned());
            cx.notify();
            return;
        }
        let raw = path.to_string_lossy().to_string();
        self.change_novel(cx, |novel| novel.path = raw);
    }

    pub(super) fn begin_novel_import(&mut self, cx: &mut Context<Self>) {
        let prompt = Some(SharedString::from(
            crate::tr!("settings.novel.choose_file").into_owned(),
        ));
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt,
        });
        self.novel_import_task = Some(cx.spawn(async move |this, cx| {
            match receiver.await {
                Ok(Ok(Some(paths))) => {
                    if let Some(path) = paths.into_iter().next() {
                        let _ = this.update(cx, |view, cx| {
                            view.set_novel_path(path, cx);
                        });
                    }
                }
                Ok(Err(err)) => {
                    let message = crate::tr!(
                        "settings.novel.choose_failed",
                        error = err.to_string()
                    )
                    .into_owned();
                    let _ = this.update(cx, |view, cx| {
                        view.toast_operation_error(message);
                        cx.notify();
                    });
                }
                _ => {}
            }
        }));
    }

    pub(super) fn novel_page(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.store.novel.borrow().clone();
        let view = self.store.novel_view();
        let weak = cx.weak_entity();
        let current_auto_chars = view.text.chars().count();
        let taskbar_lines = cfg.clamped_taskbar_lines();
        let taskbar_font_cap = max_font_size_for_lines(taskbar_lines);
        let font_slider = self.novel_taskbar_font_size_slider.clone();
        if (font_slider.read(cx).max_value() - taskbar_font_cap as f32).abs() > 0.01 {
            font_slider.update(cx, |state, cx| {
                state.set_max(taskbar_font_cap as f32, window, cx);
            });
        }
        sync_slider(
            &self.novel_page_chars_slider,
            cfg.clamped_page_chars() as f32,
            window,
            cx,
        );
        sync_slider(
            &font_slider,
            cfg.clamped_taskbar_font_size() as f32,
            window,
            cx,
        );
        sync_slider(
            &self.novel_taskbar_width_slider,
            cfg.clamped_taskbar_width_px() as f32,
            window,
            cx,
        );
        sync_slider(
            &self.novel_auto_turn_secs_slider,
            cfg.clamped_auto_turn_secs() as f32,
            window,
            cx,
        );

        let enabled = cfg.enabled;
        let enabled_weak = weak.clone();
        let enabled_item = SettingItem::new(
            crate::tr!("settings.novel.enabled").into_owned(),
            SettingField::switch(
                move |_| enabled,
                move |checked, cx| {
                    let _ = enabled_weak.update(cx, |view, cx| {
                        view.change_novel(cx, |novel| novel.enabled = checked);
                    });
                },
            ),
        );

        // 文件导入与路径展示
        let path_text = if view.path.trim().is_empty() {
            crate::tr!("common.unconfigured").into_owned()
        } else {
            view.path.clone()
        };
        let view_error = view.error.clone();
        let view_total = view.total_chars;
        let view_offset = view.char_offset;
        let has_path = !view.path.trim().is_empty();
        let open_dir = if has_path {
            PathBuf::from(&view.path).parent().map(PathBuf::from)
        } else {
            None
        };
        let path_weak = weak.clone();
        let path_title = crate::tr!("settings.novel.file").into_owned();
        let path_keyword = path_title.clone();
        let path_item = SettingItem::new(
            path_title,
            SettingField::render(move |_, _, _| {
                let choose_weak = path_weak.clone();
                let choose_label = crate::tr!("settings.novel.choose_file").into_owned();
                let mut column = v_flex()
                    .w_full()
                    .min_w(px(0.0))
                    .gap(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_sm()
                            .child(path_text.clone()),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                Button::new("novel-choose-file")
                                    .small()
                                    .primary()
                                    .label(choose_label.clone())
                                    .accessibility_label(choose_label)
                                    .on_click(move |_, _, cx| {
                                        let _ = choose_weak.update(cx, |view, cx| {
                                            view.begin_novel_import(cx);
                                        });
                                    }),
                            )
                            .when_some(open_dir.clone(), |row, dir| {
                                row.child(
                                    Button::new("novel-open-dir")
                                        .small()
                                        .outline()
                                        .label(
                                            crate::tr!("settings.novel.open_dir").into_owned(),
                                        )
                                        .on_click(move |_, _, _| {
                                            let _ = platform::open_directory(&dir);
                                        }),
                                )
                            }),
                    );
                if let Some(error) = view_error.clone() {
                    column = column.child(
                        Alert::new("novel-file-error", error)
                            .with_variant(AlertVariant::Error)
                            .icon(IconName::CircleX),
                    );
                } else if view_total > 0 {
                    column = column.child(
                        div()
                            .text_sm()
                            .child(crate::tr!(
                                "settings.novel.loaded",
                                chars = view_total.to_string()
                            )
                            .into_owned()),
                    );
                } else if !has_path {
                    column = column.child(
                        div()
                            .text_sm()
                            .child(crate::tr!("settings.novel.no_file_hint").into_owned()),
                    );
                } else {
                    let _ = view_offset;
                }
                column.into_any_element()
            }),
        )
        .keywords([path_keyword]);

        let show_panel = cfg.show_in_panel;
        let show_panel_weak = weak.clone();
        let show_panel_item = SettingItem::new(
            crate::tr!("settings.novel.show_in_panel").into_owned(),
            SettingField::switch(
                move |_| show_panel,
                move |checked, cx| {
                    let _ = show_panel_weak.update(cx, |view, cx| {
                        view.change_novel(cx, |novel| novel.show_in_panel = checked);
                    });
                },
            ),
        );
        let show_taskbar = cfg.show_in_taskbar;
        let show_taskbar_weak = weak.clone();
        let show_taskbar_item = SettingItem::new(
            crate::tr!("settings.novel.show_in_taskbar").into_owned(),
            SettingField::switch(
                move |_| show_taskbar,
                move |checked, cx| {
                    let _ = show_taskbar_weak.update(cx, |view, cx| {
                        view.change_novel(cx, |novel| novel.show_in_taskbar = checked);
                    });
                },
            ),
        );

        let taskbar_layout_enabled = cfg!(target_os = "windows") && cfg.show_in_taskbar;
        let mut taskbar_items: Vec<SettingItem> = Vec::new();
        if taskbar_layout_enabled {
            // 1. 任务栏宽度模式：占满剩余安全空间 / 自定义宽度
            let width_mode_labels = vec![
                crate::tr!("settings.novel.taskbar_width_remaining").into_owned(),
                crate::tr!("settings.novel.taskbar_width_custom").into_owned(),
            ];
            let width_mode_selected = Some(match cfg.taskbar_width_mode {
                NovelTaskbarWidthMode::Remaining => 0,
                NovelTaskbarWidthMode::Custom => 1,
            });
            let width_mode_title = crate::tr!("settings.novel.taskbar_width_mode").into_owned();
            let width_mode_weak = weak.clone();
            let width_mode_item = SettingItem::new(
                width_mode_title.clone(),
                SettingField::render({
                    let group_label = width_mode_title.clone();
                    let weak = width_mode_weak.clone();
                    move |_, _, _| {
                        let weak = weak.clone();
                        option_button_group(
                            "novel-taskbar-width-mode",
                            group_label.clone(),
                            &width_mode_labels,
                            width_mode_selected,
                            move |ix, cx| {
                                let mode = if ix == 0 {
                                    NovelTaskbarWidthMode::Remaining
                                } else {
                                    NovelTaskbarWidthMode::Custom
                                };
                                let _ = weak.update(cx, |view, cx| {
                                    view.change_novel(cx, |novel| {
                                        novel.taskbar_width_mode = mode;
                                    });
                                });
                            },
                        )
                        .into_any_element()
                    }
                }),
            );
            taskbar_items.push(width_mode_item);

            // 2. 自定义宽度值（仅自定义模式展示）
            if cfg.taskbar_width_mode == NovelTaskbarWidthMode::Custom {
                let width_px = cfg.clamped_taskbar_width_px();
                let width_title = crate::tr!("settings.novel.taskbar_width").into_owned();
                let width_value = crate::tr!(
                    "settings.novel.px_value",
                    value = width_px.to_string()
                )
                .into_owned();
                let width_item = SettingItem::new(
                    width_title.clone(),
                    SettingField::render({
                        let slider = self.novel_taskbar_width_slider.clone();
                        move |_, _, _| {
                            slider_control(
                                &slider,
                                width_title.clone(),
                                width_value.clone(),
                                180.0,
                            )
                        }
                    }),
                );
                taskbar_items.push(width_item);
            }

            // 3. 任务栏字体大小（上限由当前行数决定）
            let font_size = cfg.clamped_taskbar_font_size();
            let font_title = crate::tr!("settings.novel.taskbar_font_size").into_owned();
            let font_value = crate::tr!(
                "settings.novel.taskbar_font_value",
                size = font_size.to_string(),
                max = taskbar_font_cap.to_string()
            )
            .into_owned();
            let font_item = SettingItem::new(
                font_title.clone(),
                SettingField::render({
                    let slider = self.novel_taskbar_font_size_slider.clone();
                    move |_, _, _| {
                        slider_control(&slider, font_title.clone(), font_value.clone(), 180.0)
                    }
                }),
            );
            taskbar_items.push(font_item);

            // 4. 任务栏行数（1 / 2 / 3 行，切换时立即联动字号上限并钳制）
            let line_labels: Vec<String> = (1..=3u8)
                .map(|count| {
                    crate::tr!(
                        "settings.novel.taskbar_lines_value",
                        count = count.to_string()
                    )
                    .into_owned()
                })
                .collect();
            let lines_selected = Some(taskbar_lines.saturating_sub(1) as usize);
            let lines_title = crate::tr!("settings.novel.taskbar_lines").into_owned();
            let lines_weak = weak.clone();
            let lines_item = SettingItem::new(
                lines_title.clone(),
                SettingField::render({
                    let group_label = lines_title.clone();
                    let weak = lines_weak.clone();
                    move |_, _, _| {
                        let weak = weak.clone();
                        option_button_group(
                            "novel-taskbar-lines",
                            group_label.clone(),
                            &line_labels,
                            lines_selected,
                            move |ix, cx| {
                                let lines = ((ix + 1).clamp(1, 3)) as u8;
                                let _ = weak.update(cx, |view, cx| {
                                    view.change_novel(cx, |novel| {
                                        novel.set_taskbar_lines(lines);
                                    });
                                });
                            },
                        )
                        .into_any_element()
                    }
                }),
            );
            taskbar_items.push(lines_item);
        }

        // 任务栏开启时每页字数由任务栏宽度/行数/字号自动决定，仅展示只读提示；仅面板模式保留手动每页字数
        let page_chars_item = if taskbar_layout_enabled {
            let page_chars_title = crate::tr!("settings.novel.page_chars").into_owned();
            let auto_hint = crate::tr!(
                "settings.novel.taskbar_auto_chars_hint",
                count = current_auto_chars.to_string()
            )
            .into_owned();
            SettingItem::new(
                page_chars_title,
                SettingField::render(move |_, _, _| {
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_sm()
                        .child(auto_hint.clone())
                        .into_any_element()
                }),
            )
        } else {
            let page_chars = cfg.clamped_page_chars();
            let page_chars_label = crate::tr!("settings.novel.page_chars").into_owned();
            let page_chars_value = crate::tr!(
                "settings.novel.chars_value",
                count = page_chars.to_string()
            )
            .into_owned();
            SettingItem::new(
                page_chars_label.clone(),
                SettingField::render({
                    let slider = self.novel_page_chars_slider.clone();
                    move |_, _, _| {
                        slider_control(
                            &slider,
                            page_chars_label.clone(),
                            page_chars_value.clone(),
                            180.0,
                        )
                    }
                }),
            )
        };

        // 测试/手动翻页按钮（重置自动翻页计时）
        let has_prev = view.has_prev;
        let has_next = view.has_next;
        let store_prev = Arc::clone(&self.store);
        let store_next = Arc::clone(&self.store);
        let turn_weak_prev = weak.clone();
        let turn_weak_next = weak.clone();
        let page_title = crate::tr!("settings.novel.page_turn").into_owned();
        let progress_text = if view_total > 0 {
            crate::tr!(
                "settings.novel.progress",
                offset = view_offset.to_string(),
                total = view_total.to_string()
            )
            .into_owned()
        } else {
            crate::tr!("settings.novel.no_file_hint").into_owned()
        };
        let turn_item = SettingItem::new(
            page_title,
            SettingField::render(move |_, _, _| {
                let prev_label = crate::tr!("settings.novel.prev_page").into_owned();
                let next_label = crate::tr!("settings.novel.next_page").into_owned();
                let prev_a11y = crate::tr!("a11y.novel.prev_page").into_owned();
                let next_a11y = crate::tr!("a11y.novel.next_page").into_owned();
                let prev_weak = turn_weak_prev.clone();
                let next_weak = turn_weak_next.clone();
                let prev_store = Arc::clone(&store_prev);
                let next_store = Arc::clone(&store_next);
                h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.0))
                    .flex_wrap()
                    .child(
                        Button::new("novel-prev-page")
                            .small()
                            .outline()
                            .label(prev_label)
                            .disabled(!cfg.enabled || !has_prev)
                            .accessibility_label(prev_a11y)
                            .on_click(move |_, _, cx| {
                                let _ = prev_store.novel_prev_page();
                                let _ = prev_weak.update(cx, |_view, cx| cx.notify());
                            }),
                    )
                    .child(
                        Button::new("novel-next-page")
                            .small()
                            .outline()
                            .label(next_label)
                            .disabled(!cfg.enabled || !has_next)
                            .accessibility_label(next_a11y)
                            .on_click(move |_, _, cx| {
                                let _ = next_store.novel_next_page();
                                let _ = next_weak.update(cx, |_view, cx| cx.notify());
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .child(progress_text.clone()),
                    )
                    .into_any_element()
            }),
        );

        // 定时自动翻页
        let auto_turn = cfg.auto_turn;
        let auto_turn_weak = weak.clone();
        let auto_turn_item = SettingItem::new(
            crate::tr!("settings.novel.auto_turn").into_owned(),
            SettingField::switch(
                move |_| auto_turn,
                move |checked, cx| {
                    let _ = auto_turn_weak.update(cx, |view, cx| {
                        view.change_novel(cx, |novel| novel.auto_turn = checked);
                    });
                },
            ),
        );
        let auto_secs = cfg.clamped_auto_turn_secs();
        let auto_secs_label = crate::tr!("settings.novel.auto_turn_secs").into_owned();
        let auto_secs_value = crate::tr!(
            "settings.novel.seconds_value",
            secs = auto_secs.to_string()
        )
        .into_owned();
        let auto_secs_item = SettingItem::new(
            auto_secs_label.clone(),
            SettingField::render({
                let slider = self.novel_auto_turn_secs_slider.clone();
                move |_, _, _| {
                    slider_control(&slider, auto_secs_label.clone(), auto_secs_value.clone(), 180.0)
                }
            }),
        );

        // 全局快捷键预设（Alt+- / Alt++ 等）
        let preset_labels: Vec<String> = HOTKEY_PRESETS
            .iter()
            .map(|(prev, next)| format!("{prev} / {next}"))
            .collect();
        let selected_preset = HOTKEY_PRESETS
            .iter()
            .position(|(prev, next)| *prev == cfg.prev_hotkey && *next == cfg.next_hotkey);
        let is_custom_hotkey = selected_preset.is_none();
        let hotkey_title = crate::tr!("settings.novel.hotkey_preset").into_owned();
        let hotkey_weak = weak.clone();
        let hotkey_item = SettingItem::new(
            hotkey_title.clone(),
            SettingField::render({
                let group_label = hotkey_title.clone();
                let weak = hotkey_weak.clone();
                move |_, _, _| {
                    let weak = weak.clone();
                    h_flex()
                        .items_center()
                        .gap(px(8.0))
                        .flex_wrap()
                        .child(option_button_group(
                            "novel-hotkey-preset",
                            group_label.clone(),
                            &preset_labels,
                            selected_preset,
                            move |ix, cx| {
                                if let Some(&(prev, next)) = HOTKEY_PRESETS.get(ix) {
                                    let _ = weak.update(cx, |view, cx| {
                                        view.change_novel(cx, |novel| {
                                            novel.prev_hotkey = prev.to_string();
                                            novel.next_hotkey = next.to_string();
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

        let mut reading_items = vec![show_panel_item, show_taskbar_item];
        reading_items.extend(taskbar_items);
        reading_items.extend([page_chars_item, turn_item, auto_turn_item, auto_secs_item]);

        let mut page = SettingPage::new(crate::tr!("settings.nav.novel").into_owned())
            .icon(Icon::new(IconName::BookOpen).with_size(px(16.0)))
            .resettable(false)
            .groups([
                SettingGroup::new().items([enabled_item, path_item]),
                SettingGroup::new().items(reading_items),
                SettingGroup::new().item(hotkey_item),
            ]);

        // 等宽/标签合并：将路径与失败提示放在同一页内
        let hotkey_status = self.ui_state.hotkey_status();
        if !hotkey_status.warnings.is_empty() {
            let message = hotkey_status.warnings.join("; ");
            page = page.group(
                SettingGroup::new().item(SettingItem::new(
                    crate::tr!("settings.novel.hotkey_status").into_owned(),
                    SettingField::render(move |_, _, _| {
                        Alert::new("novel-hotkey-warning", message.clone())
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
