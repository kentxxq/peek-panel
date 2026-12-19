//! 打工人组件在桌面主展板底部的展示（倒计时、进度百分比、2px 细条与可选今日已赚）。

use gpui::{AnyElement, FontWeight, IntoElement, div, prelude::*, px, relative, rgb, rgba};

use crate::core::work::{WorkConfig, WorkCountdown, WorkSnapshot};
use crate::ui::theme::{self, ThemePalette};

pub fn mode_label(mode: WorkCountdown) -> String {
    match mode {
        WorkCountdown::OffWork => crate::tr!("work.mode.off_work").into_owned(),
        WorkCountdown::Weekend => crate::tr!("work.mode.weekend").into_owned(),
        WorkCountdown::Payday => crate::tr!("work.mode.payday").into_owned(),
        WorkCountdown::Holiday => crate::tr!("work.mode.holiday").into_owned(),
    }
}

/// 主展板底部打工人卡片：倒计时与今日已赚独立展示；纯文字模式隐藏进度细条
pub fn panel_card(
    cfg: &WorkConfig,
    snapshot: Option<&WorkSnapshot>,
    today_earned: Option<f64>,
    palette: &ThemePalette,
    text_only: bool,
    bg_alpha: f32,
) -> AnyElement {
    let show_countdown = cfg.show_in_panel;
    let earned = today_earned.filter(|_| cfg.earned_visible_on_panel());
    if !show_countdown && earned.is_none() {
        return div().into_any_element();
    }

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
            .border_color(theme::with_alpha_scale(
                rgba(palette.border_subtle),
                bg_alpha,
            ));
    }

    if let Some(snapshot) = snapshot.filter(|_| show_countdown) {
        let title = mode_label(snapshot.countdown);
        let percent_text = format!("{:.0}%", snapshot.progress_percent.round());
        let ratio = snapshot.progress_ratio.clamp(0.0, 1.0);
        let row = div()
            .flex()
            .justify_between()
            .items_center()
            .gap(px(6.0))
            .w_full()
            .child(
                div()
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
                            .whitespace_nowrap()
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(palette.text.text_secondary))
                            .whitespace_nowrap()
                            .child(snapshot.text.clone()),
                    ),
            )
            .child(
                div()
                    .flex_shrink_0()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(palette.text.color_info))
                    .child(percent_text),
            );
        card = card.child(row);

        if !text_only {
            card = card.child(
                div()
                    .w_full()
                    .h(px(2.0))
                    .rounded(px(1.0))
                    .overflow_hidden()
                    .bg(theme::with_alpha_scale(rgb(palette.text.text_muted), 0.25))
                    .child(
                        div()
                            .h_full()
                            .w(relative(ratio))
                            .rounded(px(1.0))
                            .bg(rgb(palette.text.color_info)),
                    ),
            );
        }
    }

    if let Some(amount) = earned {
        card = card.child(
            div()
                .flex()
                .justify_between()
                .items_center()
                .gap(px(6.0))
                .w_full()
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(palette.text.text_secondary))
                        .child(crate::tr!("work.earned_label").into_owned()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(palette.text.text_primary))
                        .child(format!("¥{amount:.2}")),
                ),
        );
    }

    card.into_any_element()
}
