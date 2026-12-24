//! macOS 平台原生宿主实现（objc2 + AppKit）
//!
//! - 菜单栏状态项：使用 `NSStatusBar::systemStatusBar()` 实时展示简明额度文字，鼠标悬停或点击后在正下方弹出毛玻璃 GPUI 卡片。
//! - 桌面悬浮展板：通过 `NSWindow` 控制 `setIgnoresMouseEvents`、`setMovableByWindowBackground`、`alphaValue`、全空间置顶及左/右/顶贴边吸附。

use std::ffi::c_void;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui::{AsyncApp, Window};
use objc2::rc::Retained;
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
    NSColor, NSEvent, NSEventModifierFlags, NSFloatingWindowLevel, NSScreen, NSStatusBar,
    NSStatusItem, NSVariableStatusItemLength, NSView, NSWindow, NSWindowCollectionBehavior,
};
use objc2_foundation::{MainThreadMarker, NSPoint, NSRect, NSSize, NSString, NSUserDefaults};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::core::config::DragModifier;
use crate::core::model::{
    BoardDisplayState, DockEdge, PrimaryMetricMode, ProviderStatus, QuotaSnapshot,
};
use crate::core::scheduler::{ContentScope, ContentLayoutInfo, SnapshotStore};
use crate::platform::{self, BoardLayoutMetrics, BoardMeasuredHeights, UiRuntimeState};

/// 检测 macOS 系统外观是否为浅色主题（AppleInterfaceStyle 非 "Dark" 视为浅色）
pub fn is_system_light_theme() -> bool {
    let defaults = NSUserDefaults::standardUserDefaults();
    let key = NSString::from_str("AppleInterfaceStyle");
    let Some(style) = defaults.stringForKey(&key) else {
        return true;
    };
    !style.to_string().eq_ignore_ascii_case("Dark")
}

/// 从 GPUI Window 提取底层 NSWindow 裸指针
fn nswindow_ptr_from_window(window: &Window) -> Option<isize> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::AppKit(appkit) => {
            let view_ptr = appkit.ns_view.as_ptr().cast::<NSView>();
            let view = unsafe { &*view_ptr };
            let win = view.window()?;
            Some(Retained::as_ptr(&win) as isize)
        }
        _ => None,
    }
}

/// 同步 macOS 设置窗口原生外观（浅色 Aqua / 深色 DarkAqua）
pub fn sync_settings_window_theme(window: &Window, light: bool) {
    let Some(raw) = nswindow_ptr_from_window(window) else {
        return;
    };
    let win = unsafe { &*(raw as *const NSWindow) };
    let name = unsafe {
        if light {
            NSAppearanceNameAqua
        } else {
            NSAppearanceNameDarkAqua
        }
    };
    let appearance = NSAppearance::appearanceNamed(name);
    win.setAppearance(appearance.as_deref());
}

/// 绑定 macOS 主展板窗口（全空间置顶、透明背景、默认穿透不抢焦点）
pub fn attach_board_window(window: &Window, ui_state: Arc<UiRuntimeState>) -> Option<isize> {
    let raw = nswindow_ptr_from_window(window)?;
    let win = unsafe { &*(raw as *const NSWindow) };

    win.setLevel(NSFloatingWindowLevel);
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    win.setOpaque(false);
    win.setBackgroundColor(Some(&NSColor::clearColor()));
    win.setHasShadow(false);
    win.setIgnoresMouseEvents(ui_state.is_click_through());
    win.setAlphaValue(ui_state.opacity_ratio() as f64);
    if !ui_state.is_overlay_effectively_enabled() {
        win.orderOut(None);
    }

    Some(raw)
}

/// 绑定 macOS 菜单栏悬停卡片窗口（更高层级、初始隐藏）
pub fn attach_tray_card_window(window: &Window) -> Option<isize> {
    let raw = nswindow_ptr_from_window(window)?;
    let win = unsafe { &*(raw as *const NSWindow) };

    win.setLevel(NSFloatingWindowLevel + 1);
    win.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::Transient
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    win.setOpaque(false);
    win.setBackgroundColor(Some(&NSColor::clearColor()));
    win.orderOut(None);

    Some(raw)
}

