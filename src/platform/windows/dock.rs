use std::mem::size_of;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;

use crate::core::config::AppConfig;
use crate::core::model::{BoardDisplayState, DockEdge, QuotaSnapshot};
use crate::platform::{self, BoardLayoutMetrics, BoardMeasuredHeights, UiRuntimeState};

/// 固定透明画布窗口的完整几何计算结果（避免动画期间频繁 Resize SwapChain）
#[derive(Clone, Copy, Debug)]
pub struct BoardGeometry {
    /// 透明画布窗口的物理像素矩形（容纳最大展开态尺寸）
    pub canvas_rect: RECT,
    /// 当前展示态可见面板的物理像素矩形（用于精确 Hover 命中与穿透判定）
    pub visible_rect: RECT,
    /// 同步给 GPUI BoardView 的对齐与逻辑尺寸参数
    pub layout: BoardLayoutMetrics,
}

/// 可见面板相对于画布窗口左上角的物理像素偏移与宽高
#[derive(Clone, Copy, Debug)]
pub struct PanelOffsetPx {
    pub offset_x: i32,
    pub offset_y: i32,
    pub width: i32,
    pub height: i32,
}

/// 获取窗口对应的 DPI 缩放因子（96 DPI = 1.0）
pub fn dpi_scale(hwnd: HWND) -> f32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi >= 96 {
        dpi as f32 / 96.0
    } else {
        1.0
    }
}

/// 逻辑像素转为物理像素
pub fn scale_px(logical: i32, scale: f32) -> i32 {
    ((logical as f32) * scale).round() as i32
}

/// 逻辑浮点像素转为物理像素
pub fn scale_f32_px(logical: f32, scale: f32) -> i32 {
    (logical * scale).round() as i32
}

/// 计算指定工作区与 DPI 缩放下的最大可用逻辑高度（留出上下余量，避免被任务栏遮挡）
pub fn max_work_area_logical_height(work: RECT, scale: f32) -> i32 {
    let work_h_px = (work.bottom - work.top).max(220) as f32;
    let safe_scale = scale.max(0.5);
    ((work_h_px / safe_scale).floor() as i32 - 16).max(220)
}

/// 根据当前数据源快照动态估算紧凑态/展开态逻辑高度，避免多源裁切
pub fn estimate_logical_height(
    cfg: &AppConfig,
    state: BoardDisplayState,
    snapshots: Option<&[QuotaSnapshot]>,
) -> i32 {
    platform::estimate_board_logical_height(cfg, state, snapshots)
}

/// 获取窗口所在显示器的工作区矩形（物理像素，已扣除任务栏）
pub fn work_area_for_window(hwnd: HWND) -> RECT {
    unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            return info.rcWork;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

/// 获取指定屏幕坐标所在显示器的工作区矩形
pub fn work_area_at_point(pt: POINT) -> RECT {
    unsafe {
        let monitor = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            return info.rcWork;
        }
    }
    RECT {
        left: 0,
        top: 0,
        right: 1920,
        bottom: 1040,
    }
}

/// 判定拖拽松手后是否满足靠边吸附条件（左 / 右 / 顶，底部留给任务栏）
pub fn detect_snap_edge(rect: RECT, work: RECT, threshold_px: i32) -> DockEdge {
    let d_left = (rect.left - work.left).abs();
    let d_right = (work.right - rect.right).abs();
    let d_top = (rect.top - work.top).abs();

    let min_dist = d_left.min(d_right).min(d_top);
    if min_dist > threshold_px {
        return DockEdge::None;
    }
    if min_dist == d_right {
        DockEdge::Right
    } else if min_dist == d_left {
        DockEdge::Left
    } else {
        DockEdge::Top
    }
}

/// 按窗口当前 DPI 缩放吸附阈值，判定可见面板矩形是否命中所在显示器工作区的左 / 右 / 顶边缘
pub fn detect_snap_edge_for_window(
    hwnd: HWND,
    visible_rect: RECT,
    snap_threshold_logical_px: i32,
) -> DockEdge {
    let center = POINT {
        x: (visible_rect.left + visible_rect.right) / 2,
        y: (visible_rect.top + visible_rect.bottom) / 2,
    };
    let work = work_area_at_point(center);
    let threshold_px = scale_px(snap_threshold_logical_px.max(0), dpi_scale(hwnd));
    detect_snap_edge(visible_rect, work, threshold_px)
}

