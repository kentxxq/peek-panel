use std::time::Instant;

use super::*;
#[cfg(target_os = "windows")]
use gpui::{FontWeight, rgb};
use gpui::SharedString;
use super::work::WorkField;

const VALIDATED_INPUT_DEBOUNCE: Duration = Duration::from_millis(350);

/// 需要校验后写回的配置字段；错误 key 同时作为持久化错误表与输入状态 key 的稳定标识
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ValidatedField {
    Work(WorkField),
    ProviderBaseUrl { provider_id: String },
    CustomUrl { source_id: String },
    CustomJsonPath { source_id: String },
    CustomRegexPattern { source_id: String },
    CustomRegexGroup { source_id: String },
    CustomPollInterval { source_id: String },
}

impl ValidatedField {
    pub(super) fn error_key(&self) -> String {
        match self {
            Self::Work(field) => format!("work-{}", field.key()),
            Self::ProviderBaseUrl { provider_id } => format!("provider-{provider_id}-base-url"),
            Self::CustomUrl { source_id } => format!("custom-{source_id}-url"),
            Self::CustomJsonPath { source_id } => format!("custom-{source_id}-jsonpath"),
            Self::CustomRegexPattern { source_id } => format!("custom-{source_id}-regex-pattern"),
            Self::CustomRegexGroup { source_id } => format!("custom-{source_id}-regex-group"),
            Self::CustomPollInterval { source_id } => format!("custom-{source_id}-poll"),
        }
    }
}

/// 单字段错误：输入类错误附带触发校验时的文本，用于输入状态重建或文本变化后隐藏过期红字
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct FieldError {
    pub(super) message: String,
    pub(super) text: Option<String>,
}

pub(super) struct PendingValidatedField {
    pub(super) due: Instant,
    pub(super) field: ValidatedField,
    pub(super) text: String,
}

struct ValidatedInputBinding {
    state: Entity<InputState>,
    _subscription: gpui::Subscription,
}

pub(super) fn inline_error(control: AnyElement, error: Option<String>, cx: &App) -> AnyElement {
    let mut column = v_flex().w_full().min_w(px(0.0)).gap(px(4.0)).child(control);
    if let Some(message) = error.filter(|message| !message.trim().is_empty()) {
        column = column.child(
            div()
                .w_full()
                .min_w(px(0.0))
                .whitespace_normal()
                .text_size(px(12.0))
                .text_color(cx.theme().danger)
                .child(message),
        );
    }
    column.into_any_element()
}

/// 带校验与防抖提交的配置输入：Change 延迟提交，Blur/Enter 立即提交；非法值不写回并显示行内红字
#[allow(clippy::too_many_arguments)]
pub(super) fn bound_validated_input(
    window: &mut Window,
    cx: &mut App,
    field: ValidatedField,
    initial: String,
    aria_label: String,
    placeholder: Option<String>,
    masked: bool,
    error: Option<FieldError>,
    view_weak: WeakEntity<SettingsView>,
) -> AnyElement {
    let key = SharedString::from(format!("validated-input-{}", field.error_key()));
    let field_init = field.clone();
    let binding = window.use_keyed_state(key, cx, move |window, cx| {
        let placeholder = placeholder.filter(|p| !p.is_empty());
        let state = cx.new(|cx| {
            let mut state = InputState::new(window, cx);
            if masked {
                state = state.masked(true);
            }
            if let Some(placeholder) = placeholder {
                state = state.placeholder(placeholder);
            }
            state
        });
        if !initial.is_empty() {
            state.update(cx, |state, cx| {
                state.set_value(initial.clone(), window, cx);
            });
        }
        let weak = view_weak.clone();
        let field_for_sub = field_init;
        let subscription = cx.subscribe(
            &state,
            move |_this: &mut ValidatedInputBinding,
                  input: Entity<InputState>,
                  event: &InputEvent,
                  cx: &mut Context<ValidatedInputBinding>| {
                let field = field_for_sub.clone();
                match event {
                    InputEvent::Change => {
                        let text = input.read(cx).value().to_string();
                        let _ = weak.update(cx, |view, cx| {
                            view.on_validated_field_change(cx, field, text);
                        });
                    }
                    InputEvent::Blur | InputEvent::PressEnter { .. } => {
                        let text = input.read(cx).value().to_string();
                        let _ = weak.update(cx, |view, cx| {
                            view.on_validated_field_commit(cx, field, text);
                        });
                    }
                    _ => {}
                }
            },
        );
        ValidatedInputBinding {
            state,
            _subscription: subscription,
        }
    });
    let state = binding.read(cx).state.clone();
    let mut input = Input::new(&state).aria_label(aria_label);
    if masked {
        input = input.mask_toggle();
    }
    let visible_error = error
        .filter(|error| match error.text.as_deref() {
            Some(expected) => state.read(cx).value().as_ref() == expected,
            None => true,
        })
        .map(|error| error.message);
    inline_error(input.w_full().into_any_element(), visible_error, cx)
}