/// 启动 macOS 菜单栏状态项与主线程观察协程（确保所有 AppKit API 严格在主线程调用）
pub fn start_macos_host(
    board_ptr: isize,
    card_ptr: isize,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    cx: &mut AsyncApp,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };

    let status_bar = NSStatusBar::systemStatusBar();
    let status_item: Retained<NSStatusItem> =
        status_bar.statusItemWithLength(NSVariableStatusItemLength);
    if let Some(btn) = status_item.button(mtm) {
        let init_title = NSString::from_str(if crate::core::app_identity::IS_DEV {
            "Peek DEV"
        } else {
            "Peek"
        });
        btn.setTitle(&init_title);
    }

    let status_item_raw = Retained::into_raw(status_item) as usize;
    let state_arc = Arc::clone(&ui_state);
    let store_arc = Arc::clone(&store);

    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut board_enter: Option<Instant> = None;
        let mut board_leave: Option<Instant> = None;
        let mut menu_enter: Option<Instant> = None;
        let mut menu_leave: Option<Instant> = None;
        let mut last_menu_anchor: Option<NSRect> = None;
        let mut last_ver: u64 = 0;
        let mut last_ui_ver: u64 = 0;
        let mut last_theme_check = Instant::now();
        let mut last_overlay_visible = true;

        loop {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;

            if state_arc.is_quit_requested() {
                store_arc.flush_novel_progress();
                break;
            }

            if last_theme_check.elapsed() >= Duration::from_millis(1500) {
                last_theme_check = Instant::now();
                state_arc.set_system_light_theme(is_system_light_theme());
            }

            let Some(mtm_now) = MainThreadMarker::new() else {
                continue;
            };

            let cfg = state_arc.config_snapshot();
            let snaps = store_arc.list();
            let ver = store_arc.version();
            let ui_ver = state_arc.ui_version();
            let cursor = NSEvent::mouseLocation();
            let content_info = store_arc.content_layout(ContentScope::Panel);
            let layout_sig = platform::tray_layout_signature_with_content(&snaps, &content_info);

            let board = unsafe { &*(board_ptr as *const NSWindow) };
            let card = unsafe { &*(card_ptr as *const NSWindow) };
            let overlay_enabled = state_arc.is_overlay_effectively_enabled();

            // 1. 桌面展板显隐同步与交互（关闭时隐藏并跳过展板悬停逻辑）
            if overlay_enabled {
                let just_enabled = !last_overlay_visible;
                if just_enabled {
                    board_enter = None;
                    board_leave = None;
                    last_overlay_visible = true;
                }

                let flags = NSEvent::modifierFlags_class();
                let unlocked = is_macos_modifier_pressed(flags, cfg.overlay.drag_modifier);
                state_arc.set_drag_unlocked(unlocked);

                let b_frame = board.frame();
                let cur_edge = state_arc.dock_edge();
                let cur_display = state_arc.display_state();

                // 穿透与拖动模式切换（命中标题栏设置按钮热区时临时解除穿透并禁止窗口背景拖拽）
                let over_settings_btn = is_cursor_over_macos_settings_button(
                    &state_arc,
                    cursor,
                    b_frame,
                    cur_display,
                    cfg.overlay.show_header,
                );
                let through = state_arc.is_click_through() && !unlocked && !over_settings_btn;
                board.setIgnoresMouseEvents(through);
                board.setMovableByWindowBackground(unlocked && !over_settings_btn);
                board.setAlphaValue(state_arc.opacity_ratio() as f64);

                // 主展板贴边滑出 / 收回
                let over_board = point_in_nsrect(cursor, b_frame, 2.0);
                state_arc.set_board_hovered(over_board);
                if cfg.market.enabled && cfg.market.show_chart && !cfg.overlay.text_only {
                    state_arc.set_chart_cursor((over_board && cur_display == BoardDisplayState::Expanded).then(|| {
                        ((cursor.x - b_frame.origin.x).round() as i32,
                         (b_frame.origin.y + b_frame.size.height - cursor.y).round() as i32)
                    }));
                }
                let board_layout_sig = platform::board_layout_signature_with_content(
                    &snaps,
                    &content_info,
                    cfg.overlay.show_header,
                    cfg.overlay.text_only,
                );
                let measured = state_arc.measured_board_heights(board_layout_sig);

                let mut next_display = cur_display;
                if over_board {
                    board_leave = None;
                    let enter = *board_enter.get_or_insert_with(Instant::now);
                    if cur_edge != DockEdge::None
                        && cur_display == BoardDisplayState::DockedEdge
                        && enter.elapsed() >= Duration::from_millis(cfg.dock.clamped_show_delay_ms())
                    {
                        next_display = BoardDisplayState::Expanded;
                        state_arc.set_display_state(next_display);
                    }
                } else {
                    board_enter = None;
                    if !unlocked {
                        let leave = *board_leave.get_or_insert_with(Instant::now);
                        if cur_edge != DockEdge::None
                            && cur_display != BoardDisplayState::DockedEdge
                            && leave.elapsed()
                                >= Duration::from_millis(cfg.dock.clamped_hide_delay_ms())
                        {
                            next_display = BoardDisplayState::DockedEdge;
                            state_arc.set_display_state(next_display);
                        }
                    }
                }
                apply_macos_board_frame(
                    board,
                    &cfg,
                    cur_edge,
                    next_display,
                    &snaps,
                    measured,
                    &state_arc,
                    Some(&content_info),
                );
                if just_enabled {
                    board.orderFrontRegardless();
                }
            } else {
                state_arc.set_board_hovered(false);
                if state_arc.is_drag_unlocked() {
                    state_arc.set_drag_unlocked(false);
                }
                if last_overlay_visible {
                    board.setMovableByWindowBackground(false);
                    board.orderOut(None);
                    board_enter = None;
                    board_leave = None;
                    last_overlay_visible = false;
                }
            }

            // 2. 数据或主指标策略变更时刷新菜单栏状态文字
            if ver != last_ver || ui_ver != last_ui_ver {
                if ver != last_ver {
                    state_arc.notify_ui();
                }
                last_ver = ver;
                last_ui_ver = ui_ver;
                let summary = format_menubar_summary(&snaps, state_arc.primary_metric());
                let item = unsafe { &*(status_item_raw as *const NSStatusItem) };
                if let Some(btn) = item.button(mtm_now) {
                    let title = NSString::from_str(&summary);
                    btn.setTitle(&title);
                }
            }

            // 3. 消费悬停卡片立即收起请求
            let hide_tray_card = state_arc.take_hide_tray_card_request();
            if hide_tray_card {
                card.orderOut(None);
                state_arc.set_tray_card_visible(false);
                last_menu_anchor = None;
                menu_enter = None;
                menu_leave = None;
            }

            // 4. 菜单栏图标 Hover 弹出毛玻璃 GPUI 卡片（独立于桌面展板开关；一键隐匿态统一收起）
            if state_arc.is_all_hidden() {
                if state_arc.is_tray_card_visible() {
                    card.orderOut(None);
                    state_arc.set_tray_card_visible(false);
                }
                last_menu_anchor = None;
                menu_enter = None;
                menu_leave = None;
            } else if !hide_tray_card {
                let status_rect = status_item_screen_rect(status_item_raw);
                let over_icon = status_rect.is_some_and(|r| point_in_nsrect(cursor, r, 4.0));
                let over_card = state_arc.is_tray_card_visible()
                    && point_in_nsrect(cursor, card.frame(), 10.0);

                if over_icon {
                    if let Some(anchor) = status_rect {
                        last_menu_anchor = Some(anchor);
                    }
                    menu_leave = None;
                    let enter = *menu_enter.get_or_insert_with(Instant::now);
                    if !state_arc.is_tray_card_visible()
                        && enter.elapsed()
                            >= Duration::from_millis(cfg.tray.clamped_hover_delay_ms())
                        && let Some(anchor) = status_rect
                    {
                        apply_macos_tray_card_frame(
                            card,
                            &cfg,
                            anchor,
                            &snaps,
                            layout_sig,
                            &state_arc,
                            &content_info,
                        );
                        card.orderFrontRegardless();
                        state_arc.set_tray_card_visible(true);
                    }
                } else if over_card {
                    menu_leave = None;
                } else {
                    menu_enter = None;
                    if state_arc.is_tray_card_visible() {
                        let leave = *menu_leave.get_or_insert_with(Instant::now);
                        if leave.elapsed()
                            >= Duration::from_millis(cfg.tray.clamped_hide_delay_ms())
                        {
                            card.orderOut(None);
                            state_arc.set_tray_card_visible(false);
                            last_menu_anchor = None;
                        }
                    }
                }

                if state_arc.is_tray_card_visible()
                    && let Some(anchor) = status_rect.or(last_menu_anchor)
                {
                    apply_macos_tray_card_frame(
                        card,
                        &cfg,
                        anchor,
                        &snaps,
                        layout_sig,
                        &state_arc,
                        &content_info,
                    );
                }
            }
        }

        let _ = unsafe { Retained::from_raw(status_item_raw as *mut NSStatusItem) };
    })
    .detach();
}

