use gpui::{
    AnyElement, ElementId, FontWeight, IntoElement, Rgba, div, prelude::*, px, rgb, rgba,
};
use gpui_kit::component::{
    Disableable, Icon, IconName, Selectable, Sizable, Theme, ThemeMode,
    button::{Button, ButtonVariants},
    progress::Progress,
};

use crate::core::app_identity;
use crate::core::custom::CustomSnapshot;
use crate::core::model::{
    PrimaryMetricMode, ProviderStatus, QuotaSnapshot, QuotaWindow, format_reset_countdown,
};

pub const BG_PANEL: u32 = 0x1316_20EB;
pub const BG_CARD: u32 = 0x1C20_30DD;
pub const BORDER_SUBTLE: u32 = 0x333B_57CC;
pub const BORDER_DRAG: u32 = 0x60A5_FAFF;

pub const BG_PANEL_LIGHT: u32 = 0xF1F5_F9EB;
pub const BG_CARD_LIGHT: u32 = 0xFFFF_FFE6;
pub const BORDER_SUBTLE_LIGHT: u32 = 0xCBD5_E1CC;
pub const TOOLTIP_BG_DARK: u32 = 0x1014_20EE;
pub const TOOLTIP_BG_LIGHT: u32 = 0xFFFF_FFF2;

pub const TEXT_PRIMARY: u32 = 0xF1F5F9;
pub const TEXT_SECONDARY: u32 = 0x94A3B8;
pub const TEXT_MUTED: u32 = 0x64748B;

pub const COLOR_OK: u32 = 0x34D399;
pub const COLOR_WARN: u32 = 0xFBBF24;
pub const COLOR_CRIT: u32 = 0xFB7185;
pub const COLOR_INFO: u32 = 0x60A5FA;

/// 文字与状态色板（支持深色底浅色字与浅色桌面高对比深色字）
#[derive(Clone, Copy, Debug)]
pub struct TextPalette {
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub color_ok: u32,
    pub color_warn: u32,
    pub color_crit: u32,
    pub color_info: u32,
    /// 是否已去彩为中性灰阶（纯文字模式）
    pub monochrome: bool,
}

impl TextPalette {
    /// 浅色文字色板（适配深色卡片底与深色桌面）
    pub const LIGHT: Self = Self {
        text_primary: TEXT_PRIMARY,
        text_secondary: TEXT_SECONDARY,
        text_muted: TEXT_MUTED,
        color_ok: COLOR_OK,
        color_warn: COLOR_WARN,
        color_crit: COLOR_CRIT,
        color_info: COLOR_INFO,
        monochrome: false,
    };

    /// 深色文字色板（高对比度色阶，适配浅色桌面透明底）
    pub const DARK: Self = Self {
        text_primary: 0x0F172A,
        text_secondary: 0x334155,
        text_muted: 0x475569,
        color_ok: 0x059669,
        color_warn: 0xB45309,
        color_crit: 0xDC2626,
        color_info: 0x2563EB,
        monochrome: false,
    };

    /// 去彩单色色板：保留当前明暗主题的黑白灰三阶对比度，状态色全部映射为中性色
    pub fn monochrome(&self) -> Self {
        Self {
            color_ok: self.text_primary,
            color_warn: self.text_primary,
            color_crit: self.text_primary,
            color_info: self.text_secondary,
            monochrome: true,
            ..*self
        }
    }

    /// 按已用百分比返回当前色板下的状态色（绿 / 黄 / 红；单色色板统一为主文字色）
    pub fn usage_color(&self, used_percent: f32) -> Rgba {
        if used_percent >= 85.0 {
            rgb(self.color_crit)
        } else if used_percent >= 60.0 {
            rgb(self.color_warn)
        } else {
            rgb(self.color_ok)
        }
    }
}

/// 主展板与悬停卡片共用的浅/深外观调色板（背景、文字、边框、进度、图标与涨跌色）
#[derive(Clone, Copy, Debug)]
pub struct ThemePalette {
    pub panel_bg: u32,
    pub card_bg: u32,
    pub border_subtle: u32,
    pub tooltip_bg: u32,
    pub text: TextPalette,
    pub light_surface: bool,
}

