use super::*;
use crate::core::work::{self, WorkConfig, WorkCountdown, WorkDivisorMode};

const WORK_LUNCH_TOGGLE_ERROR: &str = "work-lunch-toggle";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WorkField {
    Start,
    End,
    LunchStart,
    LunchEnd,
    Payday,
    Salary,
    FixedWorkdays,
}

impl WorkField {
    pub(super) fn key(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::End => "end",
            Self::LunchStart => "lunch-start",
            Self::LunchEnd => "lunch-end",
            Self::Payday => "payday",
            Self::Salary => "salary",
            Self::FixedWorkdays => "fixed-workdays",
        }
    }
}

#[derive(Clone, Copy)]
enum WorkToggle {
    ShowPanel,
    ShowTaskbar,
    Lunch,
    Earned,
}

fn parse_time_text(text: &str) -> Result<u16, String> {
    work::parse_hhmm(text).ok_or_else(|| crate::tr!("settings.work.error_time").into_owned())
}

/// 校验当前配置的排班完整性；午休相关约束仅在启用午休时生效
fn validate_schedule(cfg: &WorkConfig) -> Result<(), String> {
    let start = parse_time_text(&cfg.work_start)?;
    let end = parse_time_text(&cfg.work_end)?;
    if start >= end {
        return Err(crate::tr!("settings.work.error_work_order").into_owned());
    }
    if cfg.lunch_enabled {
        let lunch_start = parse_time_text(&cfg.lunch_start)?;
        let lunch_end = parse_time_text(&cfg.lunch_end)?;
        if lunch_start >= lunch_end {
            return Err(crate::tr!("settings.work.error_lunch_order").into_owned());
        }
        if lunch_start < start || lunch_end > end {
            return Err(crate::tr!("settings.work.error_lunch_within_work").into_owned());
        }
        if end - start <= lunch_end - lunch_start {
            return Err(crate::tr!("settings.work.error_effective_zero").into_owned());
        }
    }
    Ok(())
}

fn lunch_config_error(cfg: &WorkConfig) -> Option<String> {
    let mut candidate = cfg.clone();
    candidate.lunch_enabled = true;
    validate_schedule(&candidate).err()
}

fn apply_work_toggle(cfg: &mut WorkConfig, toggle: WorkToggle, checked: bool) {
    match toggle {
        WorkToggle::ShowPanel => cfg.show_in_panel = checked,
        WorkToggle::ShowTaskbar => cfg.show_in_taskbar = checked,
        WorkToggle::Lunch => cfg.lunch_enabled = checked,
        WorkToggle::Earned => {
            cfg.show_today_earned = checked && cfg.effective_salary().is_some();
        }
    }
}

fn work_row(label: String, control: impl IntoElement) -> AnyElement {
    h_flex()
        .w_full()
        .min_w(px(0.0))
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(168.0))
                .flex_shrink_0()
                .text_sm()
                .child(label),
        )
        .child(div().flex_1().min_w(px(0.0)).child(control))
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn work_input_item(
    key: &'static str,
    field: WorkField,
    title: String,
    initial: String,
    masked: bool,
    error: Option<FieldError>,
    weak: WeakEntity<SettingsView>,
) -> SettingItem {
    let aria = title.clone();
    let label = title.clone();
    SettingItem::render(move |_, window, cx| {
        let control = bound_validated_input(
            window,
            cx,
            ValidatedField::Work(field),
            initial.clone(),
            aria.clone(),
            None,
            masked,
            error.clone(),
            weak.clone(),
        );
        work_row(label.clone(), control)
    })
    .id(SharedString::from(format!("{key}-item")))
}

