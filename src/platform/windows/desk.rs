use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::Window;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWM_WINDOW_CORNER_PREFERENCE, DWMWA_CAPTION_COLOR, DWMWA_COLOR_DEFAULT,
    DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    DWMWCP_ROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{RDW_FRAME, RDW_INVALIDATE, RedrawWindow};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetCursorPos, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect,
    HICON, HWND_TOPMOST, ICON_BIG, ICON_SMALL, IMAGE_ICON, IsIconic, IsWindow, LR_DEFAULTCOLOR,
    LR_SHARED, LWA_ALPHA, LoadImageW, MA_NOACTIVATE, SM_CXICON, SM_CXSMICON, SM_CYICON,
    SM_CYSMICON, SW_HIDE, SW_RESTORE, SW_SHOW, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetForegroundWindow,
    SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow, WM_CAPTURECHANGED,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_SETICON, WS_CLIPCHILDREN,
    WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_EX_TRANSPARENT, WS_EX_WINDOWEDGE, WS_POPUP, WS_VISIBLE,
};
use windows::core::{BOOL, PCWSTR};

use crate::core::model::{BoardDisplayState, DockEdge};
use crate::platform::{BoardMeasuredHeights, UiRuntimeState};
use crate::platform::windows::dock;

const BOARD_SUBCLASS_ID: usize = 0x5045_454B; // "PEEK"

static BOARD_UI_STATE: OnceLock<Arc<UiRuntimeState>> = OnceLock::new();
static APPLIED_ALPHA: AtomicU8 = AtomicU8::new(0);
static APPLIED_THROUGH: AtomicBool = AtomicBool::new(false);
static IS_DRAGGING: AtomicBool = AtomicBool::new(false);
static DRAG_ANCHOR: Mutex<Option<DragAnchor>> = Mutex::new(None);

#[derive(Clone, Copy)]
struct DragAnchor {
    cursor_start: POINT,
    win_start_x: i32,
    win_start_y: i32,
    panel: dock::PanelOffsetPx,
}

/// 从 GPUI Window 提取 Win32 HWND
pub fn hwnd_from_window(window: &Window) -> Option<HWND> {
    let handle = HasWindowHandle::window_handle(window).ok()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(win32) => {
            Some(HWND(win32.hwnd.get() as *mut core::ffi::c_void))
        }
        _ => None,
    }
}

/// 当前是否正在拖拽主展板
pub fn is_dragging() -> bool {
    IS_DRAGGING.load(Ordering::Acquire)
}

/// 安全取消进行中的主展板拖拽并释放鼠标捕获
pub fn cancel_drag_if_active() {
    let was_dragging = IS_DRAGGING.swap(false, Ordering::AcqRel);
    if let Ok(mut anchor) = DRAG_ANCHOR.lock() {
        *anchor = None;
    }
    if was_dragging {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

/// 清除默认 WS_OVERLAPPED 幽灵边框，转为纯净 WS_POPUP 浮窗
fn make_borderless_popup(hwnd: HWND, visible: bool) {
    unsafe {
        let mut style = (WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN).0 as isize;
        if visible {
            style |= WS_VISIBLE.0 as isize;
        }
        let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, style);
    }
}

/// 初始化主展板窗口样式、关闭系统阴影圆角（改由 GPUI 绘制）并安装子类化钩子
pub fn install_board_window(hwnd: HWND, ui_state: Arc<UiRuntimeState>) {
    let _ = BOARD_UI_STATE.set(Arc::clone(&ui_state));
    let visible = ui_state.is_overlay_effectively_enabled();
    make_borderless_popup(hwnd, visible);
    disable_dwm_round_corners(hwnd);

    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let base = (ex & !(WS_EX_WINDOWEDGE.0 as isize))
            | (WS_EX_TOPMOST.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_NOACTIVATE.0 as isize)
            | (WS_EX_LAYERED.0 as isize);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, base);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = SetWindowSubclass(hwnd, Some(board_subclass_proc), BOARD_SUBCLASS_ID, 0);
    }

    // 应用初始穿透状态（整体透明度由 GPUI DirectComposition 预乘 Alpha 控制，LWA_ALPHA 保持 255 防冲突）
    apply_overlay_style(hwnd, ui_state.is_click_through());

    // 一次性按最大透明画布定位到初始位置或贴边位置，后续展开/收起不再 Resize HWND
    let cfg = ui_state.config_snapshot();
    let geom = dock::compute_board_geometry(
        hwnd,
        &cfg,
        ui_state.dock_edge(),
        ui_state.display_state(),
        None,
        BoardMeasuredHeights::default(),
        None,
        None,
    );
    ui_state.set_board_layout(geom.layout);
    move_and_resize_no_activate(hwnd, geom.canvas_rect);
    if !visible {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
    }
}

