use super::*;

const APP_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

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

    fn label(self) -> String {
        match self {
            Self::General => crate::tr!("settings.nav.general").into_owned(),
            Self::Overlay => crate::tr!("settings.nav.overlay").into_owned(),
            Self::Providers => crate::tr!("settings.nav.providers").into_owned(),
            Self::Market => crate::tr!("settings.nav.market").into_owned(),
            Self::Taskbar => crate::tr!("settings.nav.taskbar").into_owned(),
            Self::About => crate::tr!("settings.nav.about").into_owned(),
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::General => IconName::Settings2,
            Self::Overlay => IconName::LayoutDashboard,
            Self::Taskbar => IconName::PanelBottom,
            Self::Providers => IconName::ChartPie,
            Self::Market => IconName::Globe,
            Self::About => IconName::Info,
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

fn sidebar_menu_item(
    section: SettingsSection,
    active: bool,
    dot: bool,
    cx: &mut Context<SettingsView>,
) -> SidebarMenuItem {
    let item = SidebarMenuItem::new(section.label())
        .id(section.id())
        .icon(Icon::new(section.icon()).with_size(px(16.0)))
        .active(active)
        .min_h(px(36.0));
    let item = if dot {
        item.suffix(|_, cx| {
            div()
                .size(px(7.0))
                .rounded(px(3.5))
                .bg(cx.theme().primary)
                .into_any_element()
        })
    } else {
        item
    };
    item.on_click(cx.listener(move |this, _, _, cx| {
        this.switch_section(section, cx);
    }))
}

impl SettingsView {
    pub(super) fn render_sidebar(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let update_status = self.update_manager.status();
        let about_dot = matches!(
            update_status.phase,
            UpdatePhase::Available | UpdatePhase::Ready
        ) || (update_status.phase == UpdatePhase::Error
            && update_status.staged_path.is_some());
        let active = self.active_section;
        let sidebar_fg = cx.theme().sidebar_foreground;
        let muted_fg = cx.theme().muted_foreground;
        let separator_color = cx.theme().sidebar_border;

        let mut version_row = h_flex().items_center().gap(px(5.0)).child(
            div()
                .text_xs()
                .text_color(muted_fg)
                .child(format!("v{CURRENT_VERSION}")),
        );
        if app_identity::IS_DEV {
            version_row = version_row.child(
                Tag::warning()
                    .xsmall()
                    .rounded_full()
                    .child("DEV"),
            );
        }

        let brand = h_flex()
            .w_full()
            .items_center()
            .gap(px(8.0))
            .child(
                gpui::img(std::sync::Arc::new(gpui::Image::from_bytes(
                    gpui::ImageFormat::Png,
                    APP_ICON_PNG.to_vec(),
                )))
                .size(px(20.0))
                .flex_shrink_0(),
            )
            .child(
                v_flex()
                    .min_w(px(0.0))
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_sm()
                            .font_semibold()
                            .text_color(sidebar_fg)
                            .child("Peek Panel"),
                    )
                    .child(version_row),
            )
            .into_any_element();

        let mut top_items = Vec::new();
        for section in SettingsSection::ALL {
            if matches!(
                section,
                SettingsSection::Providers | SettingsSection::Market | SettingsSection::About
            ) {
                continue;
            }
            if section == SettingsSection::Taskbar && !cfg!(target_os = "windows") {
                continue;
            }
            top_items.push(sidebar_menu_item(
                section,
                section == active,
                false,
                cx,
            ));
        }
        let mut bottom_items = Vec::new();
        for section in [SettingsSection::Providers, SettingsSection::Market] {
            bottom_items.push(sidebar_menu_item(
                section,
                section == active,
                false,
                cx,
            ));
        }
        let about_item = sidebar_menu_item(
            SettingsSection::About,
            active == SettingsSection::About,
            about_dot,
            cx,
        );

        let footer = div()
            .w_full()
            .child(SidebarMenu::new().w_full().child(about_item).render(
                "sidebar-about-menu",
                window,
                cx,
            ))
            .into_any_element();

        Sidebar::new("settings-sidebar")
            .w(px(180.0))
            .collapsible(false)
            .collapsed(false)
            .header(brand)
            .footer(footer)
            .child(SidebarMenu::new().w_full().children(top_items))
            .child(
                SidebarMenu::new()
                    .w_full()
                    .mt(px(4.0))
                    .pt(px(14.0))
                    .border_t_1()
                    .border_color(separator_color)
                    .children(bottom_items),
            )
            .into_any_element()
    }
}
