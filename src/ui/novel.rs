//! 小说阅读在主展板与悬停卡片中的完整展示（自动换行、绝不截断文字）。

use gpui::{AnyElement, IntoElement, div, prelude::*, px, rgb, rgba};

use crate::core::scheduler::SnapshotStore;
use crate::ui::theme::{self, ThemePalette};

pub fn panel_items(
    store: &SnapshotStore,
    palette: &ThemePalette,
    text_only: bool,
    bg_alpha: f32,
) -> Vec<AnyElement> {
    let view = store.novel_view();
    let Some(text) = view.visible_text(false) else {
        return Vec::new();
    };
    let text = text.to_string();

    let mut card = div()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .w_full()
        .min_w(px(0.0));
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
            .w_full()
            .min_w(px(0.0))
            .whitespace_normal()
            .text_size(px(12.5))
            .text_color(rgb(palette.text.text_primary))
            .child(text),
    );
    vec![card.into_any_element()]
}
