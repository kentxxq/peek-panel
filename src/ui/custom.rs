//! 自定义 HTTP 源在展板/悬停卡片中的展示，以及失败保留旧值与黄色警示三角。

use gpui::{
    AnyElement, FontWeight, IntoElement, div, prelude::*, px, rgb, rgba,
};
use gpui_kit::component::{Icon, IconName, Sizable};

use crate::core::custom::{CustomSnapshot, CustomSourceConfig};
use crate::core::model::ProviderStatus;
use crate::core::scheduler::SnapshotStore;
use crate::ui::theme::{self, ThemePalette};

fn warning_color(palette: &ThemePalette) -> u32 {
    if palette.text.monochrome {
        palette.text.text_secondary
    } else {
        palette.text.color_warn
    }
}

fn warning_icon(palette: &ThemePalette) -> AnyElement {
    Icon::new(IconName::TriangleAlert)
        .with_size(px(11.0))
        .text_color(rgb(warning_color(palette)))
        .into_any_element()
}

pub fn panel_items(
    store: &SnapshotStore,
    palette: &ThemePalette,
    text_only: bool,
    bg_alpha: f32,
) -> Vec<AnyElement> {
    let cfg = store.custom.borrow().clone();
    if !cfg.enabled {
        return Vec::new();
    }
    let snapshots = store.custom_snapshots();
    let mut out = Vec::new();
    for source in cfg.sources.iter().filter(|s| s.enabled) {
        let snapshot = snapshots
            .iter()
            .find(|snap| snap.source_id == source.id)
            .cloned()
            .unwrap_or(CustomSnapshot {
                source_id: source.id.clone(),
                display_name: source.display_name(),
                status: ProviderStatus::Ok,
                value: None,
                updated_at: 0,
            });
        out.push(custom_card(source, &snapshot, palette, text_only, bg_alpha));
    }
    out
}

fn custom_card(
    source: &CustomSourceConfig,
    snapshot: &CustomSnapshot,
    palette: &ThemePalette,
    text_only: bool,
    bg_alpha: f32,
) -> AnyElement {
    let stale = snapshot.has_stale_warning();
    let mut name_row = div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .min_w(px(0.0))
        .overflow_hidden()
        .child(
            div()
                .text_size(px(if text_only { 12.0 } else { 12.5 }))
                .font_weight(if text_only {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(rgb(palette.text.text_primary))
                .child(snapshot.display_name.clone()),
        );
    if stale {
        name_row = name_row.child(warning_icon(palette));
    }

    let mut card = div().flex().flex_col().gap(px(4.0)).w_full().min_w(px(0.0));
    if !text_only {
        card = card
            .p(px(8.0))
            .rounded(px(8.0))
            .bg(theme::with_alpha_scale(rgba(palette.card_bg), bg_alpha))
            .border_1()
            .border_color(theme::with_alpha_scale(rgba(palette.border_subtle), bg_alpha));
    }
    card = card.child(
        div()
            .flex()
            .justify_between()
            .items_center()
            .gap(px(6.0))
            .child(name_row),
    );

    if let Some(value) = snapshot.value.as_deref() {
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.0))
                .text_color(rgb(palette.text.text_primary))
                .child(source.display_text(value)),
        );
    } else if matches!(snapshot.status, ProviderStatus::Ok) {
        card = card.child(
            div()
                .text_size(px(11.5))
                .text_color(rgb(palette.text.text_muted))
                .child("--"),
        );
    } else {
        let (text, color) = match &snapshot.status {
            ProviderStatus::AuthMissing => (
                crate::tr!("status.auth_missing").into_owned(),
                warning_color(palette),
            ),
            ProviderStatus::RateLimited => (
                crate::tr!("status.rate_limited").into_owned(),
                if palette.text.monochrome {
                    palette.text.text_secondary
                } else {
                    palette.text.color_crit
                },
            ),
            ProviderStatus::Error(message) => (
                message.chars().take(40).collect::<String>(),
                if palette.text.monochrome {
                    palette.text.text_secondary
                } else {
                    palette.text.color_crit
                },
            ),
            ProviderStatus::Ok => (String::new(), palette.text.text_muted),
        };
        card = card.child(
            div()
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(11.0))
                .text_color(rgb(color))
                .child(text),
        );
    }
    card.into_any_element()
}