impl SettingsView {
    pub(super) fn field_error(&self, key: &str) -> Option<FieldError> {
        self.field_errors.get(key).cloned()
    }

    pub(super) fn on_validated_field_change(
        &mut self,
        _cx: &mut Context<Self>,
        field: ValidatedField,
        text: String,
    ) {
        let key = field.error_key();
        self.pending_validated_fields.insert(
            key,
            PendingValidatedField {
                due: Instant::now() + VALIDATED_INPUT_DEBOUNCE,
                field,
                text,
            },
        );
    }

    pub(super) fn on_validated_field_commit(
        &mut self,
        cx: &mut Context<Self>,
        field: ValidatedField,
        text: String,
    ) {
        let key = field.error_key();
        self.pending_validated_fields.remove(&key);
        self.commit_validated_field(field, &text, cx);
    }

    pub(super) fn flush_validated_fields(&mut self, cx: &mut Context<Self>) {
        let now = Instant::now();
        let mut due_keys: Vec<String> = self
            .pending_validated_fields
            .iter()
            .filter(|(_, pending)| pending.due <= now)
            .map(|(key, _)| key.clone())
            .collect();
        due_keys.sort();
        for key in due_keys {
            if let Some(pending) = self.pending_validated_fields.remove(&key) {
                self.commit_validated_field(pending.field, &pending.text, cx);
            }
        }
    }

    pub(super) fn reset_validated_field(&mut self, field: &ValidatedField) {
        let key = field.error_key();
        self.pending_validated_fields.remove(&key);
        self.field_errors.remove(&key);
    }

    pub(super) fn insert_field_error(
        &mut self,
        key: &str,
        message: String,
        text: Option<String>,
    ) {
        self.field_errors.insert(
            key.to_string(),
            FieldError {
                message,
                text,
            },
        );
    }

    fn commit_validated_field(&mut self, field: ValidatedField, text: &str, cx: &mut Context<Self>) {
        let key = field.error_key();
        let result = match field.clone() {
            ValidatedField::Work(field) => self.commit_work_field(cx, field, text),
            ValidatedField::ProviderBaseUrl { provider_id } => {
                self.commit_provider_base_url(cx, &provider_id, text)
            }
            ValidatedField::CustomUrl { source_id } => {
                self.commit_custom_url(cx, &source_id, text)
            }
            ValidatedField::CustomJsonPath { source_id } => {
                self.commit_custom_jsonpath(cx, &source_id, text)
            }
            ValidatedField::CustomRegexPattern { source_id } => {
                self.commit_custom_regex_pattern(cx, &source_id, text)
            }
            ValidatedField::CustomRegexGroup { source_id } => {
                self.commit_custom_regex_group(cx, &source_id, text)
            }
            ValidatedField::CustomPollInterval { source_id } => {
                self.commit_custom_poll_interval(cx, &source_id, text)
            }
        };
        match result {
            Ok(()) => {
                self.field_errors.remove(&key);
                cx.notify();
            }
            Err(message) => {
                self.insert_field_error(&key, message, Some(text.to_string()));
                cx.notify();
            }
        }
    }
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
#[cfg(target_os = "windows")]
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