fn is_macos_modifier_pressed(flags: NSEventModifierFlags, modifier: DragModifier) -> bool {
    match modifier {
        DragModifier::Alt => flags.contains(NSEventModifierFlags::Option),
        DragModifier::Ctrl => flags.contains(NSEventModifierFlags::Control),
        DragModifier::Shift => flags.contains(NSEventModifierFlags::Shift),
        DragModifier::CtrlAlt => {
            flags.contains(NSEventModifierFlags::Control)
                && flags.contains(NSEventModifierFlags::Option)
        }
    }
}

fn format_menubar_summary(snapshots: &[QuotaSnapshot], metric_mode: PrimaryMetricMode) -> String {
    let parts: Vec<String> = snapshots
        .iter()
        .take(3)
        .map(|s| {
            let code = match s.provider_id.as_str() {
                "codex" => "CDX",
                "agy" => "AGY",
                "opencode" => "OC",
                other => other,
            };
            match (&s.status, s.select_primary(metric_mode)) {
                (ProviderStatus::Ok, Some(w)) => format!("{code} {:.0}%", w.used_percent),
                (ProviderStatus::RateLimited, _) => format!("{code} 429"),
                _ => format!("{code} --"),
            }
        })
        .collect();
    if crate::core::app_identity::IS_DEV {
        if parts.is_empty() {
            "Peek DEV".to_string()
        } else {
            format!("DEV · {}", parts.join(" · "))
        }
    } else if parts.is_empty() {
        "Peek".to_string()
    } else {
        parts.join(" · ")
    }
}

