use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

use crate::core::config::{DefaultViewMode, DragModifier};
use crate::core::model::{BoardDisplayState, DockEdge};
use crate::core::scheduler::SnapshotStore;
use crate::platform::{self, UiRuntimeState};
use crate::platform::windows::taskbar::TaskbarHandle;
use crate::platform::windows::tray::TrayHandle;
use crate::platform::windows::{desk, dock};

const TRAY_ICON_HOVER_PAD: i32 = 4;

/// 托盘图标悬停命中跟踪：
/// Windows 11 在图标隐藏且溢出浮层未打开时，`Shell_NotifyIconGetRect` 仍可能返回 S_OK
/// 并给出任务栏 ^ 按钮矩形；Shell 只会在光标真正位于本图标上时向回调窗口投递
/// WM_MOUSEMOVE，因此必须先收到该确认信号，才把对应矩形视为真实图标位置。
struct TrayIconHoverTracker {
    last_shell_seq: u64,
    active_rect: Option<RECT>,
}

impl TrayIconHoverTracker {
    fn new(shell_seq: u64) -> Self {
        Self {
            last_shell_seq: shell_seq,
            active_rect: None,
        }
    }

    fn reset(&mut self, shell_seq: u64) {
        self.last_shell_seq = shell_seq;
        self.active_rect = None;
    }

    fn update(
        &mut self,
        cursor: POINT,
        icon_rect: Option<RECT>,
        shell_seq: u64,
        pad: i32,
    ) -> Option<RECT> {
        let shell_moved_over_icon = shell_seq != self.last_shell_seq;
        self.last_shell_seq = shell_seq;

        let hit_rect = icon_rect.filter(|r| point_in_rect(cursor, inflate_rect(*r, pad)));
        let Some(hit_rect) = hit_rect else {
            self.active_rect = None;
            return None;
        };

        if shell_moved_over_icon {
            self.active_rect = Some(hit_rect);
            return Some(hit_rect);
        }

        if self.active_rect == Some(hit_rect) {
            return Some(hit_rect);
        }

        self.active_rect = None;
        None
    }
}

/// 启动全局轻量观察线程（16ms 轮询）：
/// 1. 检测修饰键按下/松开 -> 动态切换 WS_EX_TRANSPARENT
/// 2. 穿透态下检测主展板 Hover / QQ 贴边小边触发滑出与收回
/// 3. 检测托盘图标或任务栏内联条 Hover -> 在锚点正上方显示/隐藏 Argus 风格卡片
/// 4. 额度数据更新时刷新托盘图标
pub fn start_observer_thread(
    board_hwnd: HWND,
    tray_card_hwnd: HWND,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    tray_handle: TrayHandle,
    taskbar_handle: TaskbarHandle,
) {
    let board_raw = board_hwnd.0 as isize;
    let card_raw = tray_card_hwnd.0 as isize;

    std::thread::Builder::new()
        .name("peek-panel-observer".to_string())
        .spawn(move || {
            let board = HWND(board_raw as *mut core::ffi::c_void);
            let card = HWND(card_raw as *mut core::ffi::c_void);
            run_observer_loop(board, card, ui_state, store, tray_handle, taskbar_handle);
        })
        .ok();
}

