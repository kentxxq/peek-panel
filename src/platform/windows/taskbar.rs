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
    D2D1_DASH_STYLE_SOLID, D2D1_DRAW_TEXT_OPTIONS_NONE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_FEATURE_LEVEL_DEFAULT, D2D1_LINE_JOIN_ROUND, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory,
    ID2D1Bitmap, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection,
    IDWriteTextFormat,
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
use crate::core::config::{ProviderConfig, TaskbarBoundsMode};
use crate::core::model::{
    BoardDisplayState, DockEdge, PrimaryMetricMode, ProviderStatus, QuotaSnapshot,
};
use crate::core::scheduler::SnapshotStore;
use crate::platform::UiRuntimeState;
use crate::platform::windows::autostart::is_taskbar_light_theme;
use crate::platform::windows::taskbar_avoid::{AvoidancePlanner, LayoutQuery, StripPlacement};
use crate::platform::windows::tray::TrayHandle;

const WM_TASKBAR_REDRAW: u32 = WM_APP + 31;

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
                let cfg_sig = (max_items, avoid_overlap, bounds_mode, offset_x);
                let config_changed = !last_enabled || last_taskbar_cfg != Some(cfg_sig);

                last_ver = ver;
                last_ui_ver = ui_ver;
                last_taskbar_cfg = Some(cfg_sig);
                last_enabled = true;
                let snaps = store.list();
                let hovered = TB_HOVERED.load(Ordering::Acquire);
                let freeze_recovery = hovered || ui_state.is_tray_card_visible();
                let metric_mode = ui_state.primary_metric();
                layout_and_paint(
                    hwnd,
                    &snaps,
                    &store,
                    &cfg.providers,
                    max_items,
                    metric_mode,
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

/// 计算任务栏紧邻托盘左侧并避让第三方插件后的位置，按需更新窗口与 UpdateLayeredWindow 内容
#[allow(clippy::too_many_arguments)]
fn layout_and_paint(
    hwnd: HWND,
    snapshots: &[QuotaSnapshot],
    store: &SnapshotStore,
    providers: &[ProviderConfig],
    max_items: usize,
    metric_mode: PrimaryMetricMode,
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
            let label = if stock.name.is_empty() { stock.code() } else { &stock.name };
            cells.push(StripCell {
                stock: Some((label.chars().take(5).collect(), quote.color(market.color_scheme))),
                icon: ProviderIconKind::Generic,
                value_text: quote.percent(),
                percent: 0.,
                is_error: false,
            });
        }
    }
    cells.extend(build_cells(snapshots, providers, max_items - cells.len(), metric_mode));
    if cells.is_empty() {
        hide_strip(hwnd, planner, paint_state);
        return;
    }

    // 避让规划与绘制共用等宽单元格，按最长行情标签和百分比扩展。
    let logical_width = cells.iter().filter_map(|cell| {
        let (name, _) = cell.stock.as_ref()?;
        Some((name.chars().count() * 13).max(cell.value_text.len() * 8) + 8)
    }).max().unwrap_or(42).max(42);
    let cell_w = (logical_width as f32 * scale).round() as i32;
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

    // 保留避让器既有的宽度裁剪契约，行情文本仅按能完整容纳的格数参与布局。
    if cells.first().is_some_and(|cell| cell.stock.is_some()) {
        let capacity = ((bar_w / 3 - 2 * pad_x - extra_width) / cell_w).max(1);
        cells.truncate(capacity as usize);
    }
    let placement = planner.plan(&LayoutQuery {
        shell,
        self_hwnd: hwnd,
        shell_rect,
        bar_w,
        bar_h,
        scale,
        tray_left_in_shell,
        total_cells: cells.len(),
        cell_w,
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
        paint_layered_strip(
            hwnd,
            strip_w,
            strip_h,
            scale,
            light,
            hovered,
            &cells[..items.min(cells.len())],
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

struct StripCell {
    stock: Option<(String, u32)>,
    icon: ProviderIconKind,
    value_text: String,
    percent: f32,
    is_error: bool,
}

fn build_cells(
    snapshots: &[QuotaSnapshot],
    providers: &[ProviderConfig],
    max_items: usize,
    metric_mode: PrimaryMetricMode,
) -> Vec<StripCell> {
    snapshots
        .iter()
        .take(max_items)
        .map(|s| {
            let icon = resolve_icon_kind(&s.provider_id, &s.display_name, providers);
            match s.select_primary(metric_mode) {
                // 优先展示有效数值；失败状态若由调度器保留了上次有效值，同样按正常用量渲染
                Some(w) => StripCell {
                    stock: None,
                    icon,
                    value_text: format!("{:.0}%", w.used_percent),
                    percent: w.used_percent,
                    is_error: false,
                },
                None if matches!(s.status, ProviderStatus::Ok) => StripCell {
                    stock: None,
                    icon,
                    value_text: "--".to_string(),
                    percent: 0.0,
                    is_error: false,
                },
                // 首次失败且无历史数据时统一显示 !
                None => StripCell {
                    stock: None,
                    icon,
                    value_text: "!".to_string(),
                    percent: 0.0,
                    is_error: true,
                },
            }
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
    fmt_val: Option<IDWriteTextFormat>,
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
            fmt_val: None,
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
            && self.fmt_val.is_some()
            && self.generic_icon.is_some()
            && badge_ready
        {
            return true;
        }
        let val_size = (11.5 * scale).max(10.0);
        let Ok(fmt_val) = create_dwrite_format(
            &self.dwrite_factory,
            self.font_family,
            DWRITE_FONT_WEIGHT_MEDIUM,
            val_size,
        ) else {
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
        self.fmt_val = Some(fmt_val);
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
        cells: &[StripCell],
    ) -> bool {
        if !self.ensure_scaled_resources(scale) {
            return false;
        }
        for attempt in 0..2 {
            if !self.ensure_targets() {
                return false;
            }
            let (Some(rt), Some(brush), Some(fmt_val)) = (
                self.render_target.as_ref(),
                self.brush.as_ref(),
                self.fmt_val.as_ref(),
            ) else {
                return false;
            };
            if draw_strip_d2d(
                rt,
                brush,
                fmt_val,
                self.fmt_badge.as_ref(),
                self.icon_bitmaps.as_ref(),
                self.generic_icon.as_ref(),
                self.round_stroke.as_ref(),
                mem_dc,
                w,
                h,
                scale,
                light,
                hovered,
                cells,
            )
            .is_ok()
            {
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

#[allow(clippy::too_many_arguments)]
fn draw_strip_d2d(
    rt: &ID2D1DCRenderTarget,
    brush: &ID2D1SolidColorBrush,
    fmt_val: &IDWriteTextFormat,
    fmt_badge: Option<&IDWriteTextFormat>,
    icon_bitmaps: Option<&CachedIconBitmaps>,
    generic_icon: Option<&ID2D1PathGeometry>,
    round_stroke: Option<&ID2D1StrokeStyle>,
    mem_dc: HDC,
    w: i32,
    h: i32,
    scale: f32,
    light: bool,
    hovered: bool,
    cells: &[StripCell],
) -> windows::core::Result<()> {
    let dc_rect = RECT {
        left: 0,
        top: 0,
        right: w,
        bottom: h,
    };
    unsafe {
        rt.BindDC(mem_dc, &dc_rect)?;
        rt.BeginDraw();
        rt.SetTransform(&Matrix3x2::identity());
        let transparent = D2D1_COLOR_F {
            r: 0.0,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        rt.Clear(Some(&transparent));

        // 1. 矢量圆角胶囊背景（Hover 时略微加深提高反馈）
        let (bg_r, bg_g, bg_b, bg_a) = match (light, hovered) {
            (false, true) => (255, 255, 255, 36),
            (false, false) => (255, 255, 255, 16),
            (true, true) => (0, 0, 0, 28),
            (true, false) => (0, 0, 0, 12),
        };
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
        brush.SetColor(&bg_color);
        rt.FillRoundedRectangle(&capsule, brush);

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
            brush.SetColor(&rgba_f(245, 158, 11, 210));
            rt.DrawRoundedRectangle(&inset_capsule, brush, stroke_w, round_stroke);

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
            brush.SetColor(&rgba_f(245, 158, 11, 255));
            rt.FillRoundedRectangle(&badge_rect, brush);

            if let Some(fmt_badge) = fmt_badge {
                let badge_wide: Vec<u16> = "DEV".encode_utf16().collect();
                let badge_text_rect = D2D_RECT_F {
                    left: badge_left,
                    top: badge_top,
                    right: badge_left + badge_w,
                    bottom: badge_top + badge_h,
                };
                brush.SetColor(&rgba_f(17, 24, 39, 255));
                rt.DrawText(
                    &badge_wide,
                    fmt_badge,
                    &badge_text_rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        // 2. 每格官方原版图标 + 百分比数值 + 矢量细进度条
        let cells_x0 = pad_x + dev_badge_slot;
        let inner_w = (w as f32 - cells_x0 - pad_x).max(1.0);
        let cell_w = (inner_w / (cells.len().max(1) as f32)).floor();
        let bar_h = (2.5 * scale).round().max(2.0);
        let bar_y = (h as f32 - bar_h - (4.0 * scale).round()).max(0.0);
        let bar_radius = bar_h * 0.5;
        let bar_margin = (5.0 * scale).round();

        let (val_rgb, generic_rgb, track_rgba) = if light {
            ((15_u8, 23_u8, 42_u8), (71_u8, 85_u8, 105_u8), (0, 0, 0, 32))
        } else {
            (
                (244_u8, 247_u8, 251_u8),
                (148_u8, 163_u8, 184_u8),
                (255, 255, 255, 40),
            )
        };
        let val_color = rgba_f(val_rgb.0, val_rgb.1, val_rgb.2, 255);
        let generic_color = rgba_f(generic_rgb.0, generic_rgb.1, generic_rgb.2, 255);
        let track_color = rgba_f(track_rgba.0, track_rgba.1, track_rgba.2, track_rgba.3);

        let icon_size = (14.0 * scale).round();
        let icon_top = (3.0 * scale).round();
        let val_y0 = (icon_top + icon_size - (1.0 * scale).round()).max(16.0 * scale);
        let val_y1 = (bar_y - (1.0 * scale).round()).max(val_y0 + 8.0);
        let generic_stroke = (1.35 * scale).max(1.25);

        for (i, cell) in cells.iter().enumerate() {
            let cx0 = cells_x0 + (i as f32) * cell_w;
            let bx0 = cx0 + bar_margin;
            let bw = (cell_w - bar_margin * 2.0).max(10.0);

            if let Some((name, color)) = &cell.stock {
                let change = rgba_f((color >> 16) as u8, (color >> 8) as u8, *color as u8, 255);
                for (text, top, bottom, ink) in [
                    (name, icon_top, val_y0, val_color),
                    (&cell.value_text, val_y0, bar_y + bar_h, change),
                ] {
                    brush.SetColor(&ink);
                    let rect = D2D_RECT_F { left: cx0, top, right: cx0 + cell_w, bottom };
                    rt.DrawText(&text.encode_utf16().collect::<Vec<_>>(), fmt_val, &rect, brush,
                        D2D1_DRAW_TEXT_OPTIONS_NONE, DWRITE_MEASURING_MODE_NATURAL);
                }
                continue;
            }

            // 进度条轨道
            let track_rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: bx0,
                    top: bar_y,
                    right: bx0 + bw,
                    bottom: bar_y + bar_h,
                },
                radiusX: bar_radius,
                radiusY: bar_radius,
            };
            brush.SetColor(&track_color);
            rt.FillRoundedRectangle(&track_rr, brush);

            // 进度条填充
            let fill_w = (bw * (cell.percent.clamp(0.0, 100.0) / 100.0)).round();
            if fill_w > 0.0 {
                let (fr, fg, fb) = severity_rgb(cell.percent, cell.is_error);
                let fill_color = rgba_f(fr, fg, fb, 245);
                let fill_rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: bx0,
                        top: bar_y,
                        right: bx0 + fill_w.max(2.0).min(bw),
                        bottom: bar_y + bar_h,
                    },
                    radiusX: bar_radius,
                    radiusY: bar_radius,
                };
                brush.SetColor(&fill_color);
                rt.FillRoundedRectangle(&fill_rr, brush);
            }

            // 第一行：官方原版 Logo（Generic 回退矢量脉搏图标）
            if let Some(bmp) = icon_bitmaps.and_then(|b| b.get(cell.icon, light)) {
                let icon_left = (cx0 + (cell_w - icon_size) * 0.5).round();
                let dest_rect = D2D_RECT_F {
                    left: icon_left,
                    top: icon_top,
                    right: icon_left + icon_size,
                    bottom: icon_top + icon_size,
                };
                rt.DrawBitmap(
                    bmp,
                    Some(&dest_rect),
                    1.0,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            } else if let Some(geom) = generic_icon {
                let icon_cx = (cx0 + cell_w * 0.5).round();
                let icon_cy = (icon_top + icon_size * 0.5).round();
                brush.SetColor(&generic_color);
                rt.SetTransform(&Matrix3x2::translation(icon_cx, icon_cy));
                rt.DrawGeometry(geom, brush, generic_stroke, round_stroke);
                rt.SetTransform(&Matrix3x2::identity());
            }

            // 第二行：数值（如 55% / 68% / 100%）
            if !cell.value_text.is_empty() {
                let val_wide: Vec<u16> = cell.value_text.encode_utf16().collect();
                let val_rect = D2D_RECT_F {
                    left: cx0,
                    top: val_y0,
                    right: cx0 + cell_w,
                    bottom: val_y1,
                };
                brush.SetColor(&val_color);
                rt.DrawText(
                    &val_wide,
                    fmt_val,
                    &val_rect,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                    DWRITE_MEASURING_MODE_NATURAL,
                );
            }
        }

        rt.EndDraw(None, None)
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
    cells: &[StripCell],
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

        let painted = renderer
            .is_some_and(|r| r.paint_to_dc(mem_dc, w, h, scale, light, hovered, cells));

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