/// 计算可见面板在指定窗口矩形内的物理像素偏移与尺寸
pub fn visible_panel_offset_px(
    canvas_rect: RECT,
    layout: BoardLayoutMetrics,
    scale: f32,
) -> PanelOffsetPx {
    let canvas_w = (canvas_rect.right - canvas_rect.left).max(1);
    let canvas_h = (canvas_rect.bottom - canvas_rect.top).max(1);
    let width = scale_f32_px(layout.target_width, scale).clamp(4, canvas_w);
    let height = scale_f32_px(layout.target_height, scale).clamp(4, canvas_h);
    let offset_x = if layout.align_right {
        (canvas_w - width).max(0)
    } else {
        0
    };
    let offset_y = if layout.align_bottom {
        (canvas_h - height).max(0)
    } else {
        0
    };
    PanelOffsetPx {
        offset_x,
        offset_y,
        width,
        height,
    }
}

/// 由画布窗口物理矩形与偏移推导可见面板屏幕矩形
pub fn visible_panel_rect(canvas_rect: RECT, offset: PanelOffsetPx) -> RECT {
    let left = canvas_rect.left + offset.offset_x;
    let top = canvas_rect.top + offset.offset_y;
    RECT {
        left,
        top,
        right: left + offset.width,
        bottom: top + offset.height,
    }
}

/// 计算固定透明画布窗口矩形、可见面板矩形及 GPUI 布局参数
pub fn compute_board_geometry(
    hwnd: HWND,
    cfg: &AppConfig,
    edge: DockEdge,
    state: BoardDisplayState,
    snapshots: Option<&[QuotaSnapshot]>,
    measured: BoardMeasuredHeights,
    anchor_override: Option<(i32, i32)>,
) -> BoardGeometry {
    let (anchor_x, anchor_y) = anchor_override.unwrap_or((cfg.overlay.x, cfg.overlay.y));
    let work = if anchor_override.is_some() {
        work_area_at_point(POINT {
            x: anchor_x,
            y: anchor_y,
        })
    } else {
        work_area_for_window(hwnd)
    };
    let scale = dpi_scale(hwnd);
    let max_logical_h = max_work_area_logical_height(work, scale);

    let compact_w = cfg.overlay.compact_width.max(120);
    let min_compact_h = if cfg.overlay.text_only || !cfg.overlay.show_header {
        40
    } else {
        96
    };
    let compact_h = measured
        .compact
        .unwrap_or_else(|| estimate_logical_height(cfg, BoardDisplayState::Compact, snapshots))
        .clamp(min_compact_h, max_logical_h);
    let expanded_w = cfg.overlay.expanded_width.max(compact_w);
    let expanded_h = measured
        .expanded
        .unwrap_or_else(|| estimate_logical_height(cfg, BoardDisplayState::Expanded, snapshots))
        .clamp(compact_h, max_logical_h);
    let strip = cfg.dock.peek_strip_px.max(5);

    let canvas_w_px = scale_px(expanded_w, scale);
    let canvas_h_px = scale_px(expanded_h, scale);
    let compact_w_px = scale_px(compact_w, scale);
    let compact_h_px = scale_px(compact_h, scale);

    let (target_w, target_h) = match state {
        BoardDisplayState::DockedEdge => match edge {
            DockEdge::Left | DockEdge::Right => (strip, compact_h),
            DockEdge::Top => (compact_w, strip),
            DockEdge::None => (compact_w, compact_h),
        },
        BoardDisplayState::Compact => (compact_w, compact_h),
        BoardDisplayState::Expanded => (expanded_w, expanded_h),
    };

    let (canvas_left, canvas_top, align_right, align_bottom) = match edge {
        DockEdge::Right => {
            let left = work.right - canvas_w_px;
            let top = anchor_y.clamp(work.top, (work.bottom - canvas_h_px).max(work.top));
            (left, top, true, false)
        }
        DockEdge::Left => {
            let left = work.left;
            let top = anchor_y.clamp(work.top, (work.bottom - canvas_h_px).max(work.top));
            (left, top, false, false)
        }
        DockEdge::Top => {
            let left = anchor_x.clamp(work.left, (work.right - canvas_w_px).max(work.left));
            let top = work.top;
            (left, top, false, false)
        }
        DockEdge::None => {
            let align_right = anchor_x + canvas_w_px > work.right;
            let align_bottom = anchor_y + canvas_h_px > work.bottom;

            let left = if align_right {
                let compact_right = (anchor_x + compact_w_px)
                    .clamp((work.left + canvas_w_px).min(work.right), work.right);
                (compact_right - canvas_w_px).max(work.left)
            } else {
                anchor_x.clamp(work.left, (work.right - canvas_w_px).max(work.left))
            };

            let top = if align_bottom {
                let compact_bottom = (anchor_y + compact_h_px)
                    .clamp((work.top + canvas_h_px).min(work.bottom), work.bottom);
                (compact_bottom - canvas_h_px).max(work.top)
            } else {
                anchor_y.clamp(work.top, (work.bottom - canvas_h_px).max(work.top))
            };

            (left, top, align_right, align_bottom)
        }
    };

    let canvas_rect = RECT {
        left: canvas_left,
        top: canvas_top,
        right: canvas_left + canvas_w_px,
        bottom: canvas_top + canvas_h_px,
    };

    let layout = BoardLayoutMetrics {
        align_right,
        align_bottom,
        target_width: target_w as f32,
        target_height: target_h as f32,
        compact_width: compact_w as f32,
        compact_height: compact_h as f32,
        expanded_width: expanded_w as f32,
        expanded_height: expanded_h as f32,
    };

    let offset = visible_panel_offset_px(canvas_rect, layout, scale);
    let visible_rect = visible_panel_rect(canvas_rect, offset);

    BoardGeometry {
        canvas_rect,
        visible_rect,
        layout,
    }
}