fn work_switch_item(
    id: &'static str,
    title: String,
    checked: bool,
    disabled: bool,
    toggle: WorkToggle,
    error: Option<FieldError>,
    weak: WeakEntity<SettingsView>,
) -> SettingItem {
    let label = title.clone();
    let accessibility = title;
    SettingItem::render(move |_, _, cx| {
        let weak_inner = weak.clone();
        let switch = Switch::new(ElementId::from(SharedString::from(format!("{id}-switch"))))
            .checked(checked)
            .disabled(disabled)
            .accessibility_label(accessibility.clone())
            .on_click(move |checked: &bool, _, cx: &mut App| {
                let value = *checked;
                let _ = weak_inner.update(cx, |view, cx| {
                    view.set_work_toggle(cx, toggle, value);
                });
            });
        let control = h_flex().w_full().justify_end().child(switch);
        let control = inline_error(
            control.into_any_element(),
            error.as_ref().map(|error| error.message.clone()),
            cx,
        );
        work_row(label.clone(), control)
    })
    .id(SharedString::from(format!("{id}-item")))
}

impl SettingsView {
    fn persist_work_config(&mut self, cfg: WorkConfig, cx: &mut Context<Self>) {
        if let Err(error) = self.ui_state.update_work_config(cfg.clone(), true) {
            self.toast_config_error(error);
        }
        self.store.apply_work_config(cfg);
        cx.notify();
    }

