use super::*;
use gpui::{FontWeight, SharedString, rgb};

pub(super) fn slider_control(
    state: &Entity<SliderState>,
    accessibility_label: impl Into<SharedString>,
    value_text: String,
    width: f32,
) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .w(px(width))
                .child(Slider::new(state).accessibility_label(accessibility_label.into())),
        )
        .child(
            div()
                .min_w(px(44.0))
                .flex()
                .justify_end()
                .text_size(px(12.0))
                .child(value_text),
        )
        .into_any_element()
}

pub(super) fn sync_slider(
    state: &Entity<SliderState>,
    value: f32,
    window: &mut Window,
    cx: &mut Context<SettingsView>,
) {
    if (state.read(cx).value().end() - value).abs() > 0.01 {
        state.update(cx, |state, cx| state.set_value(value, window, cx));
    }
}

pub(super) fn format_interval(secs: u64) -> String {
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{}m", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// 短单选选项组：基于内置 ButtonGroup/Button，保留原生 Toggle/Invoke 语义并带设置名上下文
pub(super) fn option_button_group<S: AsRef<str>>(
    id: &'static str,
    group_label: impl Into<SharedString>,
    labels: &[S],
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut App) + 'static,
) -> ButtonGroup {
    let group_label: SharedString = group_label.into();
    let group = ButtonGroup::new(id)
        .small()
        .on_click(move |clicks: &Vec<usize>, _window, cx| {
            if let Some(&ix) = clicks.first() {
                on_select(ix, cx);
            }
        });
    labels.iter().enumerate().fold(group, |group, (ix, label)| {
        let opt_label = label.as_ref();
        group.child(
            Button::new(ElementId::named_usize(format!("{id}-opt"), ix))
                .label(opt_label.to_owned())
                .selected(selected == Some(ix))
                .accessibility_label(format!("{group_label}: {opt_label}")),
        )
    })
}

/// 任务栏样式预览选择卡：基于 Button 保留原生可调用与按下/选中无障碍状态
pub(super) fn selectable_card(
    id: impl Into<ElementId>,
    title: String,
    accessibility_label: String,
    selected: bool,
    preview: AnyElement,
    cx: &App,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let title_color = if selected {
        cx.theme().primary
    } else {
        cx.theme().foreground
    };
    let border_color = if selected {
        cx.theme().primary
    } else {
        cx.theme().border
    };
    Button::new(id)
        .ghost()
        .selected(selected)
        .toggled(selected)
        .accessibility_label(accessibility_label)
        .w(px(180.0))
        .h(px(86.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .border_1()
        .border_color(border_color)
        .child(
            v_flex()
                .w_full()
                .gap(px(6.0))
                .child(
                    div()
                        .h(px(48.0))
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .bg(rgb(super::taskbar::PREVIEW_TASKBAR_BG))
                        .overflow_hidden()
                        .child(preview),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(title_color)
                        .child(title),
                ),
        )
        .on_click(on_click)
        .into_any_element()
}