fn status_item_screen_rect(status_item_raw: usize) -> Option<NSRect> {
    let mtm = MainThreadMarker::new()?;
    let item = unsafe { &*(status_item_raw as *const NSStatusItem) };
    let btn = item.button(mtm)?;
    let win = btn.window()?;
    Some(win.frame())
}

#[allow(clippy::too_many_arguments)]
fn apply_macos_board_frame(
    win: &NSWindow,
    cfg: &crate::core::config::AppConfig,
    edge: DockEdge,
    state: BoardDisplayState,
    snaps: &[QuotaSnapshot],
    measured: BoardMeasuredHeights,
    ui_state: &UiRuntimeState,
    content_info: Option<&ContentLayoutInfo>,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let screen = win.screen().or_else(|| NSScreen::mainScreen(mtm));
    let visible = screen
        .map(|s| s.visibleFrame())
        .unwrap_or_else(|| NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)));
    let max_h = ((visible.size.height - 16.0).floor() as i32).max(220);

    let expanded_w = cfg.overlay.expanded_width.max(120);
    let min_expanded_h = if cfg.overlay.text_only || !cfg.overlay.show_header {
        40
    } else {
        96
    };
    let expanded_h = measured
        .expanded
        .unwrap_or_else(|| match content_info {
            Some(info) => {
                platform::estimate_board_logical_height_with_content(cfg, Some(snaps), info)
            }
            None => platform::estimate_board_logical_height(cfg, Some(snaps)),
        })
        .clamp(min_expanded_h, max_h);
    let strip = cfg.dock.peek_strip_px.max(6);

    let (target_w, target_h) = match state {
        BoardDisplayState::DockedEdge => match edge {
            DockEdge::Left | DockEdge::Right => (strip, expanded_h),
            DockEdge::Top => (expanded_w, strip),
            DockEdge::None => (expanded_w, expanded_h),
        },
        BoardDisplayState::Expanded => (expanded_w, expanded_h),
    };

    ui_state.set_board_layout(BoardLayoutMetrics {
        align_right: edge == DockEdge::Right,
        align_bottom: false,
        target_width: target_w as f32,
        target_height: target_h as f32,
        expanded_width: expanded_w as f32,
        expanded_height: expanded_h as f32,
    });

    let cur = win.frame();
    let w = target_w as f64;
    let h = target_h as f64;
    let (x, y) = match edge {
        DockEdge::Right => (visible.origin.x + visible.size.width - w, cur.origin.y),
        DockEdge::Left => (visible.origin.x, cur.origin.y),
        DockEdge::Top => (cur.origin.x, visible.origin.y + visible.size.height - h),
        DockEdge::None => (cur.origin.x, cur.origin.y),
    };

    if (cur.origin.x - x).abs() > 0.5
        || (cur.origin.y - y).abs() > 0.5
        || (cur.size.width - w).abs() > 0.5
        || (cur.size.height - h).abs() > 0.5
    {
        win.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)), true);
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_macos_tray_card_frame(
    card: &NSWindow,
    cfg: &crate::core::config::AppConfig,
    anchor: NSRect,
    snaps: &[QuotaSnapshot],
    layout_sig: u64,
    ui_state: &UiRuntimeState,
    content_info: &ContentLayoutInfo,
) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let screen = card.screen().or_else(|| NSScreen::mainScreen(mtm));
    let visible = screen
        .map(|s| s.visibleFrame())
        .unwrap_or_else(|| NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(1440.0, 900.0)));
    let max_h = ((visible.size.height - 16.0).floor() as i32).max(220);

    let cw = cfg.tray.hover_card_width as f64;
    let ch = ui_state
        .measured_tray_card_height(layout_sig)
        .unwrap_or_else(|| {
            platform::estimate_tray_card_logical_height_with_content(
                cfg,
                Some(snaps),
                content_info,
            )
        })
        .clamp(120, max_h) as f64;
    let x = (anchor.origin.x + anchor.size.width / 2.0 - cw / 2.0).max(8.0);
    let y = (anchor.origin.y - ch - 6.0).max(8.0);

    let cur = card.frame();
    if (cur.origin.x - x).abs() > 0.5
        || (cur.origin.y - y).abs() > 0.5
        || (cur.size.width - cw).abs() > 0.5
        || (cur.size.height - ch).abs() > 0.5
    {
        card.setFrame_display(NSRect::new(NSPoint::new(x, y), NSSize::new(cw, ch)), true);
    }
}