impl ThemePalette {
    pub const DARK: Self = Self {
        panel_bg: BG_PANEL,
        card_bg: BG_CARD,
        border_subtle: BORDER_SUBTLE,
        tooltip_bg: TOOLTIP_BG_DARK,
        text: TextPalette::LIGHT,
        light_surface: false,
    };

    pub const LIGHT: Self = Self {
        panel_bg: BG_PANEL_LIGHT,
        card_bg: BG_CARD_LIGHT,
        border_subtle: BORDER_SUBTLE_LIGHT,
        tooltip_bg: TOOLTIP_BG_LIGHT,
        text: TextPalette::DARK,
        light_surface: true,
    };

    pub fn for_light_surface(light: bool) -> &'static Self {
        if light { &Self::LIGHT } else { &Self::DARK }
    }

    /// 去彩单色调色板（纯文字模式使用，保留当前明暗主题的灰阶对比度）
    pub fn monochrome(&self) -> Self {
        Self {
            text: self.text.monochrome(),
            ..*self
        }
    }

    /// 涨跌色按浅/深背景映射为高对比度色阶
    pub fn stock_color(&self, raw: u32) -> u32 {
        crate::core::taskbar::stock_color_for_theme(raw, self.light_surface)
    }
}

/// 将解析后的应用主题同步到 GPUI Kit 设置页主题（仅在模式变化时重载）
pub fn apply_gpui_theme(light: bool, window: Option<&mut gpui::Window>, cx: &mut gpui::App) {
    let mode = if light {
        ThemeMode::Light
    } else {
        ThemeMode::Dark
    };
    if Theme::global(cx).mode != mode {
        Theme::change(mode, window, cx);
    }
}

/// 同步应用语言到 rust-i18n 与 GPUI Kit 内置组件语言
pub fn apply_language(language: crate::i18n::ResolvedLanguage) {
    crate::i18n::set_active(language);
    gpui_kit::component::set_locale(language.locale_code());
}

/// 按全局主指标策略计算所有数据源的峰值已用百分比（无有效百分比数据时返回 None）
pub fn peak_from_snapshots_opt(snapshots: &[QuotaSnapshot], mode: PrimaryMetricMode) -> Option<f32> {
    let mut peak: Option<f32> = None;
    for snapshot in snapshots {
        if let Some(window) = snapshot.select_primary(mode) {
            peak = Some(peak.map_or(window.used_percent, |cur| cur.max(window.used_percent)));
        }
    }
    peak
}

/// 按全局主指标策略计算所有数据源的峰值已用百分比（无数据时回退 0）
#[allow(dead_code)]
pub fn peak_from_snapshots(snapshots: &[QuotaSnapshot], mode: PrimaryMetricMode) -> f32 {
    peak_from_snapshots_opt(snapshots, mode).unwrap_or(0.0)
}

/// 四源全关闭/无展示项时的居中「暂无内容」占位
pub fn empty_state(palette: &ThemePalette) -> AnyElement {
    div()
        .w_full()
        .h(px(96.0))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(12.0))
        .text_color(rgb(palette.text.text_secondary))
        .child(crate::tr!("common.empty").into_owned())
        .into_any_element()
}

/// 标题栏设置齿轮图标按钮（统一主展板与托盘悬停卡片样式）
pub fn settings_icon_button(
    id: &'static str,
    palette: &ThemePalette,
    interactive: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut button = Button::new(id)
        .ghost()
        .accessibility_label(crate::tr!("tray.open_settings").into_owned())
        .icon(Icon::new(IconName::Settings).with_size(px(12.0)))
        .size(px(20.0))
        .rounded(px(5.0))
        .p_0()
        .text_color(rgb(palette.text.text_secondary));
    if interactive {
        button = button
            .cursor_pointer()
            .on_click(on_click);
    } else {
        button = button.disabled(true).selected(false);
    }
    button.into_any_element()
}

/// 紧凑胶囊徽标共享骨架（dev_badge 与 plan_tag 复用，保持统一尺寸与行高）
fn compact_badge(
    label: impl Into<gpui::SharedString>,
    bg: Rgba,
    text_color: impl Into<gpui::Hsla>,
    weight: FontWeight,
) -> AnyElement {
    div()
        .px(px(4.5))
        .py(px(1.5))
        .rounded(px(4.0))
        .bg(bg)
        .text_size(px(9.5))
        .font_weight(weight)
        .line_height(px(10.0))
        .text_color(text_color)
        .whitespace_nowrap()
        .flex_shrink_0()
        .child(label.into())
        .into_any_element()
}

