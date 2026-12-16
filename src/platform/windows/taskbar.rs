//! Windows 任务栏内联状态条（参考 Argus `src-gpui/src/shell/taskbar.rs`）
//!
//! 通过在 `Shell_TrayWnd` 内创建 `WS_CHILD | WS_CLIPSIBLINGS` + `WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY`
//! 分层子窗口，并使用 Direct2D + DirectWrite 渲染至 32bpp 预乘 DIB 后由 `UpdateLayeredWindow` 提交，
//! 保持 96 DPI 与高 DPI 下的锐利灰度文字与平滑矢量进度条，并安全避让系统托盘与第三方任务栏插件。

use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, OnceLock};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_OPEN,
    D2D1_PIXEL_FORMAT, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_CAP_STYLE_ROUND,
    D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT, D2D1_LINE_JOIN_ROUND,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
    D2D1CreateFactory, ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory,
    IDWriteFontCollection, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HBITMAP,
    HDC, ReleaseDC, SelectObject,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory,
    WICBitmapDitherTypeNone, WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnLoad,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DBLCLKS, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, FindWindowExW,
    FindWindowW, GetClientRect, GetWindowRect, HWND_TOP, IsWindow, IsWindowVisible, MA_NOACTIVATE,
    MSG, PM_REMOVE, PeekMessageW, PostMessageW, RegisterClassExW, RegisterWindowMessageW, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetWindowPos, ShowWindow, TranslateMessage,
    ULW_ALPHA, UpdateLayeredWindow, WM_APP, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEACTIVATE,
    WM_RBUTTONUP, WNDCLASSEXW, WS_CHILD, WS_CLIPSIBLINGS, WS_EX_LAYERED, WS_EX_NOPARENTNOTIFY,
};
use windows::core::{BOOL, PCWSTR, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::core::app_identity;
use crate::core::config::{
    ProviderConfig, TaskbarBoundsMode, TaskbarStockStyle, TaskbarTokenStyle,
};
use crate::core::model::{BoardDisplayState, DockEdge, QuotaSnapshot};
use crate::core::scheduler::SnapshotStore;
use crate::core::taskbar::{
    RING_BOTTOM_SPAN, RING_BOTTOM_START, RING_TOP_SPAN, RING_TOP_START, StockDisplay, TokenDisplay,
    stock_display, token_display,
};
use crate::platform::UiRuntimeState;
use crate::platform::windows::autostart::is_taskbar_light_theme;
use crate::platform::windows::taskbar_avoid::{AvoidancePlanner, LayoutQuery, StripPlacement};
use crate::platform::windows::tray::TrayHandle;

const WM_TASKBAR_REDRAW: u32 = WM_APP + 31;

// 逻辑像素布局常量：测量与 Direct2D 绘制共用同一组参数，保证避让宽度与实际绘制一致。
const CELL_PAD_X: f32 = 4.0;
const CAPSULE_PAD_X: f32 = 6.0;
const ICON_SIZE: f32 = 14.0;
const ICON_GAP: f32 = 3.5;
const TEXT_GAP: f32 = 4.0;
const SIGNAL_BAR_W: f32 = 3.0;
const SIGNAL_BAR_GAP: f32 = 1.5;
const SIGNAL_BARS: usize = 4;
const SIGNAL_W: f32 =
    SIGNAL_BAR_W * SIGNAL_BARS as f32 + SIGNAL_BAR_GAP * (SIGNAL_BARS - 1) as f32;
const SIGNAL_BAR_HEIGHTS: [f32; SIGNAL_BARS] = [3.5, 5.5, 7.5, 10.0];
const SIGNAL_ROW_H: f32 = 10.0;
const SIGNAL_ROW_GAP: f32 = 2.5;
const PROGRESS_W: f32 = 24.0;
const PROGRESS_LABEL_GAP: f32 = 2.5;
const RING_BOX: f32 = 26.0;
const RING_RADIUS: f32 = 10.0;
const RING_ICON: f32 = 13.0;
const CHART_W: f32 = 42.0;
const FONT_SMALL: f32 = 9.5;
const FONT_NAME: f32 = 10.5;
const FONT_VALUE: f32 = 11.5;
const FONT_BIG: f32 = 15.0;

struct TaskbarContext {
    ui_state: Arc<UiRuntimeState>,
    tray_handle: TrayHandle,
}

static TB_CTX: OnceLock<TaskbarContext> = OnceLock::new();
static TB_HOVERED: AtomicBool = AtomicBool::new(false);

/// 供观察线程读取任务栏状态条屏幕坐标并触发重绘
#[derive(Clone)]
pub struct TaskbarHandle {
    strip_hwnd: Arc<AtomicIsize>,
}

impl TaskbarHandle {
    /// 获取任务栏状态条的屏幕物理矩形（仅在窗口可见时返回，用于触发 Hover 详情卡片）
    pub fn screen_rect(&self) -> Option<RECT> {
        let raw = self.strip_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return None;
        }
        let hwnd = HWND(raw as *mut c_void);
        let mut r = RECT::default();
        unsafe {
            if IsWindow(Some(hwnd)).as_bool()
                && IsWindowVisible(hwnd).as_bool()
                && GetWindowRect(hwnd, &mut r).is_ok()
                && (r.right - r.left) > 4
                && (r.bottom - r.top) > 4
            {
                return Some(r);
            }
        }
        None
    }

    pub fn set_hovered(&self, hovered: bool) {
        if TB_HOVERED.swap(hovered, Ordering::AcqRel) != hovered {
            self.request_redraw();
        }
    }

    pub fn request_redraw(&self) {
        let raw = self.strip_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_TASKBAR_REDRAW,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// 启动独立 Win32 任务栏状态条线程
pub fn start_taskbar_thread(
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    tray_handle: TrayHandle,
) -> TaskbarHandle {
    let _ = TB_CTX.set(TaskbarContext {
        ui_state: Arc::clone(&ui_state),
        tray_handle,
    });
    let strip_hwnd = Arc::new(AtomicIsize::new(0));
    let strip_hwnd_bg = Arc::clone(&strip_hwnd);

    std::thread::Builder::new()
        .name("peek-panel-taskbar".to_string())
        .spawn(move || unsafe {
            run_taskbar_loop(strip_hwnd_bg, ui_state, store);
        })
        .ok();

    TaskbarHandle { strip_hwnd }
}

#[derive(Default)]
struct PaintState {
    last_geom: Option<(i32, i32, i32, i32)>,
    last_visible: bool,
    last_items: usize,
    last_light: Option<bool>,
    last_hovered: bool,
    last_store_ver: u64,
    last_ui_ver: u64,
}

unsafe fn run_taskbar_loop(
    strip_slot: Arc<AtomicIsize>,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
) {
    let coinit_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
        if coinit_hr.is_ok() {
            unsafe {
                CoUninitialize();
            }
        }
        return;
    };
    let class_name = if app_identity::IS_DEV {
        w!("PeekPanelDevTaskbarStrip")
    } else {
        w!("PeekPanelTaskbarStrip")
    };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_DBLCLKS,
        lpfnWndProc: Some(taskbar_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
    let mut strip: Option<HWND> = None;
    let mut planner = AvoidancePlanner::new();
    let mut paint_state = PaintState::default();
    let mut renderer = D2DStripRenderer::new();
    let mut last_ver: u64 = 0;
    let mut last_ui_ver: u64 = 0;
    let mut last_taskbar_cfg = None;
    let mut last_enabled = !ui_state.is_taskbar_enabled();
    let mut tick_count: u32 = 0;

    loop {
        if ui_state.is_quit_requested() {
            break;
        }

        // 处理所有挂起的 Win32 消息（将 WM_TASKBAR_REDRAW 汇入主循环统一规划避让与重绘）
        let mut redraw_requested = false;
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            if msg.message == taskbar_created_msg && taskbar_created_msg != 0 {
                // Explorer 重启，重置句柄重新挂载
                if let Some(h) = strip.take() {
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
                strip_slot.store(0, Ordering::Release);
                planner.mark_needs_z_top();
                paint_state = PaintState::default();
                continue;
            }
            if msg.message == WM_TASKBAR_REDRAW {
                redraw_requested = true;
                continue;
            }
            unsafe {
                let _ = TranslateMessage(&msg);
                let _ = DispatchMessageW(&msg);
            }
        }

        let enabled = ui_state.is_taskbar_enabled();
        if !enabled {
            if let Some(h) = strip {
                unsafe {
                    let _ = ShowWindow(h, SW_HIDE);
                }
            }
            planner.set_disabled();
            paint_state.last_visible = false;
            paint_state.last_geom = None;
            strip_slot.store(0, Ordering::Release);
            last_taskbar_cfg = None;
            last_enabled = false;
            std::thread::sleep(std::time::Duration::from_millis(120));
            continue;
        }

        // 确保子窗口已挂载到最新的 Shell_TrayWnd
        let alive = strip.is_some_and(|h| unsafe { IsWindow(Some(h)).as_bool() });
        if !alive {
            strip = unsafe { create_strip_child(hinstance.into(), class_name) };
            if let Some(h) = strip {
                strip_slot.store(h.0 as isize, Ordering::Release);
                planner.mark_needs_z_top();
                paint_state = PaintState::default();
                last_ver = 0;
            }
        }

        if let Some(hwnd) = strip {
            let ver = store.version();
            let ui_ver = ui_state.ui_version();
            tick_count = tick_count.wrapping_add(1);
            // 数据变化、UI 状态变更、悬停重绘或每 ~600ms 复核一次障碍物位置、Z-order 与主题
            if ver != last_ver
                || ui_ver != last_ui_ver
                || !last_enabled
                || redraw_requested
                || tick_count.is_multiple_of(12)
            {
                let cfg = ui_state.config_snapshot();
                let max_items = cfg.taskbar.max_items.clamp(1, 5);
                let avoid_overlap = ui_state.is_taskbar_avoid_overlap();
                let bounds_mode = ui_state.taskbar_bounds_mode();
                let offset_x = ui_state.taskbar_offset_x();
                let token_style = cfg.taskbar.token_style;
                let stock_style = cfg.taskbar.stock_style;
                let cfg_sig = (
                    max_items,
                    avoid_overlap,
                    bounds_mode,
                    offset_x,
                    token_style,
                    stock_style,
                );
                let config_changed = !last_enabled || last_taskbar_cfg != Some(cfg_sig);

                last_ver = ver;
                last_ui_ver = ui_ver;
                last_taskbar_cfg = Some(cfg_sig);
                last_enabled = true;
                let snaps = store.list();
                let hovered = TB_HOVERED.load(Ordering::Acquire);
                let freeze_recovery = hovered || ui_state.is_tray_card_visible();
                layout_and_paint(
                    hwnd,
                    &snaps,
                    &store,
                    &cfg.providers,
                    max_items,
                    token_style,
                    stock_style,
                    hovered,
                    freeze_recovery,
                    config_changed,
                    ver,
                    ui_ver,
                    avoid_overlap,
                    bounds_mode,
                    offset_x,
                    &mut planner,
                    &mut paint_state,
                    renderer.as_mut(),
                );
            }
        }

        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    planner.set_disabled();
    drop(renderer);
    if let Some(h) = strip {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
    strip_slot.store(0, Ordering::Release);
    if coinit_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
}

unsafe fn create_strip_child(
    hinstance: windows::Win32::Foundation::HINSTANCE,
    class_name: PCWSTR,
) -> Option<HWND> {
    let shell = unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()? };
    let window_title = if app_identity::IS_DEV {
        w!("PeekPanelDevTaskbar")
    } else {
        w!("PeekPanelTaskbar")
    };
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_NOPARENTNOTIFY,
            class_name,
            window_title,
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(shell),
            None,
            Some(hinstance),
            None,
        )
        .ok()?
    };
    Some(hwnd)
}

unsafe extern "system" fn taskbar_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDBLCLK => {
            if let Some(ctx) = TB_CTX.get() {
                ctx.ui_state.request_open_settings();
            }
            return LRESULT(0);
        }
        WM_LBUTTONUP => {
            if let Some(ctx) = TB_CTX.get()
                && ctx.ui_state.is_overlay_enabled()
                && ctx.ui_state.dock_edge() != DockEdge::None
            {
                // 仅在贴边态左键单击切换 贴边收起 / 展开
                let next = match ctx.ui_state.display_state() {
                    BoardDisplayState::DockedEdge => BoardDisplayState::Expanded,
                    BoardDisplayState::Expanded => BoardDisplayState::DockedEdge,
                };
                ctx.ui_state.set_display_state(next);
            }
            return LRESULT(0);
        }
        WM_RBUTTONUP => {
            if let Some(ctx) = TB_CTX.get() {
                ctx.tray_handle.request_open_menu();
            }
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// 计算任务栏紧邻托盘左侧并避让第三方插件后的位置，按项独立测宽后更新窗口与图层内容
#[allow(clippy::too_many_arguments)]
fn layout_and_paint(
    hwnd: HWND,
    snapshots: &[QuotaSnapshot],
    store: &SnapshotStore,
    providers: &[ProviderConfig],
    max_items: usize,
    token_style: TaskbarTokenStyle,
    stock_style: TaskbarStockStyle,
    hovered: bool,
    freeze_recovery: bool,
    config_changed: bool,
    store_ver: u64,
    ui_ver: u64,
    avoid_overlap: bool,
    bounds_mode: TaskbarBoundsMode,
    offset_x: i32,
    planner: &mut AvoidancePlanner,
    paint_state: &mut PaintState,
    renderer: Option<&mut D2DStripRenderer>,
) {
    let Ok(shell) = (unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()) }) else {
        hide_strip(hwnd, planner, paint_state);
        return;
    };
    let mut shell_rect = RECT::default();
    let mut shell_client = RECT::default();
    unsafe {
        if GetWindowRect(shell, &mut shell_rect).is_err()
            || GetClientRect(shell, &mut shell_client).is_err()
        {
            return;
        }
    }

    let bar_w = shell_client.right - shell_client.left;
    let bar_h = shell_client.bottom - shell_client.top;
    // 仅在水平任务栏下嵌入（高度远小于宽度）
    if bar_w < 300 || bar_h < 24 || bar_h > bar_w {
        hide_strip(hwnd, planner, paint_state);
        return;
    }

    let dpi = unsafe { GetDpiForWindow(shell) };
    let scale = if dpi >= 96 { dpi as f32 / 96.0 } else { 1.0 };

    let mut cells = Vec::new();
    let market = store.market.borrow().clone();
    if market.enabled {
        let quotes = store.quotes();
        for stock in market.watchlist.iter().filter(|s| s.taskbar).take(max_items) {
            let quote = quotes.get(&stock.symbol).cloned().unwrap_or_default();
            cells.push(StripCell::Stock(stock_display(stock, &quote, market.color_scheme)));
        }
    }
    let remaining = max_items.saturating_sub(cells.len());
    cells.extend(build_token_cells(snapshots, providers, remaining));
    if cells.is_empty() {
        hide_strip(hwnd, planner, paint_state);
        return;
    }

    let measure_factory = renderer.as_deref().map(|r| r.dwrite_factory.clone());
    let measure_family = renderer
        .as_deref()
        .map(|r| r.font_family)
        .unwrap_or(PCWSTR::null());
    let widths: Vec<i32> = cells
        .iter()
        .map(|cell| {
            measure_cell_width(
                cell,
                token_style,
                stock_style,
                scale,
                measure_factory.as_ref(),
                measure_family,
            )
        })
        .collect();

    let pad_x = (6.0 * scale).round() as i32;
    let gap = (8.0 * scale).round() as i32;
    // DEV 版在状态条最左侧预留紧凑 DEV 徽标宽度（含徽标本体与右侧间距）
    let extra_width = if app_identity::IS_DEV {
        (28.0 * scale).round() as i32
    } else {
        0
    };
    let strip_h = (bar_h - (8.0 * scale).round() as i32).max(24);
    let strip_y = (bar_h - strip_h) / 2;

    // 锚定在 TrayNotifyWnd（系统托盘与时钟）正左侧，留出 8px 呼吸间距
    let tray_left_in_shell = unsafe {
        FindWindowExW(Some(shell), None, w!("TrayNotifyWnd"), PCWSTR::null())
            .ok()
            .and_then(|tray| {
                let mut tr = RECT::default();
                GetWindowRect(tray, &mut tr)
                    .ok()
                    .map(|_| tr.left - shell_rect.left)
            })
            .unwrap_or(bar_w - (160.0 * scale).round() as i32)
    };

    let placement = planner.plan(&LayoutQuery {
        shell,
        self_hwnd: hwnd,
        shell_rect,
        bar_w,
        bar_h,
        scale,
        tray_left_in_shell,
        total_cells: cells.len(),
        cell_w: widths.first().copied().unwrap_or(0),
        item_widths: &widths,
        pad_x,
        extra_width,
        gap,
        avoid_overlap,
        bounds_mode,
        offset_x,
        freeze_recovery,
        config_changed,
    });

    let (items, strip_x, strip_w, needs_z_top) = match placement {
        StripPlacement::Show {
            items,
            x,
            w,
            needs_z_top,
        } => (items, x, w, needs_z_top),
        StripPlacement::Hide => {
            hide_strip(hwnd, planner, paint_state);
            return;
        }
    };

    let geom = (strip_x, strip_y, strip_w, strip_h);
    let geom_changed = paint_state.last_geom != Some(geom);
    let size_changed = paint_state
        .last_geom
        .is_none_or(|(_, _, lw, lh)| lw != strip_w || lh != strip_h);
    let was_visible = paint_state.last_visible;

    unsafe {
        if needs_z_top {
            // 仅在初始化/重启/低于 XAML 层时置顶，避免日常抢占 Z-order
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                strip_x,
                strip_y,
                strip_w,
                strip_h,
                SWP_NOACTIVATE,
            );
            planner.mark_z_top_applied();
        } else if geom_changed {
            let _ = SetWindowPos(
                hwnd,
                None,
                strip_x,
                strip_y,
                strip_w,
                strip_h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }

        if !was_visible {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            paint_state.last_visible = true;
        }
    }

    let light = is_taskbar_light_theme();
    let need_paint = !was_visible
        || size_changed
        || items != paint_state.last_items
        || paint_state.last_light != Some(light)
        || hovered != paint_state.last_hovered
        || store_ver != paint_state.last_store_ver
        || ui_ver != paint_state.last_ui_ver;

    paint_state.last_geom = Some(geom);
    if need_paint {
        let visible_cells = &cells[..items.min(cells.len())];
        let visible_widths = &widths[..items.min(widths.len())];
        paint_layered_strip(
            hwnd,
            strip_w,
            strip_h,
            scale,
            light,
            hovered,
            token_style,
            stock_style,
            visible_cells,
            visible_widths,
            renderer,
        );
        paint_state.last_items = items;
        paint_state.last_light = Some(light);
        paint_state.last_hovered = hovered;
        paint_state.last_store_ver = store_ver;
        paint_state.last_ui_ver = ui_ver;
    }
}

