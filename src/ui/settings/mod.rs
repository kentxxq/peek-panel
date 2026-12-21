use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    AnyElement, App, AsyncApp, Context, ElementId, Entity, IntoElement, PathPromptOptions, Render,
    ScrollHandle, SharedString, Task, WeakEntity, Window, div, prelude::*, px,
};
use gpui_kit::component::{
    ActiveTheme, Disableable, Icon, IconName, Sizable, Selectable, StyledExt,
    button::{Button, ButtonGroup, ButtonVariants},
    group_box::GroupBoxVariant,
    h_flex,
    input::{Input, InputEvent, InputState},
    progress::Progress,
    scroll::ScrollableElement,
    separator::Separator,
    setting::{
        SettingField, SettingGroup, SettingItem, SettingPage, SettingSection, Settings,
        SettingsState, SelectIndex,
    },
    slider::{Slider, SliderEvent, SliderState},
    switch::Switch,
    tag::Tag,
    v_flex,
};

use crate::core::app_identity;
use crate::core::config::{
    AnimationStyle, AppLanguage, AppTheme, DragModifier, ProviderConfig, TASKBAR_OFFSET_X_MAX,
    TASKBAR_OFFSET_X_MIN,
};
use crate::core::custom::CustomTestResult;
use crate::core::logging;
use crate::core::model::{PrimaryMetricMode, ProviderStatus, QuotaSnapshot};
use crate::core::novel::{
    AUTO_TURN_SECS_MAX, AUTO_TURN_SECS_MIN, NovelConfig, PAGE_CHARS_MAX, PAGE_CHARS_MIN,
    TASKBAR_FONT_MIN, TASKBAR_WIDTH_MAX, TASKBAR_WIDTH_MIN, max_font_size_for_lines,
};
use crate::core::scheduler::{
    ManualRefreshStart, RefreshRoundOutcome, SnapshotStore,
};
use crate::core::updater::{self, UpdateErrorCode, UpdateManager, UpdatePhase, UpdateStatus};
use crate::platform::{self, UiRuntimeState};
use crate::ui::notifications::{self, ToastMessage};
use crate::ui::theme;

const POLL_PRESETS: &[u64] = &[30, 60, 120, 180, 300, 600];
const DELAY_SLIDER_MAX_MS: [u64; 3] = [300, 500, 300];

mod about;
mod alerts;
mod components;
mod custom;
mod general;
mod market;
mod novel;
mod overlay;
#[cfg(target_os = "windows")]
mod taskbar;
mod tokens;
mod work;
use components::*;

/// Windows 下多一个任务栏页；打工人页归入数据源分组，侧栏 5 个数据源页后关于页下标为 8（非 Windows 为 7）
#[cfg(target_os = "windows")]
const fn about_page_ix() -> usize {
    8
}

#[cfg(not(target_os = "windows"))]
const fn about_page_ix() -> usize {
    7
}

/// 延迟滑动条类型（索引对应 SettingsView::delay_sliders 下标）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DelaySliderKind {
    Trigger = 0,
    Leave = 1,
    TrayHover = 2,
}

impl DelaySliderKind {
    fn index(self) -> usize {
        self as usize
    }

    fn max_ms(self) -> u64 {
        DELAY_SLIDER_MAX_MS[self.index()]
    }
}

fn slider_event_value(event: &SliderEvent) -> f32 {
    match event {
        SliderEvent::Change(value) | SliderEvent::Release(value) => value.end(),
    }
}

/// 设置页手动更新操作的后台完成结果（由界面轮询消费并转为原生 Toast）
pub(super) enum ManualUpdateOutcome {
    Check(UpdateStatus),
    Download(UpdateStatus),
}