/// 紧凑 DEV 徽标（跟随文字色板在深浅背景间切换前景色；单色模式改用中性灰阶）
pub fn dev_badge(palette: &TextPalette) -> AnyElement {
    let dark_text = palette.text_primary == TextPalette::DARK.text_primary;
    let (bg, text_color) = if palette.monochrome {
        let bg = if dark_text {
            rgba(0x0F17_2A14)
        } else {
            rgba(0x94A3_B824)
        };
        (bg, rgb(palette.text_secondary))
    } else if dark_text {
        (rgba(0xF59E0B33), rgb(0xB45309))
    } else {
        (rgba(0xF59E0B33), rgb(0xFBBF24))
    };
    compact_badge("DEV", bg, text_color, FontWeight::BOLD)
}

/// 底部最近更新时间戳（存在有效 updated_at > 0 时渲染）
#[allow(dead_code)]
pub fn updated_at_footer(
    snapshots: &[QuotaSnapshot],
    palette: &ThemePalette,
) -> Option<AnyElement> {
    updated_at_footer_with_dev(snapshots, palette, false)
}

/// 兼容旧入口的底部时间戳（不含自定义源）
#[allow(dead_code)]
pub fn updated_at_footer_with_dev(
    snapshots: &[QuotaSnapshot],
    palette: &ThemePalette,
    show_dev_badge: bool,
) -> Option<AnyElement> {
    updated_at_footer_with_custom(snapshots, &[], palette, show_dev_badge)
}

/// 底部最近更新时间戳（合并 Token 与自定义源更新时间，可选同一行内展示 DEV 徽标）
pub fn updated_at_footer_with_custom(
    snapshots: &[QuotaSnapshot],
    custom_snapshots: &[CustomSnapshot],
    palette: &ThemePalette,
    show_dev_badge: bool,
) -> Option<AnyElement> {
    let palette = &palette.text;
    let latest_ts = snapshots
        .iter()
        .map(|s| s.updated_at)
        .chain(custom_snapshots.iter().map(|s| s.updated_at))
        .max()
        .filter(|&t| t > 0)?;
    let dt = chrono::DateTime::from_timestamp(latest_ts, 0)?;
    let local_str = dt
        .with_timezone(&chrono::Local)
        .format("%H:%M:%S")
        .to_string();
    let show_dev = show_dev_badge && app_identity::IS_DEV;
    let mut row = div().flex();
    row = if show_dev {
        row.justify_between()
            .items_center()
            .child(dev_badge(palette))
    } else {
        row.justify_end()
    };
    Some(
        row.child(
            div()
                .text_size(px(10.0))
                .text_color(rgb(palette.text_muted))
                .child(crate::tr!("common.updated_at", time = local_str).into_owned()),
        )
        .into_any_element(),
    )
}

/// 按比例缩放颜色 Alpha 通道
pub fn with_alpha_scale(color: Rgba, scale: f32) -> Rgba {
    Rgba {
        a: (color.a * scale.clamp(0.0, 1.0)).clamp(0.0, 1.0),
        ..color
    }
}

/// 按已用百分比返回默认（浅色字模式）状态色（绿 / 黄 / 红）
#[allow(dead_code)]
pub fn usage_color(used_percent: f32) -> Rgba {
    TextPalette::LIGHT.usage_color(used_percent)
}

/// 精简进度条组件（使用 GPUI Kit 内置 Progress）
pub fn progress_bar(
    id: impl Into<ElementId>,
    used_percent: f32,
    height_px: f32,
    palette: &TextPalette,
    accessibility_label: impl Into<gpui::SharedString>,
) -> AnyElement {
    Progress::new(id)
        .value(used_percent.clamp(0.0, 100.0))
        .color(palette.usage_color(used_percent))
        .with_size(px(height_px))
        .accessibility_label(accessibility_label)
        .into_any_element()
}

