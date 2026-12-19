//! 统一通知辅助：常驻系统通知宿主视图、设置页原生 Toast 与更新就绪系统通知。

use gpui::{
    App, ClickEvent, Context, IntoElement, Render, SharedString, Window, div, prelude::*,
};
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::notification::Notification;

/// 常驻通知宿主窗口视图（仅承载 GPUI Root 与原生系统通知投递，不显示可见内容）
pub struct NotificationHostView;

impl Render for NotificationHostView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

/// 更新就绪系统通知的固定标识类型（同类型重复推送会替换旧系统通知）
struct UpdateReadySystemNotification;

/// 主动提醒（告警）系统通知标识：同类型重复推送会替换旧系统通知
struct AlertSystemNotification;

/// 投递主动提醒系统通知（Windows/macOS 通用，点击后触发回调）
pub(crate) fn push_system_alert(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) {
    let note = Notification::new()
        .id::<AlertSystemNotification>()
        .title(title)
        .message(body)
        .system()
        .on_click(on_click);
    window.push_notification(note, cx);
}

/// 投递“更新已就绪”系统通知（Windows/macOS 通用，点击后触发回调）
pub(crate) fn push_system_update_ready(
    window: &mut Window,
    cx: &mut App,
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) {
    let note = Notification::new()
        .id::<UpdateReadySystemNotification>()
        .title(title)
        .message(body)
        .system()
        .on_click(on_click);
    window.push_notification(note, cx);
}

/// 设置页原生 Toast 级别
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// 设置页原生 Toast 载荷（文案由调用方按当前语言生成）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastMessage {
    pub kind: ToastKind,
    pub title: String,
    pub message: String,
}

impl ToastMessage {
    pub fn info(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Info,
            title: title.into(),
            message: message.into(),
        }
    }

    pub fn success(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Success,
            title: title.into(),
            message: message.into(),
        }
    }

    pub fn warning(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Warning,
            title: title.into(),
            message: message.into(),
        }
    }

    pub fn error(title: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: ToastKind::Error,
            title: title.into(),
            message: message.into(),
        }
    }
}

/// 使用 gpui_kit::component 原生 Notification 默认 Toast 投递（沿用当前主题与语言）
pub fn push_toast(window: &mut Window, cx: &mut App, toast: ToastMessage) {
    let note = match toast.kind {
        ToastKind::Info => Notification::info(toast.message),
        ToastKind::Success => Notification::success(toast.message),
        ToastKind::Warning => Notification::warning(toast.message),
        ToastKind::Error => Notification::error(toast.message),
    }
    .title(toast.title);
    window.push_notification(note, cx);
}