fn refresh_outcome_to_toast(title: String, outcome: RefreshRoundOutcome) -> ToastMessage {
    match outcome {
        RefreshRoundOutcome::AllSucceeded { success } => ToastMessage::success(
            title,
            crate::tr!("notify.refresh.all_success", success = success.to_string()).into_owned(),
        ),
        RefreshRoundOutcome::Partial { success, failed } => ToastMessage::warning(
            title,
            crate::tr!(
                "notify.refresh.partial",
                success = success.to_string(),
                failed = failed.to_string()
            )
            .into_owned(),
        ),
        RefreshRoundOutcome::AllFailed { failed } => ToastMessage::error(
            title,
            crate::tr!("notify.refresh.all_failed", failed = failed.to_string()).into_owned(),
        ),
        RefreshRoundOutcome::NoTargets => {
            ToastMessage::info(title, crate::tr!("notify.refresh.no_items").into_owned())
        }
    }
}

fn update_error_text(status: &UpdateStatus) -> String {
    status
        .error_message
        .clone()
        .filter(|message| !message.trim().is_empty())
        .unwrap_or_else(|| crate::tr!("settings.about.err_incomplete").into_owned())
}

fn manual_update_outcome_to_toast(outcome: ManualUpdateOutcome) -> ToastMessage {
    match outcome {
        ManualUpdateOutcome::Check(status) => {
            let title = crate::tr!("notify.update.check_title").into_owned();
            match status.phase {
                UpdatePhase::UpToDate => {
                    ToastMessage::success(title, crate::tr!("notify.update.check_uptodate").into_owned())
                }
                UpdatePhase::Available => {
                    let version = status.latest_version.unwrap_or_default();
                    ToastMessage::info(
                        title,
                        crate::tr!("notify.update.check_available", version = version).into_owned(),
                    )
                }
                UpdatePhase::Ready => {
                    let version = status.latest_version.unwrap_or_default();
                    let message = if version.trim().is_empty() {
                        crate::tr!("notify.update.check_ready_generic").into_owned()
                    } else {
                        crate::tr!("notify.update.check_ready", version = version).into_owned()
                    };
                    ToastMessage::success(title, message)
                }
                UpdatePhase::Error => ToastMessage::error(
                    crate::tr!("notify.operation_failed").into_owned(),
                    crate::tr!(
                        "notify.update.check_failed",
                        error = update_error_text(&status)
                    )
                    .into_owned(),
                ),
                _ => ToastMessage::error(
                    crate::tr!("notify.operation_failed").into_owned(),
                    crate::tr!("notify.update.check_failed", error = update_error_text(&status))
                        .into_owned(),
                ),
            }
        }
        ManualUpdateOutcome::Download(status) => {
            let title = crate::tr!("notify.update.download_title").into_owned();
            match status.phase {
                UpdatePhase::Ready => {
                    let version = status.latest_version.unwrap_or_default();
                    let message = if version.trim().is_empty() {
                        crate::tr!("notify.update.download_ready_generic").into_owned()
                    } else {
                        crate::tr!("notify.update.download_ready", version = version).into_owned()
                    };
                    ToastMessage::success(title, message)
                }
                _ => ToastMessage::error(
                    crate::tr!("notify.operation_failed").into_owned(),
                    crate::tr!(
                        "notify.update.download_failed",
                        error = update_error_text(&status)
                    )
                    .into_owned(),
                ),
            }
        }
    }
}