fn hide_strip(hwnd: HWND, planner: &mut AvoidancePlanner, paint_state: &mut PaintState) {
    if paint_state.last_visible {
        unsafe {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        paint_state.last_visible = false;
    }
    paint_state.last_geom = None;
    planner.mark_needs_z_top();
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProviderIconKind {
    Codex,
    Antigravity,
    OpenCode,
    Generic,
}

struct TokenCell {
    icon: ProviderIconKind,
    display: TokenDisplay,
}

enum StripCell {
    Token(TokenCell),
    Stock(StockDisplay),
}

fn build_token_cells(
    snapshots: &[QuotaSnapshot],
    providers: &[ProviderConfig],
    max_items: usize,
) -> Vec<StripCell> {
    snapshots
        .iter()
        .take(max_items)
        .map(|snapshot| {
            StripCell::Token(TokenCell {
                icon: resolve_icon_kind(&snapshot.provider_id, &snapshot.display_name, providers),
                display: token_display(snapshot),
            })
        })
        .collect()
}

/// 优先按 ProviderConfig 类型精确映射图标，未匹配时回退至 id/名称关键字
fn resolve_icon_kind(id: &str, name: &str, providers: &[ProviderConfig]) -> ProviderIconKind {
    if let Some(cfg) = providers.iter().find(|p| p.id() == id) {
        return match cfg {
            ProviderConfig::Codex { .. } => ProviderIconKind::Codex,
            ProviderConfig::Agy { .. } => ProviderIconKind::Antigravity,
            ProviderConfig::OpenCode { .. } => ProviderIconKind::OpenCode,
            ProviderConfig::Command { .. } | ProviderConfig::Http { .. } => {
                ProviderIconKind::Generic
            }
        };
    }

    let id_lower = id.to_lowercase();
    let name_lower = name.to_lowercase();
    if id_lower == "codex" || id_lower.contains("codex") || name_lower.contains("codex") {
        ProviderIconKind::Codex
    } else if id_lower == "agy"
        || id_lower == "antigravity"
        || id_lower.contains("antigravity")
        || name_lower.contains("antigravity")
    {
        ProviderIconKind::Antigravity
    } else if id_lower == "opencode"
        || id_lower.contains("opencode")
        || name_lower.contains("opencode")
    {
        ProviderIconKind::OpenCode
    } else {
        ProviderIconKind::Generic
    }
}

const ICON_CODEX_LIGHT: &[u8] = include_bytes!("../../../assets/providers/codex-light.png");
const ICON_CODEX_DARK: &[u8] = include_bytes!("../../../assets/providers/codex-dark.png");
const ICON_ANTIGRAVITY: &[u8] = include_bytes!("../../../assets/providers/antigravity.png");
const ICON_OPENCODE_LIGHT: &[u8] = include_bytes!("../../../assets/providers/opencode-light.png");
const ICON_OPENCODE_DARK: &[u8] = include_bytes!("../../../assets/providers/opencode-dark.png");

struct CachedIconBitmaps {
    codex_light: ID2D1Bitmap,
    codex_dark: ID2D1Bitmap,
    antigravity: ID2D1Bitmap,
    opencode_light: ID2D1Bitmap,
    opencode_dark: ID2D1Bitmap,
}

impl CachedIconBitmaps {
    fn get(&self, kind: ProviderIconKind, light: bool) -> Option<&ID2D1Bitmap> {
        match (kind, light) {
            (ProviderIconKind::Codex, true) => Some(&self.codex_light),
            (ProviderIconKind::Codex, false) => Some(&self.codex_dark),
            (ProviderIconKind::Antigravity, _) => Some(&self.antigravity),
            (ProviderIconKind::OpenCode, true) => Some(&self.opencode_light),
            (ProviderIconKind::OpenCode, false) => Some(&self.opencode_dark),
            (ProviderIconKind::Generic, _) => None,
        }
    }
}

/// 线程内复用的 Direct2D + DirectWrite + WIC 位图状态条渲染器（96 DPI 及高 DPI 均保持锐利抗锯齿）
struct D2DStripRenderer {
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    wic_factory: Option<IWICImagingFactory>,
    round_stroke: Option<ID2D1StrokeStyle>,
    render_target: Option<ID2D1DCRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    icon_bitmaps: Option<CachedIconBitmaps>,
    cached_scale_q: i32,
    fmt_small: Option<IDWriteTextFormat>,
    fmt_name: Option<IDWriteTextFormat>,
    fmt_val: Option<IDWriteTextFormat>,
    fmt_big: Option<IDWriteTextFormat>,
    fmt_badge: Option<IDWriteTextFormat>,
    generic_icon: Option<ID2D1PathGeometry>,
    font_family: PCWSTR,
}

impl D2DStripRenderer {
    fn new() -> Option<Self> {
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok()? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok()? };
        let wic_factory: Option<IWICImagingFactory> =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok() };
        let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
            startCap: D2D1_CAP_STYLE_ROUND,
            endCap: D2D1_CAP_STYLE_ROUND,
            dashCap: D2D1_CAP_STYLE_ROUND,
            lineJoin: D2D1_LINE_JOIN_ROUND,
            miterLimit: 4.0,
            dashStyle: D2D1_DASH_STYLE_SOLID,
            dashOffset: 0.0,
        };
        let round_stroke = unsafe { d2d_factory.CreateStrokeStyle(&stroke_props, None).ok() };
        let font_family = resolve_font_family(&dwrite_factory);
        Some(Self {
            d2d_factory,
            dwrite_factory,
            wic_factory,
            round_stroke,
            render_target: None,
            brush: None,
            icon_bitmaps: None,
            cached_scale_q: 0,
            fmt_small: None,
            fmt_name: None,
            fmt_val: None,
            fmt_big: None,
            fmt_badge: None,
            generic_icon: None,
            font_family,
        })
    }

    fn ensure_targets(&mut self) -> bool {
        if self.render_target.is_some() && self.brush.is_some() {
            return true;
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            // 布局坐标与字号已按 scale 换算为物理像素，保持 96 DPI 使 1 DIP == 1 物理像素
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let Ok(rt) = (unsafe { self.d2d_factory.CreateDCRenderTarget(&props) }) else {
            return false;
        };
        unsafe {
            rt.SetAntialiasMode(D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }
        let white = D2D1_COLOR_F {
            r: 1.0,
            g: 1.0,
            b: 1.0,
            a: 1.0,
        };
        let Ok(brush) = (unsafe { rt.CreateSolidColorBrush(&white, None) }) else {
            return false;
        };
        self.icon_bitmaps = self
            .wic_factory
            .as_ref()
            .and_then(|wic| build_icon_bitmaps(wic, &rt).ok());
        self.render_target = Some(rt);
        self.brush = Some(brush);
        true
    }

    fn ensure_scaled_resources(&mut self, scale: f32) -> bool {
        let scale_q = (scale * 100.0).round() as i32;
        let badge_ready = !app_identity::IS_DEV || self.fmt_badge.is_some();
        if self.cached_scale_q == scale_q
            && self.fmt_small.is_some()
            && self.fmt_name.is_some()
            && self.fmt_val.is_some()
            && self.fmt_big.is_some()
            && self.generic_icon.is_some()
            && badge_ready
        {
            return true;
        }
        let make = |size: f32, weight: DWRITE_FONT_WEIGHT| {
            create_dwrite_format(
                &self.dwrite_factory,
                self.font_family,
                weight,
                (size * scale).max(1.0),
            )
        };
        let Ok(fmt_small) = make(FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM) else {
            return false;
        };
        let Ok(fmt_name) = make(FONT_NAME, DWRITE_FONT_WEIGHT_MEDIUM) else {
            return false;
        };
        let Ok(fmt_val) = make(FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM) else {
            return false;
        };
        let Ok(fmt_big) = make(FONT_BIG, DWRITE_FONT_WEIGHT_BOLD) else {
            return false;
        };
        let fmt_badge = if app_identity::IS_DEV {
            let badge_size = (9.0 * scale).max(8.0);
            match create_dwrite_format(
                &self.dwrite_factory,
                self.font_family,
                DWRITE_FONT_WEIGHT_BOLD,
                badge_size,
            ) {
                Ok(fmt) => Some(fmt),
                Err(_) => return false,
            }
        } else {
            None
        };
        let Ok(generic_icon) = build_generic_geometry(&self.d2d_factory, scale) else {
            return false;
        };
        self.cached_scale_q = scale_q;
        self.fmt_small = Some(fmt_small);
        self.fmt_name = Some(fmt_name);
        self.fmt_val = Some(fmt_val);
        self.fmt_big = Some(fmt_big);
        self.fmt_badge = fmt_badge;
        self.generic_icon = Some(generic_icon);
        true
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_to_dc(
        &mut self,
        mem_dc: HDC,
        w: i32,
        h: i32,
        scale: f32,
        light: bool,
        hovered: bool,
        token_style: TaskbarTokenStyle,
        stock_style: TaskbarStockStyle,
        cells: &[StripCell],
        widths: &[i32],
    ) -> bool {
        if !self.ensure_scaled_resources(scale) {
            return false;
        }
        let dwrite_factory = self.dwrite_factory.clone();
        let font_family = self.font_family;
        let round_stroke = self.round_stroke.clone();
        for attempt in 0..2 {
            if !self.ensure_targets() {
                return false;
            }
            let (Some(rt), Some(brush), Some(fmt_small), Some(fmt_name), Some(fmt_val), Some(fmt_big)) = (
                self.render_target.as_ref(),
                self.brush.as_ref(),
                self.fmt_small.as_ref(),
                self.fmt_name.as_ref(),
                self.fmt_val.as_ref(),
                self.fmt_big.as_ref(),
            ) else {
                return false;
            };
            let painted = {
                let ctx = StripDrawCtx {
                    rt,
                    brush,
                    dwrite_factory: &dwrite_factory,
                    font_family,
                    fmt_small,
                    fmt_name,
                    fmt_val,
                    fmt_big,
                    fmt_badge: self.fmt_badge.as_ref(),
                    icon_bitmaps: self.icon_bitmaps.as_ref(),
                    generic_icon: self.generic_icon.as_ref(),
                    round_stroke: round_stroke.as_ref(),
                    scale,
                    light,
                    colors: StripColors::for_theme(light),
                };
                draw_strip_d2d(
                    &ctx,
                    mem_dc,
                    w,
                    h,
                    hovered,
                    token_style,
                    stock_style,
                    cells,
                    widths,
                )
                .is_ok()
            };
            if painted {
                return true;
            }
            // 目标失效（如 D2DERR_RECREATE_TARGET）时清空依赖设备资源并重建重试一次
            self.render_target = None;
            self.brush = None;
            self.icon_bitmaps = None;
            if attempt == 1 {
                return false;
            }
        }
        false
    }
}

fn build_icon_bitmaps(
    wic: &IWICImagingFactory,
    rt: &ID2D1DCRenderTarget,
) -> windows::core::Result<CachedIconBitmaps> {
    Ok(CachedIconBitmaps {
        codex_light: load_d2d_bitmap(wic, rt, ICON_CODEX_LIGHT)?,
        codex_dark: load_d2d_bitmap(wic, rt, ICON_CODEX_DARK)?,
        antigravity: load_d2d_bitmap(wic, rt, ICON_ANTIGRAVITY)?,
        opencode_light: load_d2d_bitmap(wic, rt, ICON_OPENCODE_LIGHT)?,
        opencode_dark: load_d2d_bitmap(wic, rt, ICON_OPENCODE_DARK)?,
    })
}

fn load_d2d_bitmap(
    wic: &IWICImagingFactory,
    rt: &ID2D1DCRenderTarget,
    png_bytes: &[u8],
) -> windows::core::Result<ID2D1Bitmap> {
    unsafe {
        let stream = wic.CreateStream()?;
        stream.InitializeFromMemory(png_bytes)?;
        let decoder = wic.CreateDecoderFromStream(
            &stream,
            std::ptr::null(),
            WICDecodeMetadataCacheOnLoad,
        )?;
        let frame = decoder.GetFrame(0)?;
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            &frame,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        rt.CreateBitmapFromWicBitmap(&converter, None)
    }
}

/// 通用/自定义数据源：遥测脉搏折线几何
fn build_generic_geometry(
    factory: &ID2D1Factory,
    s: f32,
) -> windows::core::Result<ID2D1PathGeometry> {
    let geom = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { geom.Open()? };
    unsafe {
        sink.BeginFigure(Vector2::new(-5.2 * s, 0.5 * s), D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddLine(Vector2::new(-2.5 * s, 0.5 * s));
        sink.AddLine(Vector2::new(-0.9 * s, -3.7 * s));
        sink.AddLine(Vector2::new(1.1 * s, 3.9 * s));
        sink.AddLine(Vector2::new(2.7 * s, 0.5 * s));
        sink.AddLine(Vector2::new(5.2 * s, 0.5 * s));
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close()?;
    }
    Ok(geom)
}

fn resolve_font_family(factory: &IDWriteFactory) -> PCWSTR {
    for candidate in [w!("Segoe UI Variable Text"), w!("Segoe UI Variable")] {
        if has_font_family(factory, candidate) {
            return candidate;
        }
    }
    w!("Segoe UI")
}

fn has_font_family(factory: &IDWriteFactory, family: PCWSTR) -> bool {
    unsafe {
        let mut coll: Option<IDWriteFontCollection> = None;
        if factory.GetSystemFontCollection(&mut coll, false).is_err() {
            return false;
        }
        let Some(coll) = coll else {
            return false;
        };
        let mut idx = 0_u32;
        let mut exists = BOOL(0);
        coll.FindFamilyName(family, &mut idx, &mut exists).is_ok() && exists.as_bool()
    }
}

fn create_dwrite_format(
    factory: &IDWriteFactory,
    family: PCWSTR,
    weight: DWRITE_FONT_WEIGHT,
    font_size: f32,
) -> windows::core::Result<IDWriteTextFormat> {
    unsafe {
        let fmt = factory.CreateTextFormat(
            family,
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            w!(""),
        )?;
        fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
        fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
        fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
        Ok(fmt)
    }
}

fn measure_text_px(
    factory: Option<&IDWriteFactory>,
    family: PCWSTR,
    text: &str,
    logical_size: f32,
    weight: DWRITE_FONT_WEIGHT,
    scale: f32,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    let font_size = (logical_size * scale).max(1.0);
    if let Some(factory) = factory
        && let Ok(format) = create_dwrite_format(factory, family, weight, font_size)
    {
        let wide: Vec<u16> = text.encode_utf16().collect();
        if let Ok(layout) =
            unsafe { factory.CreateTextLayout(&wide, &format, 10_000.0, 1_000.0) }
        {
            let mut metrics = DWRITE_TEXT_METRICS::default();
            if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
                return metrics
                    .widthIncludingTrailingWhitespace
                    .max(metrics.width);
            }
        }
    }
    text.chars()
        .map(|ch| if ch.is_ascii() { 0.58 } else { 1.0 })
        .sum::<f32>()
        * font_size
}

fn token_progress_labels(display: &TokenDisplay) -> Vec<&'static str> {
    if display.secondary_used.is_some() {
        vec!["5h", "7d"]
    } else if display.primary_used.is_some() && !display.primary_label.is_empty() {
        vec![display.primary_label]
    } else {
        Vec::new()
    }
}

fn cell_pad_for_capsule(capsule: bool) -> f32 {
    if capsule {
        CAPSULE_PAD_X
    } else {
        CELL_PAD_X
    }
}

fn measure_cell_width(
    cell: &StripCell,
    token_style: TaskbarTokenStyle,
    stock_style: TaskbarStockStyle,
    scale: f32,
    factory: Option<&IDWriteFactory>,
    family: PCWSTR,
) -> i32 {
    let measure = |text: &str, size: f32, weight: DWRITE_FONT_WEIGHT| {
        measure_text_px(factory, family, text, size, weight, scale)
    };
    let total = match cell {
        StripCell::Token(token) => {
            let capsule = token_style == TaskbarTokenStyle::RoundedCapsule;
            let display = &token.display;
            let icon = ICON_SIZE * scale;
            let icon_part = icon + ICON_GAP * scale;
            let content = match token_style {
                TaskbarTokenStyle::CompactSingle | TaskbarTokenStyle::RoundedCapsule => {
                    icon_part + measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM)
                }
                TaskbarTokenStyle::TwoLine => {
                    let width1 =
                        measure(&display.line1_text, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM);
                    let width2 = display
                        .line2_text
                        .as_deref()
                        .map_or(0.0, |text| measure(text, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM));
                    icon_part + width1.max(width2)
                }
                TaskbarTokenStyle::BigDigits => {
                    icon_part + measure(&display.single_text, FONT_BIG, DWRITE_FONT_WEIGHT_BOLD)
                }
                TaskbarTokenStyle::SignalBars => {
                    if display.primary_used.is_some() {
                        icon_part + SIGNAL_W * scale
                    } else {
                        icon_part
                            + measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM)
                    }
                }
                TaskbarTokenStyle::ProgressBars => {
                    if display.primary_used.is_some() {
                        let labels = token_progress_labels(display);
                        let label_part = if labels.is_empty() {
                            0.0
                        } else {
                            let label_w = labels
                                .iter()
                                .map(|label| {
                                    measure(label, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM)
                                })
                                .fold(0.0, f32::max);
                            label_w + PROGRESS_LABEL_GAP * scale
                        };
                        icon_part + label_part + PROGRESS_W * scale
                    } else {
                        icon_part
                            + measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM)
                    }
                }
                TaskbarTokenStyle::Rings => {
                    if display.primary_used.is_some() {
                        RING_BOX * scale
                    } else {
                        icon_part
                            + measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM)
                    }
                }
            };
            content + 2.0 * cell_pad_for_capsule(capsule) * scale
        }
        StripCell::Stock(stock) => {
            let capsule = stock_style == TaskbarStockStyle::RoundedCapsule;
            let name_w = measure(&stock.name, FONT_NAME, DWRITE_FONT_WEIGHT_MEDIUM);
            let pct_w = measure(&stock.percent_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
            let content = match stock_style {
                TaskbarStockStyle::CompactSingle
                | TaskbarStockStyle::RoundedCapsule
                | TaskbarStockStyle::MinimalChange => {
                    let value = if stock_style == TaskbarStockStyle::MinimalChange {
                        &stock.minimal_text
                    } else {
                        &stock.percent_text
                    };
                    let value_w = measure(value, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                    name_w + TEXT_GAP * scale + value_w
                }
                TaskbarStockStyle::TwoLine => name_w.max(pct_w),
                TaskbarStockStyle::BigDigits => {
                    let small_name = measure(&stock.name, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM);
                    small_name.max(measure(
                        &stock.percent_text,
                        FONT_BIG,
                        DWRITE_FONT_WEIGHT_BOLD,
                    ))
                }
                TaskbarStockStyle::PriceQuote => {
                    let price_w =
                        measure(&stock.price_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                    name_w.max(price_w + TEXT_GAP * scale + pct_w)
                }
                TaskbarStockStyle::IntradayChart => {
                    name_w.max(pct_w) + TEXT_GAP * scale + CHART_W * scale
                }
            };
            content + 2.0 * cell_pad_for_capsule(capsule) * scale
        }
    };
    total.ceil().max(1.0) as i32
}

#[derive(Clone, Copy)]
struct StripColors {
    val_rgb: (u8, u8, u8),
    generic_rgb: (u8, u8, u8),
    track_rgba: (u8, u8, u8, u8),
}

impl StripColors {
    fn for_theme(light: bool) -> Self {
        if light {
            Self {
                val_rgb: (15, 23, 42),
                generic_rgb: (71, 85, 105),
                track_rgba: (0, 0, 0, 32),
            }
        } else {
            Self {
                val_rgb: (244, 247, 251),
                generic_rgb: (148, 163, 184),
                track_rgba: (255, 255, 255, 40),
            }
        }
    }
}

struct StripDrawCtx<'a> {
    rt: &'a ID2D1DCRenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    dwrite_factory: &'a IDWriteFactory,
    font_family: PCWSTR,
    fmt_small: &'a IDWriteTextFormat,
    fmt_name: &'a IDWriteTextFormat,
    fmt_val: &'a IDWriteTextFormat,
    fmt_big: &'a IDWriteTextFormat,
    fmt_badge: Option<&'a IDWriteTextFormat>,
    icon_bitmaps: Option<&'a CachedIconBitmaps>,
    generic_icon: Option<&'a ID2D1PathGeometry>,
    round_stroke: Option<&'a ID2D1StrokeStyle>,
    scale: f32,
    light: bool,
    colors: StripColors,
}