/// 初始化托盘悬停卡片窗口（置顶、无任务栏项、不抢焦点、默认隐藏）
pub fn install_tray_card_window(hwnd: HWND) {
    make_borderless_popup(hwnd, false);
    apply_round_corners(hwnd);
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next = (ex & !(WS_EX_WINDOWEDGE.0 as isize))
            | (WS_EX_TOPMOST.0 as isize)
            | (WS_EX_TOOLWINDOW.0 as isize)
            | (WS_EX_NOACTIVATE.0 as isize);
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            0,
            0,
            320,
            260,
            SWP_NOMOVE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

/// 应用跨进程点击穿透（WS_EX_TRANSPARENT | WS_EX_LAYERED），LWA_ALPHA 保持 255 避免干扰 DirectComposition 透明
pub fn apply_overlay_style(hwnd: HWND, click_through: bool) {
    let prev_through = APPLIED_THROUGH.load(Ordering::Acquire);
    let initialized = APPLIED_ALPHA.load(Ordering::Acquire) != 0;
    if initialized && prev_through == click_through {
        return;
    }

    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let through_bit = WS_EX_TRANSPARENT.0 as isize;
        let layered_bit = WS_EX_LAYERED.0 as isize;

        let next = if click_through {
            ex | layered_bit | through_bit
        } else {
            (ex | layered_bit) & !through_bit
        };

        if next != ex {
            let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next);
        }
        if !initialized {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
        }
    }

    APPLIED_ALPHA.store(255, Ordering::Release);
    APPLIED_THROUGH.store(click_through, Ordering::Release);
}

/// 无焦点移动并调整窗口尺寸（若矩形未变化则跳过，避免多余消息与 SwapChain 重建）
pub fn move_and_resize_no_activate(hwnd: HWND, rect: RECT) {
    let mut cur = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut cur).is_ok() } && cur == rect {
        return;
    }
    let width = (rect.right - rect.left).max(4);
    let height = (rect.bottom - rect.top).max(4);
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            rect.left,
            rect.top,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

/// 显示或隐藏浮窗（不抢占当前前台焦点）
pub fn set_window_visible_no_activate(hwnd: HWND, visible: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
    }
}

/// 关闭透明画布窗口的系统圆角与外阴影，避免大透明画布出现矩形阴影框
pub fn disable_dwm_round_corners(hwnd: HWND) {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_DONOTROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

/// 启用 Windows 11 系统圆角
pub fn apply_round_corners(hwnd: HWND) {
    let pref: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&pref as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
    }
}

/// 从当前可执行文件内嵌资源（ID = 1，对应 build.rs）加载指定尺寸的应用图标。
/// 使用 LR_SHARED 由系统托管生命周期，避免反复打开窗口造成句柄泄漏或误释放正在使用的图标。
pub fn load_embedded_app_icon(cx: i32, cy: i32) -> Option<HICON> {
    unsafe {
        let hmodule = GetModuleHandleW(None).ok()?;
        let handle = LoadImageW(
            Some(hmodule.into()),
            PCWSTR::from_raw(std::ptr::without_provenance::<u16>(1)),
            IMAGE_ICON,
            cx,
            cy,
            LR_DEFAULTCOLOR | LR_SHARED,
        )
        .ok()?;
        if handle.0.is_null() {
            None
        } else {
            Some(HICON(handle.0))
        }
    }
}

/// 应用设置主窗口标题栏明暗模式与自定义标题栏底色，并立即重绘标题栏
pub fn apply_settings_window_theme(hwnd: HWND, light: bool, caption_rgb: Option<u32>) {
    let dark = BOOL::from(!light);
    // 0xRRGGBB -> COLORREF（0x00BBGGRR）
    let caption_color = match caption_rgb {
        Some(rgb) => {
            let r = (rgb >> 16) & 0xFF;
            let g = (rgb >> 8) & 0xFF;
            let b = rgb & 0xFF;
            (b << 16) | (g << 8) | r
        }
        None => DWMWA_COLOR_DEFAULT,
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            size_of::<BOOL>() as u32,
        );
        // Win11 生效，Win10 自动忽略不支持的错误
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_COLOR,
            (&caption_color as *const u32).cast(),
            size_of::<u32>() as u32,
        );
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_FRAME | RDW_INVALIDATE);
    }
}

/// 初始化设置主窗口外观（按应用主题设置标题栏、Win11 圆角与全局统一应用图标）
pub fn install_settings_window(hwnd: HWND, light: bool) {
    apply_settings_window_theme(hwnd, light, None);
    apply_round_corners(hwnd);

    let small_w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let small_h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    if let Some(small_icon) = load_embedded_app_icon(small_w, small_h) {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_SMALL as usize)),
                Some(LPARAM(small_icon.0 as isize)),
            );
        }
    }

    let big_w = unsafe { GetSystemMetrics(SM_CXICON) }.max(32);
    let big_h = unsafe { GetSystemMetrics(SM_CYICON) }.max(32);
    if let Some(big_icon) = load_embedded_app_icon(big_w, big_h) {
        unsafe {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                Some(WPARAM(ICON_BIG as usize)),
                Some(LPARAM(big_icon.0 as isize)),
            );
        }
    }
}