/// 订阅套餐类型低侵入中性胶囊标签
pub fn plan_tag(plan: &str, palette: &TextPalette) -> AnyElement {
    let dark_text = palette.text_primary == TextPalette::DARK.text_primary;
    let bg = if dark_text {
        rgba(0x0F17_2A14)
    } else {
        rgba(0x94A3_B824)
    };
    compact_badge(
        plan.to_string(),
        bg,
        rgb(palette.text_secondary),
        FontWeight::MEDIUM,
    )
}

/// 快照是否带有可展示数据（保留旧值或限流快照仍含窗口）
fn has_displayable_data(snap: &QuotaSnapshot) -> bool {
    !snap.windows.is_empty() || snap.primary.is_some()
}

/// 非 Ok 且保留有可展示数据时，以黄色警示图标代替右侧错误文本
fn shows_stale_warning(snap: &QuotaSnapshot) -> bool {
    !matches!(snap.status, ProviderStatus::Ok) && has_displayable_data(snap)
}

fn stale_warning_icon(palette: &TextPalette) -> AnyElement {
    let color = if palette.monochrome {
        palette.text_secondary
    } else {
        palette.color_warn
    };
    Icon::new(IconName::TriangleAlert)
        .with_size(px(11.0))
        .text_color(rgb(color))
        .into_any_element()
}