/// 设置主窗口视图
pub struct SettingsView {
    store: Arc<SnapshotStore>,
    ui_state: Arc<UiRuntimeState>,
    update_manager: Arc<UpdateManager>,
    settings_state: Entity<SettingsState>,
    autostart_enabled: bool,
    last_store_ver: u64,
    last_ui_ver: u64,
    last_update_ver: u64,
    search_input: Entity<InputState>,
    search_results: Vec<crate::core::market::Stock>,
    search_pending: Option<Task<()>>,
    search_empty: bool,
    opacity_slider: Entity<SliderState>,
    background_slider: Entity<SliderState>,
    delay_sliders: [Entity<SliderState>; 3],
    #[cfg(target_os = "windows")]
    taskbar_offset_slider: Entity<SliderState>,
    novel_page_chars_slider: Entity<SliderState>,
    novel_taskbar_width_slider: Entity<SliderState>,
    novel_taskbar_font_size_slider: Entity<SliderState>,
    novel_auto_turn_secs_slider: Entity<SliderState>,
    novel_import_task: Option<Task<()>>,
    custom_test_results: Arc<Mutex<HashMap<String, CustomTestResult>>>,
    custom_test_pending: Arc<Mutex<HashSet<String>>>,
    /// 已展开配置区的 Token 数据源 id 集合
    expanded_providers: HashSet<String>,
    provider_test_results: Arc<Mutex<HashMap<String, Result<QuotaSnapshot, String>>>>,
    provider_test_pending: Arc<Mutex<HashSet<String>>>,
    notes_scroll: ScrollHandle,
    /// 托盘直达「关于与更新」后，下一帧渲染时清空可能残留的侧栏搜索词
    pending_clear_settings_search: bool,
    last_window_title: String,
    /// 已同步到原生标题栏的 (浅色主题, 标题栏底色 0xRRGGBB)
    last_applied_titlebar: Option<(bool, u32)>,
    /// 待投递的设置页原生 Toast 队列（由后台轮询统一在设置窗口投递）
    pending_toasts: VecDeque<ToastMessage>,
    /// 等待结果的手动额度/行情刷新轮次（重复点击同一轮不重复入列与提示）
    pending_quota_refreshes: Vec<u64>,
    pending_market_refreshes: Vec<u64>,
    /// 设置页手动检查更新/下载的后台完成结果
    manual_update_outcomes: Arc<Mutex<Vec<ManualUpdateOutcome>>>,
    /// 输入校验错误（按字段稳定 key 保存，跨重绘保留，合法后清除）
    field_errors: HashMap<String, FieldError>,
    /// 待防抖提交的合法输入状态（失焦/回车立即提交并取消）
    pending_validated_fields: HashMap<String, PendingValidatedField>,
    _subscriptions: Vec<gpui::Subscription>,
}