/// 计算托盘/任务栏悬停卡片在锚点矩形正上方的目标位置（支持 DPI 缩放）
pub fn compute_tray_card_rect(
    card_hwnd: HWND,
    anchor_rect: RECT,
    logical_w: i32,
    logical_h: i32,
) -> RECT {
    let scale = dpi_scale(card_hwnd);
    let center = POINT {
        x: (anchor_rect.left + anchor_rect.right) / 2,
        y: (anchor_rect.top + anchor_rect.bottom) / 2,
    };
    let work = work_area_at_point(center);
    let max_logical_h = max_work_area_logical_height(work, scale);
    let clamped_h = logical_h.clamp(120, max_logical_h);
    let card_w = scale_px(logical_w, scale);
    let card_h = scale_px(clamped_h, scale);
    let gap = scale_px(8, scale);

    let left =
        (center.x - card_w / 2).clamp(work.left + gap, (work.right - card_w - gap).max(work.left));
    let top = if anchor_rect.top - card_h - gap >= work.top {
        anchor_rect.top - card_h - gap
    } else {
        (work.bottom - card_h - gap).max(work.top)
    };

    RECT {
        left,
        top,
        right: left + card_w,
        bottom: top + card_h,
    }
}

/// 计算主展板标题栏「设置」按钮在屏幕上的物理像素矩形（无标题栏、贴边收起态或未测量时返回 None）
pub fn settings_button_screen_rect(hwnd: HWND, ui_state: &UiRuntimeState) -> Option<RECT> {
    let logical = ui_state.settings_button_rect()?;
    let mut win_rect = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut win_rect).is_err() {
            return None;
        }
    }
    let scale = dpi_scale(hwnd);
    Some(RECT {
        left: win_rect.left + scale_f32_px(logical.left, scale),
        top: win_rect.top + scale_f32_px(logical.top, scale),
        right: win_rect.left + scale_f32_px(logical.right, scale),
        bottom: win_rect.top + scale_f32_px(logical.bottom, scale),
    })
}

/// 判定屏幕坐标是否命中主展板标题栏「设置」按钮热区（无标题栏或贴边收起态恒为 false）
pub fn is_point_in_settings_button(hwnd: HWND, ui_state: &UiRuntimeState, pt: POINT) -> bool {
    let Some(r) = settings_button_screen_rect(hwnd, ui_state) else {
        return false;
    };
    pt.x >= r.left && pt.x <= r.right && pt.y >= r.top && pt.y <= r.bottom
}