fn is_cursor_over_macos_settings_button(
    ui_state: &UiRuntimeState,
    cursor: NSPoint,
    board_frame: NSRect,
    display_state: BoardDisplayState,
    show_header: bool,
) -> bool {
    if !show_header || display_state == BoardDisplayState::DockedEdge {
        return false;
    }
    let Some(hot) = ui_state.settings_button_rect() else {
        return false;
    };
    let rect = NSRect::new(
        NSPoint::new(
            board_frame.origin.x + hot.left as f64,
            board_frame.origin.y + board_frame.size.height - hot.bottom as f64,
        ),
        NSSize::new(
            (hot.right - hot.left).max(0.0) as f64,
            (hot.bottom - hot.top).max(0.0) as f64,
        ),
    );
    point_in_nsrect(cursor, rect, 0.0)
}

fn point_in_nsrect(pt: NSPoint, r: NSRect, pad: f64) -> bool {
    pt.x >= r.origin.x - pad
        && pt.x <= r.origin.x + r.size.width + pad
        && pt.y >= r.origin.y - pad
        && pt.y <= r.origin.y + r.size.height + pad
}

const APPLY_UPDATE_SCRIPT: &str = r#"#!/bin/sh
PID="$1"
SOURCE="$2"
TARGET="$3"
WORKDIR="$4"
MODE="$5"
i=0
while kill -0 "$PID" 2>/dev/null; do
    i=$((i + 1))
    if [ "$i" -ge 75 ]; then
        exit 1
    fi
    sleep 0.2
done
if [ "$MODE" = "app" ]; then
    BACKUP="${TARGET}.bak"
    rm -rf "$BACKUP"
    if [ -e "$TARGET" ]; then
        mv "$TARGET" "$BACKUP" || exit 1
    fi
    if ! mv "$SOURCE" "$TARGET"; then
        rm -rf "$TARGET"
        if [ -e "$BACKUP" ]; then
            mv "$BACKUP" "$TARGET"
        fi
        exit 1
    fi
    rm -rf "$BACKUP"
    open -n "$TARGET"
else
    BACKUP="${TARGET}.bak"
    rm -f "$BACKUP"
    cp -p "$TARGET" "$BACKUP" || exit 1
    if cp "$SOURCE" "$TARGET" && chmod +x "$TARGET"; then
        rm -f "$BACKUP"
    else
        cp -p "$BACKUP" "$TARGET"
        rm -f "$BACKUP"
        exit 1
    fi
    rm -f "$SOURCE"
    cd "$WORKDIR" && nohup "$TARGET" >/dev/null 2>&1 &