    pub(super) fn change_work(
        &mut self,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut WorkConfig),
    ) {
        let before = self.store.work.borrow().clone();
        let mut cfg = before.clone();
        change(&mut cfg);
        if cfg.effective_salary().is_none() {
            cfg.show_today_earned = false;
        }
        if cfg == before {
            cx.notify();
            return;
        }
        self.persist_work_config(cfg, cx);
    }

    fn set_work_toggle(
        &mut self,
        cx: &mut Context<Self>,
        toggle: WorkToggle,
        checked: bool,
    ) {
        match toggle {
            WorkToggle::Lunch if checked => {
                let mut candidate = self.store.work.borrow().clone();
                candidate.lunch_enabled = true;
                match validate_schedule(&candidate) {
                    Ok(()) => {
                        self.field_errors.remove(WORK_LUNCH_TOGGLE_ERROR);
                        self.change_work(cx, |work| work.lunch_enabled = true);
                    }
                    Err(message) => {
                        self.insert_field_error(WORK_LUNCH_TOGGLE_ERROR, message, None);
                        cx.notify();
                    }
                }
            }
            WorkToggle::Lunch => {
                self.field_errors.remove(WORK_LUNCH_TOGGLE_ERROR);
                self.change_work(cx, |work| work.lunch_enabled = false);
            }
            _ => self.change_work(cx, |work| apply_work_toggle(work, toggle, checked)),
        }
    }

    pub(super) fn commit_work_field(
        &mut self,
        cx: &mut Context<Self>,
        field: WorkField,
        text: &str,
    ) -> Result<(), String> {
        let before = self.store.work.borrow().clone();
        let mut cfg = before.clone();
        match field {
            WorkField::Start => cfg.work_start = work::format_hhmm(parse_time_text(text)?),
            WorkField::End => cfg.work_end = work::format_hhmm(parse_time_text(text)?),
            WorkField::LunchStart => {
                cfg.lunch_start = work::format_hhmm(parse_time_text(text)?);
            }
            WorkField::LunchEnd => {
                cfg.lunch_end = work::format_hhmm(parse_time_text(text)?);
            }
            WorkField::Payday => {
                let day = text
                    .trim()
                    .parse::<u8>()
                    .ok()
                    .filter(|day| (1..=31).contains(day))
                    .ok_or_else(|| crate::tr!("settings.work.error_payday").into_owned())?;
                cfg.payday = day;
            }
            WorkField::Salary => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    // 清空即删除保存值并关闭今日已赚显示
                    cfg.salary = None;
                    cfg.show_today_earned = false;
                } else {
                    let value = trimmed
                        .parse::<f64>()
                        .map_err(|_| crate::tr!("settings.work.error_salary").into_owned())?;
                    if !value.is_finite() || value <= 0.0 {
                        return Err(crate::tr!("settings.work.error_salary").into_owned());
                    }
                    cfg.salary = Some(value);
                }
            }
            WorkField::FixedWorkdays => {
                let value = text
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| crate::tr!("settings.work.error_fixed_workdays").into_owned())?;
                if !value.is_finite() || value <= 0.0 || value > work::FIXED_WORKDAYS_MAX {
                    return Err(crate::tr!("settings.work.error_fixed_workdays").into_owned());
                }
                cfg.fixed_workdays = value;
            }
        }
        match field {
            WorkField::Start | WorkField::End => validate_schedule(&cfg)?,
            WorkField::LunchStart | WorkField::LunchEnd if cfg.lunch_enabled => {
                validate_schedule(&cfg)?;
            }
            _ => {}
        }
        if cfg.effective_salary().is_none() {
            cfg.show_today_earned = false;
        }
        if matches!(
            field,
            WorkField::Start | WorkField::End | WorkField::LunchStart | WorkField::LunchEnd
        ) && lunch_config_error(&cfg).is_none()
        {
            self.field_errors.remove(WORK_LUNCH_TOGGLE_ERROR);
        }
        if cfg != before {
            self.persist_work_config(cfg, cx);
        }
        Ok(())
    }

    pub(super) fn work_page(
        &self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> SettingPage {
        let cfg = self.store.work.borrow().clone();
        let weak = cx.weak_entity();
        let field_error = |field: WorkField| {
            self.field_error(&ValidatedField::Work(field).error_key())
        };

        let show_panel_item = work_switch_item(
            "work-show-panel",
            crate::tr!("settings.work.show_in_panel").into_owned(),
            cfg.show_in_panel,
            false,
            WorkToggle::ShowPanel,
            None,
            weak.clone(),
        );
        let show_taskbar_item = work_switch_item(
            "work-show-taskbar",
            crate::tr!("settings.work.show_in_taskbar").into_owned(),
            cfg.show_in_taskbar,
            false,
            WorkToggle::ShowTaskbar,
            None,
            weak.clone(),
        );

        let countdown_labels = vec![
            crate::tr!("settings.work.countdown_off_work").into_owned(),
            crate::tr!("settings.work.countdown_weekend").into_owned(),
            crate::tr!("settings.work.countdown_payday").into_owned(),
            crate::tr!("settings.work.countdown_holiday").into_owned(),
        ];
        let countdown_selected = Some(match cfg.countdown {
            WorkCountdown::OffWork => 0,
            WorkCountdown::Weekend => 1,
            WorkCountdown::Payday => 2,
            WorkCountdown::Holiday => 3,
        });
        let countdown_title = crate::tr!("settings.work.countdown").into_owned();
        let countdown_weak = weak.clone();
        let countdown_item = SettingItem::render({
            let label = countdown_title.clone();
            let group_label = countdown_title;
            let weak = countdown_weak;
            move |_, _, _| {
                let weak = weak.clone();
                work_row(
                    label.clone(),
                    option_button_group(
                        "work-countdown",
                        group_label.clone(),
                        &countdown_labels,
                        countdown_selected,
                        move |ix, cx| {
                            let mode = match ix {
                                1 => WorkCountdown::Weekend,
                                2 => WorkCountdown::Payday,
                                3 => WorkCountdown::Holiday,
                                _ => WorkCountdown::OffWork,
                            };
                            let _ = weak.update(cx, |view, cx| {
                                view.change_work(cx, |work| work.countdown = mode);
                            });
                        },
                    ),
                )
            }
        })
        .id("work-countdown-item");

        let mut schedule_items = vec![
            work_input_item(
                "work-input-start",
                WorkField::Start,
                crate::tr!("settings.work.work_start").into_owned(),
                work::format_hhmm(cfg.start_minutes()),
                false,
                field_error(WorkField::Start),
                weak.clone(),
            ),
            work_input_item(
                "work-input-end",
                WorkField::End,
                crate::tr!("settings.work.work_end").into_owned(),
                work::format_hhmm(cfg.end_minutes()),
                false,
                field_error(WorkField::End),
                weak.clone(),
            ),
        ];

        schedule_items.push(work_switch_item(
            "work-lunch-enabled",
            crate::tr!("settings.work.lunch_enabled").into_owned(),
            cfg.lunch_enabled,
            false,
            WorkToggle::Lunch,
            self.field_error(WORK_LUNCH_TOGGLE_ERROR),
            weak.clone(),
        ));
        schedule_items.push(work_input_item(
            "work-input-lunch-start",
            WorkField::LunchStart,
            crate::tr!("settings.work.lunch_start").into_owned(),
            work::format_hhmm(cfg.lunch_start_minutes()),
            false,
            field_error(WorkField::LunchStart),
            weak.clone(),
        ));
        schedule_items.push(work_input_item(
            "work-input-lunch-end",
            WorkField::LunchEnd,
            crate::tr!("settings.work.lunch_end").into_owned(),
            work::format_hhmm(cfg.lunch_end_minutes()),
            false,
            field_error(WorkField::LunchEnd),
            weak.clone(),
        ));
        schedule_items.push(work_input_item(
            "work-input-payday",
            WorkField::Payday,
            crate::tr!("settings.work.payday").into_owned(),
            cfg.payday.to_string(),
            false,
            field_error(WorkField::Payday),
            weak.clone(),
        ));

        let salary_initial = cfg.effective_salary().map(|value| format!("{value}"));
        let mut income_items = vec![work_input_item(
            "work-input-salary",
            WorkField::Salary,
            crate::tr!("settings.work.salary").into_owned(),
            salary_initial.unwrap_or_default(),
            true,
            field_error(WorkField::Salary),
            weak.clone(),
        )];

        let has_salary = cfg.effective_salary().is_some();
        let show_earned = cfg.show_today_earned && has_salary;
        income_items.push(work_switch_item(
            "work-earned-visible",
            crate::tr!("settings.work.show_today_earned").into_owned(),
            show_earned,
            !has_salary,
            WorkToggle::Earned,
            None,
            weak.clone(),
        ));

        let divisor_labels = vec![
            crate::tr!("settings.work.divisor_calendar").into_owned(),
            crate::tr!("settings.work.divisor_fixed").into_owned(),
        ];
        let divisor_selected = Some(match cfg.divisor_mode {
            WorkDivisorMode::Calendar => 0,
            WorkDivisorMode::Fixed => 1,
        });
        let divisor_title = crate::tr!("settings.work.divisor_mode").into_owned();
        let divisor_weak = weak.clone();
        let divisor_item = SettingItem::render({
            let label = divisor_title.clone();
            let group_label = divisor_title;
            let weak = divisor_weak;
            move |_, _, _| {
                let weak = weak.clone();
                work_row(
                    label.clone(),
                    option_button_group(
                        "work-divisor-mode",
                        group_label.clone(),
                        &divisor_labels,
                        divisor_selected,
                        move |ix, cx| {
                            let mode = if ix == 1 {
                                WorkDivisorMode::Fixed
                            } else {
                                WorkDivisorMode::Calendar
                            };
                            let _ = weak.update(cx, |view, cx| {
                                view.change_work(cx, |work| work.divisor_mode = mode);
                            });
                        },
                    ),
                )
            }
        })
        .id("work-divisor-mode-item");
        income_items.push(divisor_item);

        // 固定计薪天数仅在固定模式下展示
        if cfg.divisor_mode == WorkDivisorMode::Fixed {
            income_items.push(work_input_item(
                "work-input-fixed-workdays",
                WorkField::FixedWorkdays,
                crate::tr!("settings.work.fixed_workdays").into_owned(),
                cfg.fixed_workdays.to_string(),
                false,
                field_error(WorkField::FixedWorkdays),
                weak.clone(),
            ));
        }

        SettingPage::new(crate::tr!("settings.nav.work").into_owned())
            .icon(Icon::new(IconName::Calendar).with_size(px(16.0)))
            .resettable(false)
            .groups([
                SettingGroup::new().items([show_panel_item, show_taskbar_item]),
                SettingGroup::new().item(countdown_item),
                SettingGroup::new().items(schedule_items),
                SettingGroup::new().items(income_items),
            ])
    }
}