impl StripDrawCtx<'_> {
    fn measure(&self, text: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> f32 {
        measure_text_px(
            Some(self.dwrite_factory),
            self.font_family,
            text,
            size,
            weight,
            self.scale,
        )
    }

    fn solid(&self, rgb: (u8, u8, u8)) -> D2D1_COLOR_F {
        rgba_f(rgb.0, rgb.1, rgb.2, 255)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_text(
        &self,
        format: &IDWriteTextFormat,
        text: &str,
        left: f32,
        top: f32,
        width: f32,
        bottom: f32,
        color: D2D1_COLOR_F,
    ) {
        if text.is_empty() || width <= 0.0 || bottom <= top {
            return;
        }
        unsafe {
            self.brush.SetColor(&color);
            let wide: Vec<u16> = text.encode_utf16().collect();
            let rect = D2D_RECT_F {
                left,
                top,
                right: left + width,
                bottom,
            };
            let _ = self.rt.DrawText(
                &wide,
                format,
                &rect,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_NONE,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_icon(&self, kind: ProviderIconKind, left: f32, center_y: f32, size: f32) {
        let top = center_y - size * 0.5;
        if let Some(bitmap) = self.icon_bitmaps.and_then(|bitmaps| bitmaps.get(kind, self.light)) {
            let dest = D2D_RECT_F {
                left,
                top,
                right: left + size,
                bottom: top + size,
            };
            unsafe {
                let _ = self.rt.DrawBitmap(
                    bitmap,
                    Some(&dest),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        } else if let Some(geometry) = self.generic_icon {
            let cx = (left + size * 0.5).round();
            let cy = center_y.round();
            let stroke = (1.35 * self.scale).max(1.25);
            unsafe {
                self.brush.SetColor(&self.solid(self.colors.generic_rgb));
                self.rt
                    .SetTransform(&Matrix3x2::translation(cx, cy));
                let _ = self
                    .rt
                    .DrawGeometry(geometry, self.brush, stroke, self.round_stroke);
                self.rt.SetTransform(&Matrix3x2::identity());
            }
        }
    }

    fn draw_chip(&self, left: f32, top: f32, width: f32, height: f32, radius: f32, accent: (u8, u8, u8)) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let chip = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush
                .SetColor(&rgba_f(accent.0, accent.1, accent.2, 42));
            self.rt.FillRoundedRectangle(&chip, self.brush);
            self.brush
                .SetColor(&rgba_f(accent.0, accent.1, accent.2, 115));
            let stroke = (1.0 * self.scale).max(1.0);
            let _ = self
                .rt
                .DrawRoundedRectangle(&chip, self.brush, stroke, self.round_stroke);
        }
    }

    fn fill_rounded_rect(
        &self,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        radius: f32,
        color: D2D1_COLOR_F,
    ) {
        if width <= 0.0 || height <= 0.0 {
            return;
        }
        let rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            radiusX: radius,
            radiusY: radius,
        };
        unsafe {
            self.brush.SetColor(&color);
            self.rt.FillRoundedRectangle(&rect, self.brush);
        }
    }

    fn draw_signal_layer(
        &self,
        left: f32,
        bottom: f32,
        percent: f32,
        rgb: (u8, u8, u8),
    ) {
        let s = self.scale;
        let track = self.colors.track_rgba;
        let track_color = rgba_f(track.0, track.1, track.2, track.3);
        let fill_color = self.solid(rgb);
        let bar_w = SIGNAL_BAR_W * s;
        let step = (SIGNAL_BAR_W + SIGNAL_BAR_GAP) * s;
        for (index, logical_height) in SIGNAL_BAR_HEIGHTS.iter().enumerate() {
            let bar_h = logical_height * s;
            let x = left + index as f32 * step;
            let top = bottom - bar_h;
            let radius = (bar_w * 0.5).min(bar_h * 0.5);
            self.fill_rounded_rect(x, top, bar_w, bar_h, radius, track_color);
            let ratio =
                (percent * SIGNAL_BARS as f32 / 100.0 - index as f32).clamp(0.0, 1.0);
            if ratio > 0.0 {
                let fill_h = (bar_h * ratio).max(1.0 * s).min(bar_h);
                self.fill_rounded_rect(
                    x,
                    bottom - fill_h,
                    bar_w,
                    fill_h,
                    radius.min(fill_h * 0.5),
                    fill_color,
                );
            }
        }
    }

    fn draw_bar(&self, left: f32, top: f32, width: f32, height: f32, percent: f32, rgb: (u8, u8, u8)) {
        let radius = height * 0.5;
        let track = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left,
                top,
                right: left + width,
                bottom: top + height,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let track_rgba = self.colors.track_rgba;
        unsafe {
            self.brush.SetColor(&rgba_f(
                track_rgba.0,
                track_rgba.1,
                track_rgba.2,
                track_rgba.3,
            ));
            self.rt.FillRoundedRectangle(&track, self.brush);
            let ratio = (percent / 100.0).clamp(0.0, 1.0);
            if percent > 0.0 {
                let fill_w = (width * ratio)
                    .max(2.0 * self.scale)
                    .min(width);
                let fill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left,
                        top,
                        right: left + fill_w,
                        bottom: top + height,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                self.brush.SetColor(&self.solid(rgb));
                self.rt.FillRoundedRectangle(&fill, self.brush);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_arc(
        &self,
        cx: f32,
        cy: f32,
        radius: f32,
        stroke: f32,
        start: f32,
        sweep: f32,
        color: D2D1_COLOR_F,
    ) {
        if sweep.abs() < 0.001 {
            return;
        }
        let segments = ((sweep.abs() / (std::f32::consts::PI / 36.0)).ceil() as i32).max(1);
        let step = sweep / segments as f32;
        unsafe {
            self.brush.SetColor(&color);
            let mut prev = Vector2::new(
                cx + radius * start.cos(),
                cy + radius * start.sin(),
            );
            for index in 1..=segments {
                let angle = start + step * index as f32;
                let next = Vector2::new(cx + radius * angle.cos(), cy + radius * angle.sin());
                let _ = self
                    .rt
                    .DrawLine(prev, next, self.brush, stroke, self.round_stroke);
                prev = next;
            }
        }
    }

    fn track_arc_color(&self) -> D2D1_COLOR_F {
        let track = self.colors.track_rgba;
        rgba_f(track.0, track.1, track.2, track.3.max(48))
    }

    fn draw_sparkline(
        &self,
        stock: &StockDisplay,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        rgb: (u8, u8, u8),
    ) {
        if stock.previous <= 0.0 || stock.points.is_empty() || width <= 1.0 || height <= 1.0 {
            return;
        }
        let mid = top + height * 0.5;
        let track_rgba = self.colors.track_rgba;
        let max_dev = stock
            .points
            .iter()
            .map(|(_, price)| (price - stock.previous).abs())
            .fold(stock.previous * 0.001, f64::max)
            .max(1e-9);
        let amp = (height * 0.5 - 1.5 * self.scale).max(1.0);
        let span = stock.span.max(1.0);
        let map = |(minute, price): (u16, f64)| {
            let ratio = (minute as f32 / span).clamp(0.0, 1.0);
            let delta = ((price - stock.previous) / max_dev).clamp(-1.0, 1.0) as f32;
            Vector2::new(left + width * ratio, mid - amp * delta)
        };
        unsafe {
            self.brush.SetColor(&rgba_f(
                track_rgba.0,
                track_rgba.1,
                track_rgba.2,
                track_rgba.3,
            ));
            let baseline_stroke = (1.0 * self.scale).max(1.0);
            let _ = self.rt.DrawLine(
                Vector2::new(left, mid),
                Vector2::new(left + width, mid),
                self.brush,
                baseline_stroke,
                self.round_stroke,
            );
            self.brush.SetColor(&self.solid(rgb));
            let stroke = (1.35 * self.scale).max(1.1);
            if stock.points.len() == 1 {
                let point = map(stock.points[0]);
                let radius = (1.5 * self.scale).max(1.0);
                let dot = D2D1_ELLIPSE {
                    point,
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillEllipse(&dot, self.brush);
            }
            for pair in stock.points.windows(2) {
                if pair[0].0 == pair[1].0 || pair[1].0 as i32 - pair[0].0 as i32 > 1 {
                    continue;
                }
                let _ = self.rt.DrawLine(
                    map(pair[0]),
                    map(pair[1]),
                    self.brush,
                    stroke,
                    self.round_stroke,
                );
            }
        }
    }

    fn draw_token_cell(
        &self,
        icon: ProviderIconKind,
        display: &TokenDisplay,
        style: TaskbarTokenStyle,
        x: f32,
        width: f32,
        height: f32,
    ) {
        let s = self.scale;
        let capsule = style == TaskbarTokenStyle::RoundedCapsule;
        let pad = cell_pad_for_capsule(capsule) * s;
        let content_x = x + pad;
        let primary_num_rgb = if display.is_error {
            (251, 113, 133)
        } else if let Some(used) = display.primary_used {
            severity_rgb(used, false)
        } else {
            self.colors.val_rgb
        };
        if capsule {
            let accent = if display.is_error {
                (251, 113, 133)
            } else if let Some(used) = display.primary_used {
                severity_rgb(used, false)
            } else {
                self.colors.generic_rgb
            };
            let chip_w = (width - 4.0 * s).max(0.0);
            let chip_h = (height - 5.0 * s).max(0.0);
            self.draw_chip(x + 2.0 * s, 2.5 * s, chip_w, chip_h, chip_h * 0.5, accent);
        }
        let icon_size = ICON_SIZE * s;
        let icon_left = content_x;
        let after_icon = content_x + icon_size + ICON_GAP * s;
        let full_bottom = height;
        match style {
            TaskbarTokenStyle::CompactSingle | TaskbarTokenStyle::RoundedCapsule => {
                self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                let text_w = self.measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                self.draw_text(
                    self.fmt_val,
                    &display.single_text,
                    after_icon,
                    0.0,
                    text_w,
                    full_bottom,
                    self.solid(primary_num_rgb),
                );
            }
            TaskbarTokenStyle::TwoLine => {
                self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                let line1_w = self.measure(&display.line1_text, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM);
                if let Some(line2) = display.line2_text.as_deref() {
                    let line2_rgb = display
                        .secondary_used
                        .map(|used| severity_rgb(used, false))
                        .unwrap_or(self.colors.val_rgb);
                    self.draw_text(
                        self.fmt_small,
                        &display.line1_text,
                        after_icon,
                        0.0,
                        line1_w,
                        height * 0.5,
                        self.solid(primary_num_rgb),
                    );
                    let line2_w = self.measure(line2, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM);
                    self.draw_text(
                        self.fmt_small,
                        line2,
                        after_icon,
                        height * 0.5,
                        line2_w,
                        full_bottom,
                        self.solid(line2_rgb),
                    );
                } else {
                    self.draw_text(
                        self.fmt_small,
                        &display.line1_text,
                        after_icon,
                        0.0,
                        line1_w,
                        full_bottom,
                        self.solid(primary_num_rgb),
                    );
                }
            }
            TaskbarTokenStyle::BigDigits => {
                self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                let text_w = self.measure(&display.single_text, FONT_BIG, DWRITE_FONT_WEIGHT_BOLD);
                self.draw_text(
                    self.fmt_big,
                    &display.single_text,
                    after_icon,
                    0.0,
                    text_w,
                    full_bottom,
                    self.solid(primary_num_rgb),
                );
            }
            TaskbarTokenStyle::SignalBars => {
                self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                if let Some(primary) = display.primary_used {
                    let row_h = SIGNAL_ROW_H * s;
                    let row_gap = SIGNAL_ROW_GAP * s;
                    let group_h = if display.secondary_used.is_some() {
                        row_h * 2.0 + row_gap
                    } else {
                        row_h
                    };
                    let group_top = ((height - group_h) * 0.5).max(0.0);
                    if let Some(secondary) = display.secondary_used {
                        self.draw_signal_layer(
                            after_icon,
                            group_top + row_h,
                            primary,
                            severity_rgb(primary, false),
                        );
                        self.draw_signal_layer(
                            after_icon,
                            group_top + row_h + row_gap + row_h,
                            secondary,
                            severity_rgb(secondary, false),
                        );
                    } else {
                        self.draw_signal_layer(
                            after_icon,
                            group_top + row_h,
                            primary,
                            severity_rgb(primary, false),
                        );
                    }
                } else {
                    let text_w = self.measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                    self.draw_text(
                        self.fmt_val,
                        &display.single_text,
                        after_icon,
                        0.0,
                        text_w,
                        full_bottom,
                        self.solid(primary_num_rgb),
                    );
                }
            }
            TaskbarTokenStyle::ProgressBars => {
                self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                if let Some(primary) = display.primary_used {
                    let labels = token_progress_labels(display);
                    let label_w = labels
                        .iter()
                        .map(|label| self.measure(label, FONT_SMALL, DWRITE_FONT_WEIGHT_MEDIUM))
                        .fold(0.0, f32::max);
                    let bars_x = if labels.is_empty() {
                        after_icon
                    } else {
                        after_icon + label_w + PROGRESS_LABEL_GAP * s
                    };
                    let bar_w = PROGRESS_W * s;
                    let bar_h = 4.0 * s;
                    if let Some(secondary) = display.secondary_used {
                        for (row_index, value) in [primary, secondary].into_iter().enumerate() {
                            let row_top = row_index as f32 * height * 0.5;
                            let row_bottom = row_top + height * 0.5;
                            if let Some(label) = labels.get(row_index).copied() {
                                let label_color = self.solid(self.colors.generic_rgb);
                                self.draw_text(
                                    self.fmt_small,
                                    label,
                                    after_icon,
                                    row_top,
                                    label_w,
                                    row_bottom,
                                    label_color,
                                );
                            }
                            let bar_top = row_top + (height * 0.5 - bar_h) * 0.5;
                            self.draw_bar(
                                bars_x,
                                bar_top,
                                bar_w,
                                bar_h,
                                value,
                                severity_rgb(value, false),
                            );
                        }
                    } else {
                        if let Some(label) = labels.first().copied() {
                            let label_color = self.solid(self.colors.generic_rgb);
                            self.draw_text(
                                self.fmt_small,
                                label,
                                after_icon,
                                0.0,
                                label_w,
                                full_bottom,
                                label_color,
                            );
                        }
                        let bar_top = height * 0.5 - bar_h * 0.5;
                        self.draw_bar(
                            bars_x,
                            bar_top,
                            bar_w,
                            bar_h,
                            primary,
                            severity_rgb(primary, false),
                        );
                    }
                } else {
                    let text_w = self.measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                    self.draw_text(
                        self.fmt_val,
                        &display.single_text,
                        after_icon,
                        0.0,
                        text_w,
                        full_bottom,
                        self.solid(primary_num_rgb),
                    );
                }
            }
            TaskbarTokenStyle::Rings => {
                if let Some(primary) = display.primary_used {
                    let cx = content_x + RING_BOX * s * 0.5;
                    let cy = height * 0.5;
                    let radius = RING_RADIUS * s;
                    let stroke = 2.4 * s;
                    let track = self.track_arc_color();
                    if let Some(secondary) = display.secondary_used {
                        self.draw_arc(
                            cx,
                            cy,
                            radius,
                            stroke,
                            RING_TOP_START,
                            RING_TOP_SPAN,
                            track,
                        );
                        self.draw_arc(
                            cx,
                            cy,
                            radius,
                            stroke,
                            RING_TOP_START,
                            RING_TOP_SPAN * (primary / 100.0).clamp(0.0, 1.0),
                            self.solid(severity_rgb(primary, false)),
                        );
                        self.draw_arc(
                            cx,
                            cy,
                            radius,
                            stroke,
                            RING_BOTTOM_START,
                            -RING_BOTTOM_SPAN,
                            track,
                        );
                        self.draw_arc(
                            cx,
                            cy,
                            radius,
                            stroke,
                            RING_BOTTOM_START,
                            -RING_BOTTOM_SPAN * (secondary / 100.0).clamp(0.0, 1.0),
                            self.solid(severity_rgb(secondary, false)),
                        );
                    } else {
                        let full = std::f32::consts::TAU;
                        self.draw_arc(cx, cy, radius, stroke, 0.0, full, track);
                        self.draw_arc(
                            cx,
                            cy,
                            radius,
                            stroke,
                            -std::f32::consts::FRAC_PI_2,
                            full * (primary / 100.0).clamp(0.0, 1.0),
                            self.solid(severity_rgb(primary, false)),
                        );
                    }
                    let icon_size = RING_ICON * s;
                    self.draw_icon(
                        icon,
                        cx - icon_size * 0.5,
                        cy,
                        icon_size,
                    );
                } else {
                    self.draw_icon(icon, icon_left, height * 0.5, icon_size);
                    let text_w = self.measure(&display.single_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                    self.draw_text(
                        self.fmt_val,
                        &display.single_text,
                        after_icon,
                        0.0,
                        text_w,
                        full_bottom,
                        self.solid(primary_num_rgb),
                    );
                }
            }
        }
    }

    fn draw_stock_cell(
        &self,
        stock: &StockDisplay,
        style: TaskbarStockStyle,
        x: f32,
        width: f32,
        height: f32,
    ) {
        let s = self.scale;
        let capsule = style == TaskbarStockStyle::RoundedCapsule;
        let pad = cell_pad_for_capsule(capsule) * s;
        let content_x = x + pad;
        let content_w = (width - pad * 2.0).max(0.0);
        let val_color = self.solid(self.colors.val_rgb);
        let stock_rgb = (
            (stock.color >> 16) as u8,
            (stock.color >> 8) as u8,
            stock.color as u8,
        );
        let stock_color = self.solid(stock_rgb);
        if capsule {
            let chip_w = (width - 4.0 * s).max(0.0);
            let chip_h = (height - 5.0 * s).max(0.0);
            self.draw_chip(
                x + 2.0 * s,
                2.5 * s,
                chip_w,
                chip_h,
                chip_h * 0.5,
                stock_rgb,
            );
        }
        let name_w = self.measure(&stock.name, FONT_NAME, DWRITE_FONT_WEIGHT_MEDIUM);
        let pct_w = self.measure(&stock.percent_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
        let gap = TEXT_GAP * s;
        match style {
            TaskbarStockStyle::CompactSingle | TaskbarStockStyle::RoundedCapsule => {
                self.draw_text(
                    self.fmt_name,
                    &stock.name,
                    content_x,
                    0.0,
                    name_w,
                    height,
                    val_color,
                );
                self.draw_text(
                    self.fmt_val,
                    &stock.percent_text,
                    content_x + name_w + gap,
                    0.0,
                    pct_w,
                    height,
                    stock_color,
                );
            }
            TaskbarStockStyle::TwoLine => {
                self.draw_text(
                    self.fmt_name,
                    &stock.name,
                    content_x,
                    0.0,
                    content_w,
                    height * 0.5,
                    val_color,
                );
                self.draw_text(
                    self.fmt_val,
                    &stock.percent_text,
                    content_x,
                    height * 0.5,
                    content_w,
                    height,
                    stock_color,
                );
            }
            TaskbarStockStyle::BigDigits => {
                self.draw_text(
                    self.fmt_small,
                    &stock.name,
                    content_x,
                    0.0,
                    content_w,
                    height * 0.5,
                    val_color,
                );
                self.draw_text(
                    self.fmt_big,
                    &stock.percent_text,
                    content_x,
                    height * 0.5,
                    content_w,
                    height,
                    stock_color,
                );
            }
            TaskbarStockStyle::PriceQuote => {
                let price_w =
                    self.measure(&stock.price_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                self.draw_text(
                    self.fmt_name,
                    &stock.name,
                    content_x,
                    0.0,
                    content_w,
                    height * 0.5,
                    val_color,
                );
                let total_w = price_w + gap + pct_w;
                let line_left = content_x + (content_w - total_w).max(0.0) * 0.5;
                self.draw_text(
                    self.fmt_val,
                    &stock.price_text,
                    line_left,
                    height * 0.5,
                    price_w,
                    height,
                    val_color,
                );
                self.draw_text(
                    self.fmt_val,
                    &stock.percent_text,
                    line_left + price_w + gap,
                    height * 0.5,
                    pct_w,
                    height,
                    stock_color,
                );
            }
            TaskbarStockStyle::IntradayChart => {
                let left_w = name_w.max(pct_w);
                self.draw_text(
                    self.fmt_name,
                    &stock.name,
                    content_x,
                    0.0,
                    left_w,
                    height * 0.5,
                    val_color,
                );
                self.draw_text(
                    self.fmt_val,
                    &stock.percent_text,
                    content_x,
                    height * 0.5,
                    left_w,
                    height,
                    stock_color,
                );
                let chart_left = content_x + left_w + gap;
                let chart_top = 4.0 * s;
                let chart_h = (height - 8.0 * s).max(4.0 * s);
                self.draw_sparkline(
                    stock,
                    chart_left,
                    chart_top,
                    CHART_W * s,
                    chart_h,
                    stock_rgb,
                );
            }
            TaskbarStockStyle::MinimalChange => {
                let min_w =
                    self.measure(&stock.minimal_text, FONT_VALUE, DWRITE_FONT_WEIGHT_MEDIUM);
                self.draw_text(
                    self.fmt_name,
                    &stock.name,
                    content_x,
                    0.0,
                    name_w,
                    height,
                    val_color,
                );
                self.draw_text(
                    self.fmt_val,
                    &stock.minimal_text,
                    content_x + name_w + gap,
                    0.0,
                    min_w,
                    height,
                    stock_color,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_strip_d2d(
    ctx: &StripDrawCtx<'_>,
    mem_dc: HDC,
    w: i32,
    h: i32,
    hovered: bool,
    token_style: TaskbarTokenStyle,
    stock_style: TaskbarStockStyle,
    cells: &[StripCell],
    widths: &[i32],
) -> windows::core::Result<()> {
    let dc_rect = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    unsafe {
        ctx.rt.BindDC(mem_dc, &dc_rect)?;
        ctx.rt.BeginDraw();
        ctx.rt.SetTransform(&Matrix3x2::identity());
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        ctx.rt.Clear(Some(&transparent));

        // 1. 矢量圆角胶囊背景（Hover 时略微加深提高反馈）
        let (bg_r, bg_g, bg_b, bg_a) = match (ctx.light, hovered) {
            (false, true) => (255, 255, 255, 36),
            (false, false) => (255, 255, 255, 16),
            (true, true) => (0, 0, 0, 28),
            (true, false) => (0, 0, 0, 12),
        };
        let scale = ctx.scale;
        let radius = (6.0 * scale).round();
        let capsule = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: 0.0,
                top: 0.0,
                right: w as f32,
                bottom: h as f32,
            },
            radiusX: radius,
            radiusY: radius,
        };
        let bg_color = rgba_f(bg_r, bg_g, bg_b, bg_a);
        ctx.brush.SetColor(&bg_color);
        ctx.rt.FillRoundedRectangle(&capsule, ctx.brush);

        let pad_x = (6.0 * scale).round();
        let dev_badge_slot = if app_identity::IS_DEV {
            (28.0 * scale).round()
        } else {
            0.0
        };

        // DEV 版：琥珀色圆角描边 + 胶囊最左侧橙底深字 DEV 徽标
        if app_identity::IS_DEV {
            let stroke_w = (1.25 * scale).max(1.0);
            let inset = stroke_w * 0.5;
            let inset_radius = (radius - inset).max(0.0);
            let inset_capsule = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: inset,
                    top: inset,
                    right: w as f32 - inset,
                    bottom: h as f32 - inset,
                },
                radiusX: inset_radius,
                radiusY: inset_radius,
            };
            ctx.brush.SetColor(&rgba_f(245, 158, 11, 210));
            ctx.rt
                .DrawRoundedRectangle(&inset_capsule, ctx.brush, stroke_w, ctx.round_stroke);

            let badge_left = pad_x;
            let badge_w = (20.0 * scale).round().max(16.0);
            let badge_h = (13.0 * scale).round().max(10.0);
            let badge_top = ((h as f32 - badge_h) * 0.5).round();
            let badge_radius = (3.0 * scale).round();
            let badge_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: badge_left,
                    top: badge_top,
                    right: badge_left + badge_w,
                    bottom: badge_top + badge_h,
                },
                radiusX: badge_radius,
                radiusY: badge_radius,
            };
            ctx.brush.SetColor(&rgba_f(245, 158, 11, 255));
            ctx.rt.FillRoundedRectangle(&badge_rect, ctx.brush);

            if let Some(fmt_badge) = ctx.fmt_badge {
                let badge_wide: Vec<u16> = "DEV".encode_utf16().collect();
                let badge_text_rect = D2D_RECT_F {
                    left: badge_left,
                    top: badge_top,
                    right: badge_left + badge_w,
                    bottom: badge_top + badge_h,
                };
                ctx.brush.SetColor(&rgba_f(17, 24, 39, 255));
                ctx.rt.DrawText(
                    &badge_wide,
                    fmt_badge,
                    &badge_text_rect,
                    ctx.brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // 2. 按项独立测宽依次绘制，绘制宽度与避让规划共用同一组 item widths
        let mut cell_x = pad_x + dev_badge_slot;
        for (index, cell) in cells.iter().enumerate() {
            let cell_w = widths.get(index).copied().unwrap_or(0) as f32;
            match cell {
                StripCell::Token(token) => {
                    ctx.draw_token_cell(token.icon, &token.display, token_style, cell_x, cell_w, h as f32)
                }
                StripCell::Stock(stock) => {
                    ctx.draw_stock_cell(stock, stock_style, cell_x, cell_w, h as f32)
                }
            }
            cell_x += cell_w;
        }

        ctx.rt.EndDraw(None, None)
    }
}

fn rgba_f(r: u8, g: u8, b: u8, a: u8) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: a as f32 / 255.0,
    }
}

/// 通过 Direct2D + DirectWrite 将矢量胶囊、进度条与清晰文字绘制到 32bpp 预乘 DIB，再用 UpdateLayeredWindow 提交
#[allow(clippy::too_many_arguments)]
fn paint_layered_strip(
    hwnd: HWND,
    w: i32,
    h: i32,
    scale: f32,
    light: bool,
    hovered: bool,
    token_style: TaskbarTokenStyle,
    stock_style: TaskbarStockStyle,
    cells: &[StripCell],
    widths: &[i32],
    renderer: Option<&mut D2DStripRenderer>,
) {
    if w <= 0 || h <= 0 {
        return;
    }

    unsafe {
        let screen_dc = GetDC(None);
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        let Some(bmp) = create_top_down_dib(w, h) else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return;
        };
        let old_bmp = SelectObject(mem_dc, bmp.into());

        let painted = renderer.is_some_and(|r| {
            r.paint_to_dc(
                mem_dc,
                w,
                h,
                scale,
                light,
                hovered,
                token_style,
                stock_style,
                cells,
                widths,
            )
        });

        if painted {
            let sz = SIZE { cx: w, cy: h };
            let src_pt = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                None,
                Some(&sz),
                Some(mem_dc),
                Some(&src_pt),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }

        SelectObject(mem_dc, old_bmp);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
    }
}

unsafe fn create_top_down_dib(w: i32, h: i32) -> Option<HBITMAP> {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut ptr: *mut c_void = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut ptr, None, 0).ok()? };
    if ptr.is_null() {
        unsafe {
            let _ = DeleteObject(bmp.into());
        }
        return None;
    }
    Some(bmp)
}

fn severity_rgb(used_percent: f32, is_error: bool) -> (u8, u8, u8) {
    if is_error || used_percent >= 85.0 {
        (251, 113, 133)
    } else if used_percent >= 60.0 {
        (251, 191, 36)
    } else {
        (52, 211, 153)
    }
}