fn provider_status_badge(snap: &QuotaSnapshot, palette: &TextPalette) -> Option<(String, Rgba)> {
    if shows_stale_warning(snap) {
        return None;
    }
    let warn = rgb(if palette.monochrome {
        palette.text_secondary
    } else {
        palette.color_warn
    });
    let crit = rgb(if palette.monochrome {
        palette.text_secondary
    } else {
        palette.color_crit
    });
    match &snap.status {
        ProviderStatus::Ok => None,
        ProviderStatus::AuthMissing => Some((
            crate::tr!("status.auth_missing").into_owned(),
            warn,
        )),
        ProviderStatus::RateLimited => Some((
            crate::tr!("status.rate_limited").into_owned(),
            crit,
        )),
        ProviderStatus::Error(msg) => {
            let short: String = msg.chars().take(24).collect();
            Some((short, crit))
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum QuotaDisplayPeriod {
    Hour = 0,
    Week = 1,
    Month = 2,
    Unknown = 3,
}

fn contains_hour_marker(text: &str) -> bool {
    text.contains("hour")
        || text.contains("hourly")
        || text.contains("小时")
        || text
            .as_bytes()
            .windows(2)
            .any(|pair| pair[0].is_ascii_digit() && pair[1] == b'h')
}

fn classify_display_period(win: &QuotaWindow) -> QuotaDisplayPeriod {
    if let Some(minutes) = win.window_minutes
        && minutes > 0
    {
        if minutes < 24 * 60 {
            return QuotaDisplayPeriod::Hour;
        }
        if (6 * 24 * 60..=10 * 24 * 60).contains(&minutes) {
            return QuotaDisplayPeriod::Week;
        }
        if minutes >= 28 * 24 * 60 {
            return QuotaDisplayPeriod::Month;
        }
    }
    let id = win.id.to_ascii_lowercase();
    let label = win.label.to_ascii_lowercase();
    let text = format!("{id} {label}");
    if contains_hour_marker(&text) {
        QuotaDisplayPeriod::Hour
    } else if text.contains("week")
        || text.contains("7d")
        || text.contains("7天")
        || text.contains("每周")
        || text.contains('周')
    {
        QuotaDisplayPeriod::Week
    } else if text.contains("month")
        || text.contains("30d")
        || text.contains("31d")
        || text.contains("28d")
        || text.contains('月')
    {
        QuotaDisplayPeriod::Month
    } else {
        QuotaDisplayPeriod::Unknown
    }
}

fn is_agy_snapshot(snap: &QuotaSnapshot) -> bool {
    let id = snap.provider_id.to_ascii_lowercase();
    let name = snap.display_name.to_ascii_lowercase();
    id == "agy"
        || id == "antigravity"
        || id.contains("antigravity")
        || name.contains("antigravity")
        || name.contains("agy")
}

fn agy_pool_key(win: &QuotaWindow) -> &'static str {
    let id = win.id.to_ascii_lowercase();
    let label = win.label.to_ascii_lowercase();
    if id.contains("gemini") || label.contains("gemini") {
        "gemini"
    } else if id.contains("claude")
        || id.contains("gpt")
        || id.starts_with("3p")
        || label.contains("claude")
        || label.contains("gpt")
    {
        "claude_gpt"
    } else {
        "other"
    }
}

/// 仅在展示层稳定排序：Agy 先按池首次出现顺序分组，池内小时 → 周 → 月 → 未知；
/// 其他数据源保持全局小时 → 周 → 月 → 未知。同周期保留原顺序，缺周期不补位。
pub fn ordered_windows_for_display(snap: &QuotaSnapshot) -> Vec<&QuotaWindow> {
    let mut windows: Vec<&QuotaWindow> = snap.windows.iter().collect();
    if is_agy_snapshot(snap) {
        let mut pool_order: Vec<&'static str> = Vec::new();
        for win in &windows {
            let pool = agy_pool_key(win);
            if !pool_order.contains(&pool) {
                pool_order.push(pool);
            }
        }
        windows.sort_by_key(|win| {
            let pool_idx = pool_order
                .iter()
                .position(|pool| *pool == agy_pool_key(win))
                .unwrap_or(usize::MAX);
            (pool_idx, classify_display_period(win))
        });
    } else {
        windows.sort_by_key(|win| classify_display_period(win));
    }
    windows
}

/// 将内置数据源生成的默认窗口标签按当前语言展示，上游自定义标签保持原样
fn localized_window_label(win: &QuotaWindow) -> String {
    match win.label.as_str() {
        "5h 窗口" | "5h window" => crate::tr!("window.five_hour").into_owned(),
        "7d 窗口" | "7d window" => crate::tr!("window.seven_day").into_owned(),
        "每周额度" | "Weekly quota" => crate::tr!("window.weekly_quota").into_owned(),
        "每月额度" | "Monthly quota" => crate::tr!("window.monthly_quota").into_owned(),
        "今日用量" | "Today usage" => crate::tr!("window.today_usage").into_owned(),
        "7d 用量" | "7d usage" => crate::tr!("window.seven_day_usage").into_owned(),
        "API Key 模式" | "API Key mode" => crate::tr!("window.api_key_mode").into_owned(),
        _ => win.label.clone(),
    }
}

fn localized_subtitle(sub: &str) -> String {
    match sub {
        "按量计费无滚动额度" | "Pay-as-you-go, no rolling quota" => {
            crate::tr!("window.api_key_subtitle").into_owned()
        }
        "已限流" | "Rate limited" => {
            crate::tr!("common.rate_limited_subtitle").into_owned()
        }
        _ => {
            if let Some(value) = sub.strip_prefix("剩余 ") {
                return crate::tr!("common.remaining", value = value).into_owned();
            }
            if let Some(value) = sub.strip_prefix("剩 ") {
                return crate::tr!("common.remaining_short", value = value).into_owned();
            }
            if let Some(value) = sub.strip_prefix("Remaining ") {
                return crate::tr!("common.remaining_short", value = value).into_owned();
            }
            sub.to_string()
        }
    }
}

/// 展开态 / 托盘卡片的单个数据源完整区块
pub fn detailed_provider_card(
    snap: &QuotaSnapshot,
    palette: &ThemePalette,
    bg_alpha: f32,
) -> AnyElement {
    let text = &palette.text;
    let status_badge = provider_status_badge(snap, text);
    let mut name_row = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(text.text_primary))
                .child(snap.display_name.clone()),
        );
    if let Some(plan) = snap.plan.as_deref() {
        name_row = name_row.child(plan_tag(plan, text));
    }
    if shows_stale_warning(snap) {
        name_row = name_row.child(stale_warning_icon(text));
    }

    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .bg(with_alpha_scale(rgba(palette.card_bg), bg_alpha))
        .border_1()
        .border_color(with_alpha_scale(rgba(palette.border_subtle), bg_alpha))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(name_row)
                .when_some(status_badge, |el, (text, color)| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(color)
                            .child(text),
                    )
                }),
        );

    if snap.windows.is_empty() {
        if let Some(primary) = &snap.primary {
            card = card.child(window_row(
                primary,
                text,
                format!("{}-primary", snap.provider_id),
                &snap.display_name,
            ));
        } else if matches!(snap.status, ProviderStatus::Ok) {
            card = card.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(text.text_muted))
                    .child(crate::tr!("window.no_available_pool").into_owned()),
            );
        }
    } else {
        for (idx, win) in ordered_windows_for_display(snap).into_iter().enumerate() {
            card = card.child(window_row(
                win,
                text,
                format!("{}-{idx}-{}", snap.provider_id, win.id),
                &snap.display_name,
            ));
        }
    }

    card.into_any_element()
}

