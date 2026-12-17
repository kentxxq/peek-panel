use super::*;
use gpui::{Hsla, SharedString};

pub(super) fn section_page(
    title: impl Into<SharedString>,
    blocks: Vec<AnyElement>,
) -> AnyElement {
    let mut col = v_flex()
        .w_full()
        .min_w(px(0.0))
        .gap(px(14.0))
        .child(div().text_lg().font_semibold().child(title.into()));
    for block in blocks {
        col = col.child(block);
    }
    col.into_any_element()
}

pub(super) fn group_box(
    id: &'static str,
    title: impl Into<SharedString>,
    foreground: Hsla,
) -> GroupBox {
    GroupBox::new()
        .id(id)
        .fill()
        .title(
            div()
                .text_sm()
                .font_semibold()
                .text_color(foreground)
                .child(title.into()),
        )
}

pub(super) fn form_group(
    id: &'static str,
    title: impl Into<SharedString>,
    foreground: Hsla,
    fields: Vec<Field>,
) -> AnyElement {
    group_box(id, title, foreground)
        .child(
            Form::horizontal()
                .label_width(px(132.0))
                .children(fields),
        )
        .into_any_element()
}

pub(super) fn field_right(label: impl Into<SharedString>, control: AnyElement) -> Field {
    Field::new()
        .label(label.into())
        .items_center()
        .child(div().flex().w_full().justify_end().child(control))
}

pub(super) fn field_full(label: impl Into<SharedString>, control: AnyElement) -> Field {
    Field::new()
        .label(label.into())
        .child(div().w_full().child(control))
}

pub(super) fn switch_control(
    id: impl Into<ElementId>,
    checked: bool,
    disabled: bool,
    on_click: impl Fn(&bool, &mut Window, &mut gpui::App) + 'static,
) -> Switch {
    Switch::new(id)
        .checked(checked)
        .disabled(disabled)
        .on_click(on_click)
}

pub(super) fn button_group<S: AsRef<str>>(
    id: &'static str,
    labels: &[S],
    selected: Option<usize>,
    cx: &mut Context<SettingsView>,
    on_change: impl Fn(&mut SettingsView, usize, &mut Context<SettingsView>) + 'static,
) -> ButtonGroup {
    let group = ButtonGroup::new(id)
        .small()
        .on_click(cx.listener(
            move |this, clicks: &Vec<usize>, _window, cx| {
                if let Some(&ix) = clicks.first() {
                    on_change(this, ix, cx);
                }
            },
        ));
    labels
        .iter()
        .enumerate()
        .fold(group, |group, (ix, label)| {
            group.child(
                Button::new(ElementId::named_usize(format!("{id}-opt"), ix))
                    .label(label.as_ref().to_owned())
                    .selected(selected == Some(ix)),
            )
        })
}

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