/// 将已打开的设置主窗口恢复并置顶聚焦
pub fn bring_window_to_front(hwnd_raw: isize) {
    if hwnd_raw == 0 {
        return;
    }
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() {
            return;
        }
        let cmd = if IsIconic(hwnd).as_bool() {
            SW_RESTORE
        } else {
            SW_SHOW
        };
        let _ = ShowWindow(hwnd, cmd);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// 主展板 Win32 子类化过程：拦截激活与解锁态拖拽
unsafe extern "system" fn board_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _uid_subclass: usize,
    _ref_data: usize,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN => {
            if let Some(state) = BOARD_UI_STATE.get()
                && state.is_overlay_effectively_enabled()
                && (state.is_drag_unlocked() || !state.is_click_through())
            {
                let mut cursor = POINT::default();
                let mut rect = RECT::default();
                unsafe {
                    let _ = GetCursorPos(&mut cursor);
                }
                // 命中标题栏「设置」按钮热区时交由 GPUI 处理点击，不被窗口拖拽吞掉
                if dock::is_point_in_settings_button(hwnd, state, cursor) {
                    return unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                }
                unsafe {
                    let _ = GetWindowRect(hwnd, &mut rect);
                    let _ = SetCapture(hwnd);
                }

                // 拖动时确保处于完整可见的展开态而非 6px 边条
                let mut layout = state.board_layout();
                if state.display_state() == BoardDisplayState::DockedEdge {
                    layout.target_width = layout.expanded_width;
                    layout.target_height = layout.expanded_height;
                    state.set_display_and_layout(BoardDisplayState::Expanded, layout);
                }
                let scale = dock::dpi_scale(hwnd);
                let panel = dock::visible_panel_offset_px(rect, layout, scale);

                if let Ok(mut anchor) = DRAG_ANCHOR.lock() {
                    *anchor = Some(DragAnchor {
                        cursor_start: cursor,
                        win_start_x: rect.left,
                        win_start_y: rect.top,
                        panel,
                    });
                }
                IS_DRAGGING.store(true, Ordering::Release);
                return LRESULT(0);
            }
        }
        WM_MOUSEMOVE => {
            if IS_DRAGGING.load(Ordering::Acquire)
                && let Ok(guard) = DRAG_ANCHOR.lock()
                && let Some(anchor) = *guard
            {
                let mut cursor = POINT::default();
                unsafe {
                    let _ = GetCursorPos(&mut cursor);
                }
                let work = dock::work_area_at_point(cursor);

                let raw_win_x = anchor.win_start_x + (cursor.x - anchor.cursor_start.x);
                let raw_win_y = anchor.win_start_y + (cursor.y - anchor.cursor_start.y);
                let raw_panel_x = raw_win_x + anchor.panel.offset_x;
                let raw_panel_y = raw_win_y + anchor.panel.offset_y;

                let panel_x =
                    raw_panel_x.clamp(work.left, (work.right - anchor.panel.width).max(work.left));
                let panel_y =
                    raw_panel_y.clamp(work.top, (work.bottom - anchor.panel.height).max(work.top));
                let win_x = panel_x - anchor.panel.offset_x;
                let win_y = panel_y - anchor.panel.offset_y;

                unsafe {
                    let _ = SetWindowPos(
                        hwnd,
                        Some(HWND_TOPMOST),
                        win_x,
                        win_y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
                return LRESULT(0);
            }
        }
        WM_LBUTTONUP | WM_CAPTURECHANGED if IS_DRAGGING.swap(false, Ordering::AcqRel) => {
            let anchor = DRAG_ANCHOR.lock().ok().and_then(|mut guard| guard.take());
            unsafe {
                let _ = ReleaseCapture();
            }
            finish_drag(hwnd, anchor.map(|a| a.panel));
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

/// 拖拽结束：保存可见面板坐标，判定是否触发 QQ 贴边吸附，并同步固定画布位置
fn finish_drag(hwnd: HWND, panel_offset: Option<dock::PanelOffsetPx>) {
    let Some(state) = BOARD_UI_STATE.get() else {
        return;
    };
    let mut rect = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return;
        }
    }

    let offset = panel_offset.unwrap_or_else(|| {
        dock::visible_panel_offset_px(rect, state.board_layout(), dock::dpi_scale(hwnd))
    });
    let visible_rect = dock::visible_panel_rect(rect, offset);
    state.save_position(visible_rect.left, visible_rect.top);

    let cfg = state.config_snapshot();
    let snapped = if state.is_dock_enabled() {
        dock::detect_snap_edge_for_window(hwnd, visible_rect, cfg.dock.snap_threshold_px)
    } else {
        DockEdge::None
    };

    state.set_dock_edge(snapped);
    let next_state = if snapped != DockEdge::None {
        BoardDisplayState::DockedEdge
    } else {
        BoardDisplayState::Expanded
    };

    let geom = dock::compute_board_geometry(
        hwnd,
        &cfg,
        snapped,
        next_state,
        None,
        state.current_measured_board_heights(),
        Some((visible_rect.left, visible_rect.top)),
        None,
    );
    state.set_display_and_layout(next_state, geom.layout);
    move_and_resize_no_activate(hwnd, geom.canvas_rect);
}