/// 展开态纯文字数据源区块（无进度条、无子卡片底色与边框）
pub fn detailed_provider_text_block(snap: &QuotaSnapshot, palette: &ThemePalette) -> AnyElement {
    let text = &palette.text;
    let status_badge = provider_status_badge(snap, text);
    let mut name_row = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(text.text_primary))
                .child(snap.display_name.clone()),
        );
    if let Some(plan) = snap.plan.as_deref() {
        name_row = name_row.child(plan_tag(plan, text));
    }
    if shows_stale_warning(snap) {
        name_row = name_row.child(stale_warning_icon(text));
    }

    let mut block = div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(name_row)
                .when_some(status_badge, |el, (text, color)| {
                    el.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(10.5))
                            .text_color(color)
                            .child(text),
                    )
                }),
        );

    if snap.windows.is_empty() {
        if let Some(primary) = &snap.primary {
            block = block.child(window_text_row(primary, text));
        } else if matches!(snap.status, ProviderStatus::Ok) {
            block = block.child(
                div()
                    .text_size(px(11.0))
                    .text_color(rgb(text.text_muted))
                    .child(crate::tr!("window.no_available_pool").into_owned()),
            );
        }
    } else {
        for win in ordered_windows_for_display(snap) {
            block = block.child(window_text_row(win, text));
        }
    }

    block.into_any_element()
}

fn format_window_meta(win: &QuotaWindow) -> String {
    let countdown = format_reset_countdown(win.reset_at);
    let mut meta = Vec::new();
    if let Some(sub) = &win.subtitle {
        meta.push(localized_subtitle(sub));
    }
    if let Some(cd) = countdown {
        meta.push(cd);
    }
    meta.join(" · ")
}

fn window_row(
    win: &QuotaWindow,
    palette: &TextPalette,
    id: impl Into<ElementId>,
    provider_name: &str,
) -> AnyElement {
    let meta_text = format_window_meta(win);
    let progress_id = id.into();
    let window_label = localized_window_label(win);
    let accessibility_label = format!("{provider_name} {window_label}");

    div()
        .flex()
        .flex_col()
        .gap(px(3.0))
        .child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(palette.text_secondary))
                        .child(window_label),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .when(!meta_text.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(rgb(palette.text_muted))
                                    .child(meta_text),
                            )
                        })
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(palette.usage_color(win.used_percent))
                                .child(format!("{:.0}%", win.used_percent)),
                        ),
                ),
        )
        .child(progress_bar(
            progress_id,
            win.used_percent,
            4.0,
            palette,
            accessibility_label,
        ))
        .into_any_element()
}

fn window_text_row(win: &QuotaWindow, palette: &TextPalette) -> AnyElement {
    let meta_text = format_window_meta(win);

    div()
        .flex()
        .justify_between()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(palette.text_secondary))
                .child(localized_window_label(win)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .when(!meta_text.is_empty(), |el| {
                    el.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(rgb(palette.text_muted))
                            .child(meta_text),
                    )
                })
                .child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.usage_color(win.used_percent))
                        .child(format!("{:.0}%", win.used_percent)),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_palette_monochrome_removes_color_while_keeping_gray_scale() {
        for base in [&ThemePalette::DARK, &ThemePalette::LIGHT] {
            let mono = base.monochrome();
            assert!(mono.text.monochrome);
            assert_eq!(mono.text.text_primary, base.text.text_primary);
            assert_eq!(mono.text.text_secondary, base.text.text_secondary);
            assert_eq!(mono.text.text_muted, base.text.text_muted);
            let neutrals = [
                mono.text.text_primary,
                mono.text.text_secondary,
                mono.text.text_muted,
            ];
            for color in [
                mono.text.color_ok,
                mono.text.color_warn,
                mono.text.color_crit,
                mono.text.color_info,
            ] {
                assert!(neutrals.contains(&color));
            }
            assert_eq!(mono.panel_bg, base.panel_bg);
            assert_eq!(mono.card_bg, base.card_bg);
        }
    }
}
