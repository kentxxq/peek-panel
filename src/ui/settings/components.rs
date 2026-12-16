use super::*;

pub(super) fn section_page(title: &'static str, blocks: Vec<AnyElement>) -> AnyElement {
    let mut col = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .gap(px(14.0))
        .child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(title),
        );
    for b in blocks {
        col = col.child(b);
    }
    col.into_any_element()
}

pub(super) fn section_card() -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w(px(0.0))
        .px(px(14.0))
        .py(px(8.0))
        .rounded(px(10.0))
        .bg(rgba(theme::BG_CARD))
        .border_1()
        .border_color(rgba(theme::BORDER_SUBTLE))
}

pub(super) fn row_divider() -> gpui::Div {
    div()
        .w_full()
        .h(px(1.0))
        .bg(rgba(theme::BORDER_SUBTLE))
}

pub(super) fn setting_row(label: &'static str, control: AnyElement) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .min_w(px(0.0))
        .py(px(8.0))
        .gap(px(12.0))
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(13.0))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(label),
        )
        .child(
            div()
                .min_w(px(0.0))
                .flex_shrink_1()
                .child(control),
        )
        .into_any_element()
}

pub(super) fn disabled_toggle_switch(checked: bool) -> AnyElement {
    div()
        .flex()
        .items_center()
        .w(px(40.0))
        .h(px(22.0))
        .px(px(3.0))
        .rounded(px(11.0))
        .opacity(0.45)
        .when(checked, |el| el.bg(rgb(theme::COLOR_INFO)).justify_end())
        .when(!checked, |el| el.bg(rgba(BG_CONTROL)).justify_start())
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(rgb(theme::TEXT_MUTED)),
        )
        .into_any_element()
}

pub(super) fn toggle_switch(
    id: impl Into<ElementId>,
    checked: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .flex()
        .items_center()
        .w(px(40.0))
        .h(px(22.0))
        .px(px(3.0))
        .rounded(px(11.0))
        .cursor_pointer()
        .when(checked, |el| el.bg(rgb(theme::COLOR_INFO)).justify_end())
        .when(!checked, |el| el.bg(rgba(BG_CONTROL)).justify_start())
        .on_click(on_click)
        .child(
            div()
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(8.0))
                .bg(rgb(theme::TEXT_PRIMARY)),
        )
        .into_any_element()
}

pub(super) fn segment_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .cursor_pointer()
        .text_size(px(12.0))
        .when(selected, |el| {
            el.bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |el| {
            el.bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_SECONDARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
        })
        .on_click(on_click)
        .child(label.into())
        .into_any_element()
}

pub(super) fn segment_status(label: impl Into<SharedString>, selected: bool) -> AnyElement {
    div()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .text_size(px(12.0))
        .when(selected, |el| {
            el.bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        })
        .when(!selected, |el| {
            el.bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_MUTED))
        })
        .child(label.into())
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn stepper_control(
    dec_id: impl Into<ElementId>,
    inc_id: impl Into<ElementId>,
    value: impl Into<SharedString>,
    can_dec: bool,
    can_inc: bool,
    on_dec: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
    on_inc: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let dec = div()
        .id(dec_id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .bg(rgba(BG_CONTROL))
        .text_size(px(13.0))
        .when(can_dec, |el| {
            el.cursor_pointer()
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
                .on_click(on_dec)
        })
        .when(!can_dec, |el| el.text_color(rgb(theme::TEXT_MUTED)))
        .child("-");

    let inc = div()
        .id(inc_id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(24.0))
        .h(px(24.0))
        .rounded(px(5.0))
        .bg(rgba(BG_CONTROL))
        .text_size(px(13.0))
        .when(can_inc, |el| {
            el.cursor_pointer()
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
                .on_click(on_inc)
        })
        .when(!can_inc, |el| el.text_color(rgb(theme::TEXT_MUTED)))
        .child("+");

    div()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(dec)
        .child(
            div()
                .min_w(px(40.0))
                .flex()
                .justify_center()
                .text_size(px(12.0))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .child(value.into()),
        )
        .child(inc)
        .into_any_element()
}

pub(super) fn action_button(
    id: impl Into<ElementId>,
    label: &'static str,
    primary: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    action_button_enabled(id, label, primary, true, on_click)
}

pub(super) fn action_button_enabled(
    id: impl Into<ElementId>,
    label: &'static str,
    primary: bool,
    enabled: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let mut button = div()
        .id(id)
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(6.0))
        .text_size(px(12.0));
    if enabled {
        button = button.cursor_pointer();
        button = if primary {
            button
                .bg(rgb(theme::COLOR_INFO))
                .text_color(rgb(TEXT_ON_ACCENT))
                .font_weight(FontWeight::MEDIUM)
        } else {
            button
                .bg(rgba(BG_CONTROL))
                .text_color(rgb(theme::TEXT_PRIMARY))
                .hover(|s| s.bg(rgba(BG_CONTROL_HOVER)))
        };
        button = button.on_click(on_click);
    } else {
        button = button
            .bg(rgba(BG_CONTROL))
            .text_color(rgb(theme::TEXT_MUTED));
    }
    button.child(label).into_any_element()
}

pub(super) fn prev_poll_preset(current: u64) -> Option<u64> {
    POLL_PRESETS.iter().copied().rev().find(|&v| v < current)
}

pub(super) fn next_poll_preset(current: u64) -> Option<u64> {
    POLL_PRESETS.iter().copied().find(|&v| v > current)
}

pub(super) fn snap_slider_ms(bounds: Bounds<Pixels>, cursor_x: Pixels, max_ms: u64, step_ms: u64) -> u64 {
    let left = f32::from(bounds.origin.x);
    let width = f32::from(bounds.size.width).max(1.0);
    let ratio = ((f32::from(cursor_x) - left) / width).clamp(0.0, 1.0);
    let raw = ratio * max_ms as f32;
    let snapped = ((raw / step_ms as f32).round() as u64) * step_ms;
    snapped.min(max_ms)
}

pub(super) fn format_interval(secs: u64) -> String {
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}