fn run_observer_loop(
    board: HWND,
    card: HWND,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    tray_handle: TrayHandle,
    taskbar_handle: TaskbarHandle,
) {
    let mut board_enter_since: Option<Instant> = None;
    let mut board_leave_since: Option<Instant> = None;

    let mut tray_enter_since: Option<Instant> = None;
    let mut tray_leave_since: Option<Instant> = None;
    let mut last_tray_anchor: Option<RECT> = None;
    let mut tray_hover_tracker = TrayIconHoverTracker::new(tray_handle.hover_seq());

    let mut last_store_version: u64 = 0;
    let mut last_ui_version: u64 = 0;
    let mut cfg = ui_state.config_snapshot();
    let mut snaps = store.list();
    let mut last_canvas_rect: Option<RECT> = None;
    let mut was_dragging = false;
    let mut prev_dock_enabled = ui_state.is_dock_enabled();
    let mut last_theme_check = Instant::now();
    let mut last_overlay_visible = true;

    loop {
        if ui_state.is_quit_requested() {
            tray_handle.request_quit();
            break;
        }

        // 低频（每 1.5s）刷新系统深浅主题缓存，系统切换主题时自动通知 UI
        if last_theme_check.elapsed() >= Duration::from_millis(1500) {
            last_theme_check = Instant::now();
            ui_state.set_system_light_theme(platform::is_system_light_theme());
        }

        // 1. 数据更新或全局指标策略变更 -> 刷新本地快照缓存、托盘提示、任务栏条，并即时唤醒展板重绘
        let ver = store.version();
        let ui_ver = ui_state.ui_version();
        if ver != last_store_version || ui_ver != last_ui_version {
            let store_changed = ver != last_store_version;
            last_store_version = ver;
            if store_changed {
                snaps = store.list();
            }
            let peak = store.peak_used_percent_for(ui_state.primary_metric());
            tray_handle.request_icon_refresh(peak);
            taskbar_handle.request_redraw();
            if store_changed {
                ui_state.notify_ui();
            }
        }

        // 2. 桌面展板总开关显隐同步
        let overlay_enabled = ui_state.is_overlay_enabled();
        if overlay_enabled {
            if !last_overlay_visible {
                board_enter_since = None;
                board_leave_since = None;
                let edge = ui_state.dock_edge();
                let display = ui_state.display_state();
                let board_layout_sig = platform::board_layout_signature(
                    &snaps,
                    cfg.overlay.show_header,
                    cfg.overlay.text_only,
                );
                let measured = ui_state.measured_board_heights(board_layout_sig);
                let geom = dock::compute_board_geometry(
                    board,
                    &cfg,
                    edge,
                    display,
                    Some(&snaps),
                    measured,
                    None,
                );
                ui_state.set_board_layout(geom.layout);
                last_canvas_rect = Some(geom.canvas_rect);
                desk::move_and_resize_no_activate(board, geom.canvas_rect);
                desk::apply_overlay_style(board, true);
                desk::set_window_visible_no_activate(board, true);
                last_overlay_visible = true;
            }
        } else if last_overlay_visible {
            desk::cancel_drag_if_active();
            desk::set_window_visible_no_activate(board, false);
            desk::apply_overlay_style(board, true);
            ui_state.set_drag_unlocked(false);
            board_enter_since = None;
            board_leave_since = None;
            last_canvas_rect = None;
            was_dragging = false;
            last_overlay_visible = false;
        }

        // 3. 检测修饰键与拖拽状态（关闭桌面展板时跳过）
        let modifier_down = overlay_enabled && is_drag_modifier_pressed(cfg.overlay.drag_modifier);
        let dragging = overlay_enabled && desk::is_dragging();
        let unlocked = overlay_enabled && (modifier_down || dragging);
        if overlay_enabled {
            ui_state.set_drag_unlocked(unlocked);
        } else if ui_state.is_drag_unlocked() {
            ui_state.set_drag_unlocked(false);
        }

        let drag_finished = was_dragging && !dragging;
        if drag_finished {
            last_canvas_rect = None;
        }
        was_dragging = dragging;

        // 仅在 UI 状态/配置版本变更或拖拽结束时刷新配置副本，避免每 16ms 深拷贝 AppConfig
        let ui_ver = ui_state.ui_version();
        if ui_ver != last_ui_version || drag_finished {
            last_ui_version = ui_ver;
            cfg = ui_state.config_snapshot();
        }

        // 4. 消费托盘/任务栏悬停卡片立即收起请求
        let hide_tray_card = ui_state.take_hide_tray_card_request();
        if hide_tray_card {
            desk::set_window_visible_no_activate(card, false);
            ui_state.set_tray_card_visible(false);
            last_tray_anchor = None;
            tray_enter_since = None;
            tray_leave_since = None;
        }

        let mut cursor = POINT::default();
        let cursor_ok = unsafe { GetCursorPos(&mut cursor).is_ok() };

        let dock_enabled = ui_state.is_dock_enabled();
        let dock_just_enabled = overlay_enabled && !prev_dock_enabled && dock_enabled;
        prev_dock_enabled = dock_enabled;

        // 5. 主展板几何、穿透与三态 Hover/贴边逻辑（关闭桌面展板时整体跳过）
        if overlay_enabled {
            let mut cur_edge = ui_state.dock_edge();
            let mut cur_display = ui_state.display_state();
            let default_mode = ui_state.default_mode();
            let board_layout_sig = platform::board_layout_signature(
                &snaps,
                cfg.overlay.show_header,
                cfg.overlay.text_only,
            );
            let measured = ui_state.measured_board_heights(board_layout_sig);

            // 同步固定透明画布（日常展开/收起期间 canvas_rect 恒定不变，零 SwapChain 重建）
            let mut geom = dock::compute_board_geometry(
                board,
                &cfg,
                cur_edge,
                cur_display,
                Some(&snaps),
                measured,
                None,
            );

            // 「靠边自动隐藏」由关闭切换为开启时，检测当前可见面板是否已在左/右/上边缘阈值内
            if dock_just_enabled && !dragging && cur_edge == DockEdge::None {
                let snapped = dock::detect_snap_edge_for_window(
                    board,
                    geom.visible_rect,
                    cfg.dock.snap_threshold_px,
                );
                if snapped != DockEdge::None {
                    ui_state.set_dock_edge(snapped);
                    cur_edge = snapped;
                    cur_display = BoardDisplayState::DockedEdge;
                    board_enter_since = None;
                    board_leave_since = None;
                    geom = dock::compute_board_geometry(
                        board,
                        &cfg,
                        cur_edge,
                        cur_display,
                        Some(&snaps),
                        measured,
                        None,
                    );
                    ui_state.set_display_and_layout(BoardDisplayState::DockedEdge, geom.layout);
                }
            }

            if !dragging {
                ui_state.set_board_layout(geom.layout);
                if last_canvas_rect != Some(geom.canvas_rect) {
                    desk::move_and_resize_no_activate(board, geom.canvas_rect);
                    last_canvas_rect = Some(geom.canvas_rect);
                }
            }

            if cursor_ok {
                let over_board = point_in_rect(cursor, inflate_rect(geom.visible_rect, 2));
                let over_settings_btn = !dragging
                    && over_board
                    && cur_display != BoardDisplayState::DockedEdge
                    && cfg.overlay.show_header
                    && dock::is_point_in_settings_button(board, &ui_state, cursor);

                // 透明画布空白区始终保持穿透；仅当鼠标落在可见面板内且命中设置按钮/解锁/关闭穿透时接收点击
                let effective_through = if dragging {
                    false
                } else if !over_board {
                    true
                } else if over_settings_btn {
                    false
                } else {
                    ui_state.is_click_through() && !unlocked
                };
                desk::apply_overlay_style(board, effective_through);

                if !dragging {
                    if over_board {
                        board_leave_since = None;
                        let enter = *board_enter_since.get_or_insert_with(Instant::now);

                        if cur_edge != DockEdge::None
                            && cur_display == BoardDisplayState::DockedEdge
                        {
                            if enter.elapsed()
                                >= Duration::from_millis(cfg.dock.clamped_show_delay_ms())
                            {
                                let target_state = if default_mode == DefaultViewMode::Expanded
                                    || cfg.hover.expand_on_hover
                                {
                                    BoardDisplayState::Expanded
                                } else {
                                    BoardDisplayState::Compact
                                };
                                let next = dock::compute_board_geometry(
                                    board,
                                    &cfg,
                                    cur_edge,
                                    target_state,
                                    Some(&snaps),
                                    measured,
                                    None,
                                );
                                ui_state.set_display_and_layout(target_state, next.layout);
                            }
                        } else if cur_edge == DockEdge::None
                            && default_mode == DefaultViewMode::Compact
                            && cfg.hover.expand_on_hover
                            && cur_display == BoardDisplayState::Compact
                            && enter.elapsed()
                                >= Duration::from_millis(cfg.hover.clamped_enter_delay_ms())
                        {
                            let next = dock::compute_board_geometry(
                                board,
                                &cfg,
                                cur_edge,
                                BoardDisplayState::Expanded,
                                Some(&snaps),
                                measured,
                                None,
                            );
                            ui_state
                                .set_display_and_layout(BoardDisplayState::Expanded, next.layout);
                        }
                    } else {
                        board_enter_since = None;
                        if !unlocked {
                            let leave = *board_leave_since.get_or_insert_with(Instant::now);
                            if cur_edge != DockEdge::None
                                && cur_display != BoardDisplayState::DockedEdge
                            {
                                if leave.elapsed()
                                    >= Duration::from_millis(cfg.dock.clamped_hide_delay_ms())
                                {
                                    let next = dock::compute_board_geometry(
                                        board,
                                        &cfg,
                                        cur_edge,
                                        BoardDisplayState::DockedEdge,
                                        Some(&snaps),
                                        measured,
                                        None,
                                    );
                                    ui_state.set_display_and_layout(
                                        BoardDisplayState::DockedEdge,
                                        next.layout,
                                    );
                                }
                            } else if cur_edge == DockEdge::None
                                && default_mode == DefaultViewMode::Compact
                                && cur_display == BoardDisplayState::Expanded
                                && leave.elapsed()
                                    >= Duration::from_millis(cfg.hover.clamped_leave_delay_ms())
                            {
                                let next = dock::compute_board_geometry(
                                    board,
                                    &cfg,
                                    cur_edge,
                                    BoardDisplayState::Compact,
                                    Some(&snaps),
                                    measured,
                                    None,
                                );
                                ui_state.set_display_and_layout(
                                    BoardDisplayState::Compact,
                                    next.layout,
                                );
                            }
                        }
                    }
                }
            }
        }

        // 6. 托盘图标 & 任务栏内联状态条 Hover 探测（独立于桌面展板开关）
        if cursor_ok && !dragging && !hide_tray_card {
            let layout_sig = platform::snapshots_layout_signature(&snaps);
            let tray_shell_seq = tray_handle.hover_seq();
            let tray_icon_rect = if cfg.tray.enabled {
                tray_handle.icon_rect()
            } else {
                None
            };
            let over_tray_icon = tray_hover_tracker.update(
                cursor,
                tray_icon_rect,
                tray_shell_seq,
                TRAY_ICON_HOVER_PAD,
            );

            if cfg.tray.enabled || ui_state.is_taskbar_enabled() {
                let over_taskbar_strip = taskbar_handle
                    .screen_rect()
                    .and_then(|r| point_in_rect(cursor, inflate_rect(r, 2)).then_some(r));
                taskbar_handle.set_hovered(over_taskbar_strip.is_some());

                let anchor_rect = over_taskbar_strip.or(over_tray_icon);

                let mut card_rect = RECT::default();
                let over_card = ui_state.is_tray_card_visible()
                    && unsafe { GetWindowRect(card, &mut card_rect).is_ok() }
                    && point_in_rect(cursor, inflate_rect(card_rect, 10));

                if let Some(anchor) = anchor_rect {
                    last_tray_anchor = Some(anchor);
                    tray_leave_since = None;
                    let enter = *tray_enter_since.get_or_insert_with(Instant::now);
                    if !ui_state.is_tray_card_visible()
                        && enter.elapsed() >= Duration::from_millis(cfg.tray.clamped_hover_delay_ms())
                    {
                        let card_h = ui_state
                            .measured_tray_card_height(layout_sig)
                            .unwrap_or_else(|| {
                                platform::estimate_tray_card_logical_height(&cfg, Some(&snaps))
                            });
                        let target = dock::compute_tray_card_rect(
                            card,
                            anchor,
                            cfg.tray.hover_card_width,
                            card_h,
                        );
                        desk::move_and_resize_no_activate(card, target);
                        desk::set_window_visible_no_activate(card, true);
                        ui_state.set_tray_card_visible(true);
                    }
                } else if over_card {
                    tray_leave_since = None;
                } else {
                    tray_enter_since = None;
                    if ui_state.is_tray_card_visible() {
                        let leave = *tray_leave_since.get_or_insert_with(Instant::now);
                        if leave.elapsed()
                            >= Duration::from_millis(cfg.tray.clamped_hide_delay_ms())
                        {
                            desk::set_window_visible_no_activate(card, false);
                            ui_state.set_tray_card_visible(false);
                            last_tray_anchor = None;
                        }
                    }
                }

                // 卡片展示期间若实测高度上报或数据刷新导致内容高度变化，即时同步尺寸与位置
                if ui_state.is_tray_card_visible()
                    && let Some(anchor) = anchor_rect.or(last_tray_anchor)
                {
                    let card_h = ui_state
                        .measured_tray_card_height(layout_sig)
                        .unwrap_or_else(|| {
                            platform::estimate_tray_card_logical_height(&cfg, Some(&snaps))
                        });
                    let target = dock::compute_tray_card_rect(
                        card,
                        anchor,
                        cfg.tray.hover_card_width,
                        card_h,
                    );
                    desk::move_and_resize_no_activate(card, target);
                }
            } else {
                tray_hover_tracker.reset(tray_shell_seq);
                if ui_state.is_tray_card_visible() {
                    desk::set_window_visible_no_activate(card, false);
                    ui_state.set_tray_card_visible(false);
                    last_tray_anchor = None;
                }
            }
        }

        std::thread::sleep(Duration::from_millis(16));
    }
}