impl SettingsView {
    pub fn new(
        store: Arc<SnapshotStore>,
        ui_state: Arc<UiRuntimeState>,
        update_manager: Arc<UpdateManager>,
        open_about: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let cfg = ui_state.config_snapshot();
        theme::apply_language(crate::i18n::resolve(ui_state.app_language()));
        theme::apply_gpui_theme(ui_state.is_app_light_theme(), Some(window), cx);
        let search_input = cx.new(|cx| InputState::new(window, cx));
        let search_sub = cx.subscribe_in(
            &search_input,
            window,
            |this: &mut Self, input, event: &InputEvent, _window, cx| {
                if matches!(event, InputEvent::Change) {
                    let query = input.read(cx).value().to_string();
                    this.lookup(query, cx);
                }
            },
        );
        let settings_state = cx.new(|cx| SettingsState::new(window, cx));
        if open_about {
            settings_state.update(cx, |state, cx| {
                state.set_selected_index(
                    SelectIndex {
                        page_ix: about_page_ix(),
                        group_ix: None,
                    },
                    cx,
                );
            });
        }

        let opacity_slider = cx.new(|_| {
            SliderState::new()
                .min(20.0)
                .max(100.0)
                .step(5.0)
                .default_value((ui_state.opacity_ratio() * 100.0).round())
        });
        let background_slider = cx.new(|_| {
            SliderState::new()
                .min(0.0)
                .max(100.0)
                .step(5.0)
                .default_value((ui_state.background_opacity_ratio() * 100.0).round())
        });
        let trigger_ms = cfg.dock.show_delay_ms;
        let leave_ms = cfg.dock.hide_delay_ms;
        let tray_hover_ms = cfg.tray.hover_delay_ms;
        let delay_sliders = [
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[0] as f32)
                    .step(10.0)
                    .default_value(trigger_ms.min(DELAY_SLIDER_MAX_MS[0]) as f32)
            }),
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[1] as f32)
                    .step(10.0)
                    .default_value(leave_ms.min(DELAY_SLIDER_MAX_MS[1]) as f32)
            }),
            cx.new(|_| {
                SliderState::new()
                    .min(0.0)
                    .max(DELAY_SLIDER_MAX_MS[2] as f32)
                    .step(10.0)
                    .default_value(tray_hover_ms.min(DELAY_SLIDER_MAX_MS[2]) as f32)
            }),
        ];
        let offset_x = cfg
            .taskbar
            .offset_x
            .clamp(TASKBAR_OFFSET_X_MIN, TASKBAR_OFFSET_X_MAX);
        let taskbar_offset_slider = cx.new(|_| {
            SliderState::new()
                .min(TASKBAR_OFFSET_X_MIN as f32)
                .max(TASKBAR_OFFSET_X_MAX as f32)
                .step(8.0)
                .default_value(offset_x as f32)
        });
        let novel_cfg = cfg.novel.clone();
        let novel_page_chars_slider = cx.new(|_| {
            SliderState::new()
                .min(PAGE_CHARS_MIN as f32)
                .max(PAGE_CHARS_MAX as f32)
                .step(1.0)
                .default_value(novel_cfg.clamped_page_chars() as f32)
        });
        let novel_taskbar_width_slider = cx.new(|_| {
            SliderState::new()
                .min(TASKBAR_WIDTH_MIN as f32)
                .max(TASKBAR_WIDTH_MAX as f32)
                .step(10.0)
                .default_value(novel_cfg.clamped_taskbar_width_px() as f32)
        });
        let novel_taskbar_font_size_slider = cx.new(|_| {
            SliderState::new()
                .min(TASKBAR_FONT_MIN as f32)
                .max(max_font_size_for_lines(novel_cfg.clamped_taskbar_lines()) as f32)
                .step(1.0)
                .default_value(novel_cfg.clamped_taskbar_font_size() as f32)
        });
        let novel_auto_turn_secs_slider = cx.new(|_| {
            SliderState::new()
                .min(AUTO_TURN_SECS_MIN as f32)
                .max(AUTO_TURN_SECS_MAX as f32)
                .step(1.0)
                .default_value(novel_cfg.clamped_auto_turn_secs() as f32)
        });

        let opacity_sub = cx.subscribe(&opacity_slider, |this, _, event: &SliderEvent, cx| {
            let pct = slider_event_value(event).round().clamp(20.0, 100.0);
            this.ui_state.set_opacity_ratio(pct / 100.0);
            cx.notify();
        });
        let background_sub =
            cx.subscribe(&background_slider, |this, _, event: &SliderEvent, cx| {
                let pct = slider_event_value(event).round().clamp(0.0, 100.0);
                this.ui_state.set_background_opacity_ratio(pct / 100.0);
                cx.notify();
            });
        let trigger_sub = cx.subscribe(&delay_sliders[0], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::Trigger.max_ms() as f32) as u64;
            this.ui_state.set_hover_trigger_delay_ms(ms);
            cx.notify();
        });
        let leave_sub = cx.subscribe(&delay_sliders[1], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::Leave.max_ms() as f32) as u64;
            this.ui_state.set_hover_leave_delay_ms(ms);
            cx.notify();
        });
        let tray_sub = cx.subscribe(&delay_sliders[2], |this, _, event: &SliderEvent, cx| {
            let ms = slider_event_value(event)
                .round()
                .clamp(0.0, DelaySliderKind::TrayHover.max_ms() as f32) as u64;
            this.ui_state.set_tray_hover_delay_ms(ms);
            cx.notify();
        });
        let offset_sub = cx.subscribe(&taskbar_offset_slider, |this, _, event: &SliderEvent, cx| {
            let offset = slider_event_value(event)
                .round()
                .clamp(TASKBAR_OFFSET_X_MIN as f32, TASKBAR_OFFSET_X_MAX as f32)
                as i32;
            this.ui_state.set_taskbar_offset_x(offset);
            cx.notify();
        });
        let page_chars_sub = cx.subscribe(&novel_page_chars_slider, |this, _, event: &SliderEvent, cx| {
            let chars = slider_event_value(event)
                .round()
                .clamp(PAGE_CHARS_MIN as f32, PAGE_CHARS_MAX as f32) as usize;
            this.change_novel(cx, |novel| novel.page_chars = chars);
        });
        let auto_turn_sub = cx.subscribe(&novel_auto_turn_secs_slider, |this, _, event: &SliderEvent, cx| {
            let secs = slider_event_value(event)
                .round()
                .clamp(AUTO_TURN_SECS_MIN as f32, AUTO_TURN_SECS_MAX as f32) as u64;
            this.change_novel(cx, |novel| novel.auto_turn_secs = secs);
        });
        let taskbar_width_sub = cx.subscribe(&novel_taskbar_width_slider, |this, _, event: &SliderEvent, cx| {
            let px = slider_event_value(event)
                .round()
                .clamp(TASKBAR_WIDTH_MIN as f32, TASKBAR_WIDTH_MAX as f32)
                as u32;
            this.change_novel(cx, |novel| novel.taskbar_width_px = px);
        });
        let taskbar_font_sub = cx.subscribe(
            &novel_taskbar_font_size_slider,
            |this, _, event: &SliderEvent, cx| {
                let lines = this.store.novel.borrow().clamped_taskbar_lines();
                let max = max_font_size_for_lines(lines) as f32;
                let px = slider_event_value(event)
                    .round()
                    .clamp(TASKBAR_FONT_MIN as f32, max) as u8;
                this.change_novel(cx, |novel| novel.taskbar_font_size = px);
            },
        );
        let appearance_sub = cx.observe_window_appearance(window, |_this, _window, cx| {
            // 主题与标题栏统一在 render 中按当前解析后的应用主题收敛
            cx.notify();
        });

        let store_watch = Arc::clone(&store);
        let ui_watch = Arc::clone(&ui_state);
        let update_watch = Arc::clone(&update_manager);
        let manual_update_outcomes = Arc::new(Mutex::new(Vec::new()));
        let outcomes_watch = Arc::clone(&manual_update_outcomes);

        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;

                if ui_watch.is_quit_requested() {
                    break;
                }

                let sv = store_watch.version();
                let uv = ui_watch.ui_version();
                let upv = update_watch.revision();
                let keep = this.update_in(cx, |view, window, cx| {
                    let ui_changed = view.last_ui_ver != uv;
                    if view.last_store_ver != sv
                        || ui_changed
                        || view.last_update_ver != upv
                    {
                        view.last_store_ver = sv;
                        view.last_ui_ver = uv;
                        view.last_update_ver = upv;
                        view.autostart_enabled = platform::is_autostart_enabled();
                        cx.notify();
                    }

                    let outcomes: Vec<ManualUpdateOutcome> = {
                        let mut guard = outcomes_watch
                            .lock()
                            .unwrap_or_else(|e| e.into_inner());
                        guard.drain(..).collect()
                    };
                    for outcome in outcomes {
                        view.pending_toasts
                            .push_back(manual_update_outcome_to_toast(outcome));
                    }

                    let mut remaining_quota = Vec::new();
                    for round_id in std::mem::take(&mut view.pending_quota_refreshes) {
                        if let Some(outcome) =
                            view.store.take_provider_refresh_outcome(round_id)
                        {
                            view.pending_toasts.push_back(refresh_outcome_to_toast(
                                crate::tr!("notify.refresh.quota_title").into_owned(),
                                outcome,
                            ));
                        } else {
                            remaining_quota.push(round_id);
                        }
                    }
                    view.pending_quota_refreshes = remaining_quota;

                    let mut remaining_market = Vec::new();
                    for round_id in std::mem::take(&mut view.pending_market_refreshes) {
                        if let Some(outcome) =
                            view.store.take_market_refresh_outcome(round_id)
                        {
                            view.pending_toasts.push_back(refresh_outcome_to_toast(
                                crate::tr!("notify.refresh.market_title").into_owned(),
                                outcome,
                            ));
                        } else {
                            remaining_market.push(round_id);
                        }
                    }
                    view.pending_market_refreshes = remaining_market;

                    view.flush_validated_fields(cx);

                    let toasts: Vec<ToastMessage> = view.pending_toasts.drain(..).collect();
                    for toast in toasts {
                        notifications::push_toast(window, cx, toast);
                    }
                });
                if keep.is_err() {
                    // 视图已释放时退出；窗口尚未完成首帧时保留轮询，等待窗口就绪
                    if this.read_with(cx, |_, _| {}).is_err() {
                        break;
                    }
                }
            }
        })
        .detach();

        let last_store_ver = store.version();
        let last_ui_ver = ui_state.ui_version();
        let last_update_ver = update_manager.revision();
        Self {
            store,
            ui_state,
            update_manager,
            settings_state,
            autostart_enabled: platform::is_autostart_enabled(),
            last_store_ver,
            last_ui_ver,
            last_update_ver,
            search_input,
            search_results: Vec::new(),
            search_pending: None,
            search_empty: false,
            opacity_slider,
            background_slider,
            delay_sliders,
            #[cfg(target_os = "windows")]
            taskbar_offset_slider,
            novel_page_chars_slider,
            novel_taskbar_width_slider,
            novel_taskbar_font_size_slider,
            novel_auto_turn_secs_slider,
            novel_import_task: None,
            custom_test_results: Arc::new(Mutex::new(HashMap::new())),
            custom_test_pending: Arc::new(Mutex::new(HashSet::new())),
            expanded_providers: HashSet::new(),
            provider_test_results: Arc::new(Mutex::new(HashMap::new())),
            provider_test_pending: Arc::new(Mutex::new(HashSet::new())),
            notes_scroll: ScrollHandle::new(),
            pending_clear_settings_search: false,
            last_window_title: app_identity::settings_window_title(),
            last_applied_titlebar: None,
            pending_toasts: VecDeque::new(),
            pending_quota_refreshes: Vec::new(),
            pending_market_refreshes: Vec::new(),
            manual_update_outcomes,
            field_errors: HashMap::new(),
            pending_validated_fields: HashMap::new(),
            _subscriptions: vec![
                search_sub,
                opacity_sub,
                background_sub,
                trigger_sub,
                leave_sub,
                tray_sub,
                offset_sub,
                page_chars_sub,
                auto_turn_sub,
                taskbar_width_sub,
                taskbar_font_sub,
                appearance_sub,
            ],
        }
    }

    /// 切换到「关于与更新」标签（供托盘快捷入口唤醒已打开设置窗时调用）
    pub fn show_about_section(&mut self, cx: &mut Context<Self>) {
        self.settings_state.update(cx, |state, cx| {
            state.set_selected_index(
                SelectIndex {
                    page_ix: about_page_ix(),
                    group_ix: None,
                },
                cx,
            );
        });
        self.pending_clear_settings_search = true;
        cx.notify();
    }

    pub(super) fn toast_config_error(&mut self, error: String) {
        self.pending_toasts.push_back(ToastMessage::error(
            crate::tr!("notify.operation_failed").into_owned(),
            crate::tr!("notify.settings.save_failed", error = error).into_owned(),
        ));
    }

    pub(super) fn toast_operation_error(&mut self, message: String) {
        self.pending_toasts.push_back(ToastMessage::error(
            crate::tr!("notify.operation_failed").into_owned(),
            message,
        ));
    }

    pub(super) fn start_quota_refresh(&mut self, cx: &mut Context<Self>) {
        match self.store.start_provider_refresh() {
            ManualRefreshStart::NoTargets => {
                self.pending_toasts.push_back(ToastMessage::info(
                    crate::tr!("notify.refresh.quota_title").into_owned(),
                    crate::tr!("notify.refresh.no_items").into_owned(),
                ));
            }
            ManualRefreshStart::Started(round_id)
            | ManualRefreshStart::AlreadyInProgress(round_id) => {
                if !self.pending_quota_refreshes.contains(&round_id) {
                    self.pending_quota_refreshes.push(round_id);
                }
            }
        }
        cx.notify();
    }

    pub(super) fn start_market_refresh(&mut self, cx: &mut Context<Self>) {
        match self.store.start_market_refresh() {
            ManualRefreshStart::NoTargets => {
                self.pending_toasts.push_back(ToastMessage::info(
                    crate::tr!("notify.refresh.market_title").into_owned(),
                    crate::tr!("notify.refresh.no_items").into_owned(),
                ));
            }
            ManualRefreshStart::Started(round_id)
            | ManualRefreshStart::AlreadyInProgress(round_id) => {
                if !self.pending_market_refreshes.contains(&round_id) {
                    self.pending_market_refreshes.push(round_id);
                }
            }
        }
        cx.notify();
    }

    fn lookup(&mut self, query: String, cx: &mut Context<Self>) {
        self.search_pending = None;
        self.search_results.clear();
        self.search_empty = false;
        cx.notify();
        let query = query.trim().to_owned();
        if query.is_empty() {
            return;
        }
        let Some(runtime) = self.store.runtime.get().cloned() else {
            return;
        };
        let config = self.store.market.clone();
        self.search_pending = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let mut changes = config.subscribe();
            let results = runtime
                .spawn(async move {
                    let source = changes.borrow_and_update().source;
                    if !changes.borrow().enabled {
                        return vec![];
                    }
                    tokio::select! {
                        result = crate::core::market::search(&query, source) => result,
                        _ = changes.changed() => vec![],
                    }
                })
                .await
                .unwrap_or_default();
            let _ = this.update(cx, |view, cx| {
                view.search_empty = results.is_empty();
                view.search_results = results;
                cx.notify();
            });
        }));
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let title = app_identity::settings_window_title();
        if self.last_window_title != title {
            self.last_window_title = title.clone();
            window.set_window_title(&title);
        }
        // 应用主题与内容区底色实时同步到设置页主题与原生标题栏（单点收敛）
        let light = self.ui_state.is_app_light_theme();
        theme::apply_gpui_theme(light, Some(window), cx);
        let rgba: gpui::Rgba = cx.theme().background.into();
        let bg_rgb = ((rgba.r * 255.0).round() as u32) << 16
            | ((rgba.g * 255.0).round() as u32) << 8
            | (rgba.b * 255.0).round() as u32;
        if self.last_applied_titlebar != Some((light, bg_rgb)) {
            platform::sync_settings_window_theme(window, light, Some(bg_rgb));
            self.last_applied_titlebar = Some((light, bg_rgb));
        }
        // 托盘直达关于页时清除残留搜索词，避免目标页被搜索过滤隐藏
        if self.pending_clear_settings_search {
            self.pending_clear_settings_search = false;
            let has_query = !self.settings_state.read(cx).query(cx).is_empty();
            if has_query {
                self.settings_state
                    .update(cx, |state, cx| state.set_query("", window, cx));
            }
        }

        let general_page = self.general_page(cx);
        let overlay_page = self.overlay_page(window, cx);
        #[cfg(target_os = "windows")]
        let taskbar_page = self.taskbar_page(window, cx);
        let work_page = self.work_page(window, cx);
        let providers_page = self.providers_page(cx);
        let market_page = self.market_page(window, cx);
        let novel_page = self.novel_page(window, cx);
        let custom_page = self.custom_page(window, cx);
        let about_page = self.about_page(cx);

        let general_section = SettingSection::new(crate::tr!("settings.section.general").into_owned())
            .page(general_page)
            .page(overlay_page);
        #[cfg(target_os = "windows")]
        let general_section = general_section.page(taskbar_page);
        let data_section = SettingSection::new(crate::tr!("settings.section.data").into_owned())
            .pages([providers_page, market_page, novel_page, custom_page, work_page]);
        let system_section = SettingSection::new(crate::tr!("settings.section.system").into_owned())
            .page(about_page);

        Settings::new("peek-panel-settings")
            .state(&self.settings_state)
            .searchable(true)
            .sidebar_width(px(220.0))
            .with_group_variant(GroupBoxVariant::Fill)
            .section(general_section)
            .section(data_section)
            .section(system_section)
    }
}