fi
rm -f "$0"
"#;

fn current_app_bundle(exe: &Path) -> Option<PathBuf> {
    for ancestor in exe.ancestors() {
        if ancestor.extension().and_then(|ext| ext.to_str()) == Some("app") {
            let macos_dir = ancestor.join("Contents").join("MacOS");
            if exe.starts_with(&macos_dir) {
                return Some(ancestor.to_path_buf());
            }
        }
    }
    None
}

fn probe_directory_writable(directory: &Path) -> Result<(), String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let probe_path = directory.join(format!(
        ".peek-panel-write-probe-{}-{nanos}",
        std::process::id()
    ));
    fs::write(&probe_path, b"probe")
        .map_err(|_| crate::tr!("platform.dir_write_probe_failed").into_owned())?;
    if fs::remove_file(&probe_path).is_err() {
        let _ = fs::remove_file(&probe_path);
        return Err(crate::tr!("platform.probe_cleanup_failed").into_owned());
    }
    Ok(())
}

/// 探测当前程序（`*.app` 所在父目录或裸二进制所在目录）是否可写
pub fn check_self_update_writable() -> Result<(), String> {
    let exe = std::env::current_exe()
        .map_err(|_| crate::tr!("platform.exe_path_failed").into_owned())?;
    let directory = if let Some(app_bundle) = current_app_bundle(&exe) {
        app_bundle
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| crate::tr!("platform.app_dir_failed").into_owned())?
    } else {
        exe.parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| crate::tr!("platform.current_dir_failed").into_owned())?
    };
    probe_directory_writable(&directory)
}

/// 写入并拉起独立 `/bin/sh` 替换助手，等待当前进程退出后覆盖安装并重启
pub fn launch_staged_update_installer(staged_path: &Path) -> Result<(), String> {
    if !staged_path.exists() {
        return Err(crate::tr!("platform.staged_pkg_missing").into_owned());
    }
    let current_exe = std::env::current_exe()
        .map_err(|_| crate::tr!("platform.exe_path_failed").into_owned())?;
    let app_bundle = current_app_bundle(&current_exe);

    let (mode, source, target, work_dir) = if let Some(app) = app_bundle {
        if !staged_path.is_dir() {
            return Err(crate::tr!("platform.staged_not_app").into_owned());
        }
        let work_dir = app
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| crate::tr!("platform.app_dir_failed").into_owned())?;
        (
            "app",
            staged_path.to_path_buf(),
            app,
            work_dir,
        )
    } else {
        let source = if staged_path.is_dir() {
            let binary = staged_path
                .join("Contents")
                .join("MacOS")
                .join("peek-panel");
            if !binary.is_file() {
                return Err(crate::tr!("platform.pkg_exe_missing").into_owned());
            }
            binary
        } else {
            staged_path.to_path_buf()
        };
        let work_dir = current_exe
            .parent()
            .map(Path::to_path_buf)
            .ok_or_else(|| crate::tr!("platform.current_dir_failed").into_owned())?;
        ("bin", source, current_exe, work_dir)
    };

    let updates_dir = crate::core::updater::updates_root_dir();
    fs::create_dir_all(&updates_dir)
        .map_err(|_| crate::tr!("platform.helper_dir_failed").into_owned())?;
    let script_path = updates_dir.join("apply-update.sh");
    fs::write(&script_path, APPLY_UPDATE_SCRIPT)
        .map_err(|_| crate::tr!("platform.script_write_failed").into_owned())?;
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755))
            .map_err(|_| crate::tr!("platform.script_chmod_failed").into_owned())?;
    }

    let script_arg = script_path.to_string_lossy().to_string();
    let source_arg = source.to_string_lossy().to_string();
    let target_arg = target.to_string_lossy().to_string();
    let work_dir_arg = work_dir.to_string_lossy().to_string();
    let pid_arg = std::process::id().to_string();

    Command::new("/bin/sh")
        .arg(&script_arg)
        .arg(&pid_arg)
        .arg(&source_arg)
        .arg(&target_arg)
        .arg(&work_dir_arg)
        .arg(mode)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|_| crate::tr!("platform.helper_start_failed").into_owned())
}

#[allow(dead_code)]
fn _keep_c_void(_: *mut c_void) {}