fn is_drag_modifier_pressed(modifier: DragModifier) -> bool {
    unsafe {
        let alt = (GetAsyncKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0;
        let ctrl = (GetAsyncKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0;
        let shift = (GetAsyncKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0;
        match modifier {
            DragModifier::Alt => alt,
            DragModifier::Ctrl => ctrl,
            DragModifier::Shift => shift,
            DragModifier::CtrlAlt => ctrl && alt,
        }
    }
}

fn point_in_rect(pt: POINT, r: RECT) -> bool {
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
}

fn inflate_rect(r: RECT, pad: i32) -> RECT {
    RECT {
        left: r.left - pad,
        top: r.top - pad,
        right: r.right + pad,
        bottom: r.bottom + pad,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn point(x: i32, y: i32) -> POINT {
        POINT { x, y }
    }

    #[test]
    fn hidden_icon_closed_overflow_chevron_rect_never_triggers() {
        let chevron = rect(1823, 1392, 1855, 1440);
        let mut tracker = TrayIconHoverTracker::new(7);
        // 图标隐藏在溢出区且浮层未打开：GetRect 返回 ^ 按钮矩形，但不会收到本图标的 WM_MOUSEMOVE
        for _ in 0..5 {
            assert_eq!(
                tracker.update(point(1830, 1410), Some(chevron), 7, 4),
                None
            );
        }
    }

    #[test]
    fn visible_icon_requires_shell_mouse_move_and_tracks_until_leave() {
        let icon = rect(2200, 1392, 2232, 1440);
        let mut tracker = TrayIconHoverTracker::new(0);
        // 仅凭 GetRect 命中、尚未收到 Shell 的 WM_MOUSEMOVE 回调时不触发
        assert_eq!(tracker.update(point(2210, 1410), Some(icon), 0, 4), None);
        // 收到本图标的 WM_MOUSEMOVE 回调后确认悬停
        assert_eq!(
            tracker.update(point(2210, 1410), Some(icon), 1, 4),
            Some(icon)
        );
        // 光标停留在图标上、无新回调时保持悬停
        assert_eq!(
            tracker.update(point(2211, 1411), Some(icon), 1, 4),
            Some(icon)
        );
        // 光标离开图标区域后清除悬停与激活状态
        assert_eq!(
            tracker.update(point(2100, 1410), Some(icon), 1, 4),
            None
        );
        // 再次仅凭 GetRect 返回矩形移入，仍需等待新的 Shell 回调确认
        assert_eq!(
            tracker.update(point(2210, 1410), Some(icon), 1, 4),
            None
        );
    }

    #[test]
    fn overflow_open_real_icon_rect_shows_card_and_closing_rejects_chevron() {
        let flyout_icon = rect(1900, 1200, 1932, 1248);
        let chevron = rect(1823, 1392, 1855, 1440);
        let mut tracker = TrayIconHoverTracker::new(4);
        // 点击 ^ 展开溢出浮层后，光标移到浮层内真正的 peek-panel 图标：
        // Shell 投递 WM_MOUSEMOVE，且 GetRect 返回浮层内真实图标矩形 -> 正常触发
        assert_eq!(
            tracker.update(point(1910, 1220), Some(flyout_icon), 5, 4),
            Some(flyout_icon)
        );
        // 浮层收起后 GetRect 变为任务栏 ^ 按钮矩形，即使光标落在 ^ 上也不得继续误判
        assert_eq!(
            tracker.update(point(1830, 1410), Some(chevron), 5, 4),
            None
        );
    }

    #[test]
    fn rect_change_invalidates_previous_hover_confirmation() {
        let pinned_icon = rect(2200, 1392, 2232, 1440);
        let chevron = rect(1823, 1392, 1855, 1440);
        let mut tracker = TrayIconHoverTracker::new(10);
        assert_eq!(
            tracker.update(point(2210, 1410), Some(pinned_icon), 11, 4),
            Some(pinned_icon)
        );
        // 图标由任务栏固定区变为隐藏后，矩形切换到 ^ 按钮，不能沿用旧的确认状态
        assert_eq!(
            tracker.update(point(2210, 1410), Some(chevron), 11, 4),
            None
        );
        assert_eq!(
            tracker.update(point(1830, 1410), Some(chevron), 11, 4),
            None
        );
    }

    #[test]
    fn missing_or_hidden_icon_rect_resets_state() {
        let icon = rect(2200, 1392, 2232, 1440);
        let mut tracker = TrayIconHoverTracker::new(20);
        assert_eq!(
            tracker.update(point(2210, 1410), Some(icon), 21, 4),
            Some(icon)
        );
        // S_FALSE/失败或配置禁用时 icon_rect 为 None
        assert_eq!(tracker.update(point(2210, 1410), None, 21, 4), None);
        // 之后恢复矩形仍需重新收到 Shell 回调
        assert_eq!(
            tracker.update(point(2210, 1410), Some(icon), 21, 4),
            None
        );
    }
}
