use super::*;

/// 设置主窗口左侧分组
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SettingsSection {
    General,
    Overlay,
    Taskbar,
    Providers,
    Market,
    About,
}

impl SettingsSection {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Overlay,
        Self::Taskbar,
        Self::Providers,
        Self::Market,
        Self::About,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::General => "常规",
            Self::Overlay => "展板与贴边",
            Self::Providers => "Token 数据",
            Self::Market => "股票行情",
            Self::Taskbar => "Windows 任务栏",
            Self::About => "关于与更新",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::General => "nav-general",
            Self::Overlay => "nav-overlay",
            Self::Providers => "nav-providers",
            Self::Market => "nav-market",
            Self::Taskbar => "nav-taskbar",
            Self::About => "nav-about",
        }
    }
}

impl SettingsView {
    pub(super) fn render_sidebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let update_status = self.update_manager.status();
        let about_dot = matches!(
            update_status.phase,
            UpdatePhase::Available | UpdatePhase::Ready
        ) || (update_status.phase == UpdatePhase::Error
            && update_status.staged_path.is_some());
        // 品牌区：正式版保持单行；DEV 版采用紧凑双行，避免在 164px 侧栏内被挤压截断
        let brand = if app_identity::IS_DEV {
            div()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .flex_col()
                .items_start()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("Peek Panel"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(rgb(theme::TEXT_MUTED))
                                .child(format!("v{CURRENT_VERSION}")),
                        )
                        .child(theme::dev_badge(&theme::TextPalette::LIGHT)),
                )
                .into_any_element()
        } else {
            div()
                .px(px(10.0))
                .py(px(8.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(theme::TEXT_PRIMARY))
                        .child("Peek Panel"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(rgb(theme::TEXT_MUTED))
                        .child(format!("v{CURRENT_VERSION}")),
                )
                .into_any_element()
        };
        let mut nav = div()
            .flex()
            .flex_col()
            .w(px(164.0))
            .h_full()
            .flex_shrink_0()
            .bg(rgb(BG_SIDEBAR))
            .border_r_1()
            .border_color(rgba(theme::BORDER_SUBTLE))
            .p(px(12.0))
            .gap(px(4.0))
            .child(brand);

        for section in SettingsSection::ALL {
            if section == SettingsSection::Taskbar && !cfg!(target_os = "windows") {
                continue;
            }
            if section == SettingsSection::About {
                nav = nav.child(div().flex_1());
            }
            if matches!(section, SettingsSection::General | SettingsSection::Providers) {
                if section == SettingsSection::Providers {
                    nav = nav.child(row_divider());
                }
                let label = if section == SettingsSection::General { "应用设置" } else { "数据源" };
                nav = nav.child(div().p(px(8.0)).text_size(px(11.0))
                    .text_color(rgb(theme::TEXT_SECONDARY)).child(label));
            }
            let active = self.active_section == section;
            let mut content = div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .child(section.label());
            if section == SettingsSection::About && about_dot {
                content = content.child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded(px(3.5))
                        .bg(rgb(theme::COLOR_INFO)),
                );
            }
            let item = div()
                .id(section.id())
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(6.0))
                .cursor_pointer()
                .text_size(px(13.0))
                .when(active, |el| {
                    el.bg(rgba(BG_ACCENT_SOFT))
                        .text_color(rgb(theme::COLOR_INFO))
                        .font_weight(FontWeight::MEDIUM)
                })
                .when(!active, |el| {
                    el.text_color(rgb(theme::TEXT_SECONDARY))
                        .hover(|s| s.bg(rgba(BG_CONTROL)))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.active_section = section;
                    cx.notify();
                }))
                .child(content);
            nav = nav.child(item);
        }

        nav.into_any_element()
    }

}
