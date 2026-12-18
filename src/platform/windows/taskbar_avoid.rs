//! Windows 任务栏状态条双通道避让、双模式图标边界探测与防抖状态机

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicIsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement, TreeScope_Children,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, FindWindowExW, FindWindowW, GW_CHILD, GW_HWNDNEXT,
    GWL_EXSTYLE, GWL_STYLE, GetClassNameW, GetParent, GetWindow, GetWindowLongPtrW, GetWindowRect,
    GetWindowThreadProcessId, IsIconic, IsWindowVisible, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST,
};
use windows::core::{BOOL, PCWSTR, w};

use crate::core::config::{TaskbarBoundsMode, TaskbarConfig};

const SCAN_INTERVAL: Duration = Duration::from_millis(600);
const UIA_REFRESH_INTERVAL: Duration = Duration::from_millis(2500);
const RECOVER_STABLE_DURATION: Duration = Duration::from_millis(1500);
const OSCILLATION_WINDOW: Duration = Duration::from_secs(5);
const OSCILLATION_LOCK_DURATION: Duration = Duration::from_secs(12);

/// Windows 原生任务栏子窗口类名（排除列表，不作为第三方插件避让）
const NATIVE_SHELL_CHILD_CLASSES: &[&str] = &[
    "TrayNotifyWnd",
    "Windows.UI.Composition.DesktopWindowContentBridge",
    "Windows.UI.Input.InputSite.WindowClass",
    "Windows.UI.Core.CoreWindow",
    "Start",
    "TrayDummySearchControl",
    "ReBarWindow32",
    "MSTaskSwWClass",
    "MSTaskListWClass",
    "TrayShowDesktopButtonWClass",
    "Button",
];

/// 系统桌面与壳层顶层窗口类名（排除列表）
const NATIVE_TOPLEVEL_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "Windows.UI.Core.CoreWindow",
];

/// 状态条避让决策输出
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StripPlacement {
    /// 展示前 `items` 个数据源格，位于任务栏客户区相对坐标 `(x, w)`
    Show {
        items: usize,
        x: i32,
        w: i32,
        needs_z_top: bool,
    },
    /// 可用空间不足 1 格时临时隐藏，避免遮挡其他插件或任务栏图标
    Hide,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MoveDir {
    Left,
    Right,
}

pub struct LayoutQuery<'a> {
    pub shell: HWND,
    pub self_hwnd: HWND,
    pub shell_rect: RECT,
    pub bar_w: i32,
    pub bar_h: i32,
    pub scale: f32,
    pub tray_left_in_shell: i32,
    pub total_cells: usize,
    pub cell_w: i32,
    /// 每项独立测宽后的物理宽度；为空时回退到旧版统一 `cell_w`
    pub item_widths: &'a [i32],
    pub pad_x: i32,
    /// 额外固定宽度（DEV 构建下为紧凑 DEV 徽标宽度，正式版固定为 0）
    pub extra_width: i32,
    pub gap: i32,
    /// 相邻数据源格的水平间距（与避让呼吸间距 `gap` 独立）
    pub item_gap: i32,
    pub avoid_overlap: bool,
    pub bounds_mode: TaskbarBoundsMode,
    pub offset_x: i32,
    pub freeze_recovery: bool,
    pub config_changed: bool,
}

/// 任务栏状态条避让规划器（含节流扫描、双模式左界探测、迟滞与防互推状态机）
pub struct AvoidancePlanner {
    cached_obstacles: Vec<(i32, i32)>,
    last_scan_at: Option<Instant>,
    last_shell_hwnd: isize,
    uia_probe: UiaBoundsProbe,
    current_pos: Option<(i32, i32)>,
    recover_target: Option<(i32, Instant)>,
    last_move_dir: Option<(MoveDir, Instant)>,
    flip_timestamps: Vec<Instant>,
    backoff_until: Option<Instant>,
    needs_z_top: bool,
}

impl AvoidancePlanner {
    pub fn new() -> Self {
        Self {
            cached_obstacles: Vec::new(),
            last_scan_at: None,
            last_shell_hwnd: 0,
            uia_probe: UiaBoundsProbe::new(),
            current_pos: None,
            recover_target: None,
            last_move_dir: None,
            flip_timestamps: Vec::new(),
            backoff_until: None,
            needs_z_top: true,
        }
    }

    /// 标记需要重新置顶到 XAML 层上方（新建窗口或 Explorer 重启后）
    pub fn mark_needs_z_top(&mut self) {
        self.needs_z_top = true;
        self.last_scan_at = None;
        self.current_pos = None;
        self.recover_target = None;
    }

    /// 停用后台 UIA 探测并重置状态（任务栏状态条关闭时调用）
    pub fn set_disabled(&mut self) {
        self.uia_probe.update_mode(false, HWND::default());
        self.current_pos = None;
        self.recover_target = None;
        self.last_scan_at = None;
    }

    pub fn mark_z_top_applied(&mut self) {
        self.needs_z_top = false;
    }

    /// 刷新障碍物/Z-order/UIA 缓存并按与 plan 相同的规则计算当前右锚点与安全左边界
    fn refresh_layout_bounds(&mut self, q: &LayoutQuery<'_>) -> (i32, i32) {
        let now = Instant::now();
        let shell_raw = q.shell.0 as isize;
        if shell_raw != self.last_shell_hwnd {
            self.last_shell_hwnd = shell_raw;
            self.needs_z_top = true;
            self.last_scan_at = None;
            self.current_pos = None;
            self.recover_target = None;
        }

        if q.config_changed {
            self.recover_target = None;
            self.last_move_dir = None;
            self.flip_timestamps.clear();
            self.backoff_until = None;
            self.last_scan_at = None;
        }

        // 仅在启用状态条、开启避让且处于 Uia 模式时维持后台 UIA 采样
        let uia_active = q.avoid_overlap && q.bounds_mode == TaskbarBoundsMode::Uia;
        let uia_right_in_shell = self.uia_probe.update_mode(uia_active, q.shell);

        // 每 ~600ms 复核一次障碍物矩形与 Z-order（避让关闭时仅做低频 Z-order 校验）
        let scan_due = self
            .last_scan_at
            .is_none_or(|t| now.saturating_duration_since(t) >= SCAN_INTERVAL);
        if scan_due {
            self.last_scan_at = Some(now);
            if q.avoid_overlap {
                self.cached_obstacles =
                    scan_taskbar_obstacles(q.shell, q.self_hwnd, q.shell_rect, q.bar_w, q.bar_h);
            } else {
                self.cached_obstacles.clear();
            }
            if is_xaml_bridge_above_self(q.shell, q.self_hwnd) {
                self.needs_z_top = true;
            }
        }

        let min_pad = (12.0 * q.scale).round() as i32;
        let offset_px = (TaskbarConfig::clamp_offset_x(q.offset_x) as f32 * q.scale).round() as i32;
        let base_right =
            (q.tray_left_in_shell - q.gap + offset_px).clamp(min_pad + 1, q.bar_w - q.gap);

        let safe_left = if q.avoid_overlap {
            compute_safe_left_in_shell(
                q.shell,
                q.shell_rect,
                q.bar_w,
                q.scale,
                q.tray_left_in_shell,
                q.gap,
                min_pad,
                q.bounds_mode,
                uia_right_in_shell,
            )
        } else {
            min_pad
        };
        (base_right, safe_left)
    }

    /// 计算当前 [safe_left, base_right] 内扣除已合并障碍物及 gap 后的最大连续可用安全槽宽
    pub fn max_available_slot_width(&mut self, q: &LayoutQuery<'_>) -> i32 {
        let (base_right, safe_left) = self.refresh_layout_bounds(q);
        let obstacles = if q.avoid_overlap {
            self.cached_obstacles.as_slice()
        } else {
            &[]
        };
        compute_max_continuous_slot_width(obstacles, base_right, safe_left, q.gap)
    }

    /// 计算最终的避让布局与稳定性输出
    pub fn plan(&mut self, q: &LayoutQuery<'_>) -> StripPlacement {
        let now = Instant::now();
        let (base_right, safe_left) = self.refresh_layout_bounds(q);

        let raw_target = compute_raw_placement(
            q,
            base_right,
            safe_left,
            if q.avoid_overlap {
                &self.cached_obstacles
            } else {
                &[]
            },
        );

        let Some((items, target_x, target_w)) = raw_target else {
            self.current_pos = None;
            self.recover_target = None;
            return StripPlacement::Hide;
        };

        let (final_x, final_w) = self.stabilize_position(
            now,
            q.scale,
            q.freeze_recovery,
            q.config_changed,
            target_x,
            target_w,
        );
        self.current_pos = Some((final_x, final_w));

        StripPlacement::Show {
            items,
            x: final_x,
            w: final_w,
            needs_z_top: self.needs_z_top,
        }
    }

    /// 迟滞、死区、Hover 冻结与互推振荡退避
    fn stabilize_position(
        &mut self,
        now: Instant,
        scale: f32,
        freeze_recovery: bool,
        force_immediate: bool,
        target_x: i32,
        target_w: i32,
    ) -> (i32, i32) {
        let Some((cur_x, cur_w)) = self.current_pos else {
            self.recover_target = None;
            return (target_x, target_w);
        };

        if force_immediate || target_w != cur_w {
            self.recover_target = None;
            return (target_x, target_w);
        }

        let delta = target_x - cur_x;
        if delta == 0 {
            self.recover_target = None;
            return (cur_x, cur_w);
        }

        // 向左退让：跳过 1px 抖动后立即生效，避免遮挡右侧新出现的插件
        if delta < 0 {
            self.recover_target = None;
            if delta > -2 {
                return (cur_x, cur_w);
            }
            self.record_move(now, MoveDir::Left);
            return (target_x, target_w);
        }

        // 向右回收空间：受 Hover 冻结、退避锁定、死区阈值与稳定计时四重保护
        if freeze_recovery {
            self.recover_target = None;
            return (cur_x, cur_w);
        }

        if let Some(until) = self.backoff_until {
            if now < until {
                self.recover_target = None;
                return (cur_x, cur_w);
            }
            self.backoff_until = None;
        }

        let deadzone = (12.0 * scale).round() as i32;
        if delta < deadzone {
            self.recover_target = None;
            return (cur_x, cur_w);
        }

        let stable_since = match self.recover_target {
            Some((prev_x, since)) if (prev_x - target_x).abs() <= 4 => since,
            _ => {
                self.recover_target = Some((target_x, now));
                return (cur_x, cur_w);
            }
        };

        if now.saturating_duration_since(stable_since) >= RECOVER_STABLE_DURATION {
            self.recover_target = None;
            self.record_move(now, MoveDir::Right);
            (target_x, target_w)
        } else {
            (cur_x, cur_w)
        }
    }

    /// 记录移动方向翻转，若 5s 内出现 >= 2 次往返互推则锁定右移退让 12s
    fn record_move(&mut self, now: Instant, dir: MoveDir) {
        if let Some((prev_dir, prev_at)) = self.last_move_dir
            && prev_dir != dir
            && now.saturating_duration_since(prev_at) <= OSCILLATION_WINDOW
        {
            self.flip_timestamps.push(now);
            self.flip_timestamps
                .retain(|&t| now.saturating_duration_since(t) <= OSCILLATION_WINDOW);
            if self.flip_timestamps.len() >= 2 {
                self.backoff_until = Some(now + OSCILLATION_LOCK_DURATION);
                self.flip_timestamps.clear();
            }
        }
        self.last_move_dir = Some((dir, now));
    }
}

/// 计算 [safe_left, base_right] 内扣除障碍物及两侧 gap 后的最大连续可用槽宽
fn compute_max_continuous_slot_width(
    obstacles: &[(i32, i32)],
    base_right: i32,
    safe_left: i32,
    gap: i32,
) -> i32 {
    if base_right <= safe_left {
        return 0;
    }
    let merged = merge_obstacles(obstacles, base_right);
    let mut cursor = safe_left;
    let mut max_w = 0_i32;
    for (obs_left, obs_right) in merged {
        let free_right = (obs_left - gap).min(base_right);
        if free_right > cursor {
            max_w = max_w.max(free_right - cursor);
        }
        cursor = cursor.max(obs_right + gap);
        if cursor >= base_right {
            break;
        }
    }
    if base_right > cursor {
        max_w = max_w.max(base_right - cursor);
    }
    max_w.max(0)
}

fn strip_width_for_count(q: &LayoutQuery<'_>, count: usize) -> Option<i32> {
    if count == 0 {
        return None;
    }
    let item_w = if !q.item_widths.is_empty() {
        let widths = q.item_widths.get(..count)?;
        widths.iter().try_fold(0_i32, |acc, width| acc.checked_add(*width))?
    } else {
        (count as i32).checked_mul(q.cell_w)?
    };
    let gaps_w = q.item_gap.saturating_mul(count.saturating_sub(1) as i32);
    item_w
        .checked_add(gaps_w)?
        .checked_add(q.pad_x * 2 + q.extra_width)
}

/// 在给定锚点右边界、左安全边界与合并后的障碍物区间下，计算最佳完整项前缀与相对 X 坐标
fn compute_raw_placement(
    q: &LayoutQuery<'_>,
    base_right: i32,
    safe_left: i32,
    obstacles: &[(i32, i32)],
) -> Option<(usize, i32, i32)> {
    let merged = merge_obstacles(obstacles, base_right);
    let first_w = if q.item_widths.is_empty() {
        q.cell_w
    } else {
        q.item_widths.first().copied().unwrap_or(q.cell_w)
    };
    let max_strip_w = (q.bar_w / 3).max(first_w + q.pad_x * 2 + q.extra_width);

    for n in (1..=q.total_cells).rev() {
        let Some(strip_w) = strip_width_for_count(q, n) else {
            continue;
        };
        // 空间不足时裁掉完整尾项，不挤压或裁切半项
        if strip_w > max_strip_w {
            continue;
        }
        let mut cand_right = base_right;
        let mut cand_left = cand_right - strip_w;

        // 从右向左依次跳过与 [cand_left, cand_right] 冲突的障碍物区间
        for &(obs_left, obs_right) in merged.iter().rev() {
            if cand_left < obs_right + q.gap && cand_right > obs_left - q.gap {
                cand_right = obs_left - q.gap;
                cand_left = cand_right - strip_w;
            }
        }

        if cand_left >= safe_left && cand_right <= q.bar_w {
            return Some((n, cand_left, strip_w));
        }
    }

    None
}

/// 将位于基准右边界左侧的障碍物按左界排序并合并重叠区间
fn merge_obstacles(obstacles: &[(i32, i32)], base_right: i32) -> Vec<(i32, i32)> {
    let mut list: Vec<(i32, i32)> = obstacles
        .iter()
        .copied()
        .filter(|&(l, r)| r > l && l < base_right)
        .collect();
    if list.is_empty() {
        return list;
    }
    list.sort_unstable_by_key(|&(l, r)| (l, r));

    let mut merged: Vec<(i32, i32)> = Vec::with_capacity(list.len());
    for (l, r) in list {
        if let Some(last) = merged.last_mut()
            && l <= last.1
        {
            last.1 = last.1.max(r);
        } else {
            merged.push((l, r));
        }
    }
    merged
}

/// Windows 任务栏按钮在 100% 逻辑像素下的保守宽度估算
const TASKBAR_BUTTON_CONSERVATIVE_WIDTH: f32 = 42.0;
/// Lightweight 模式按最多 24 个任务栏应用按钮预留图标群宽度
const TASKBAR_CONSERVATIVE_MAX_BUTTONS: f32 = 24.0;
/// 左侧对齐时给起始按钮区预留的小幅边距（逻辑像素）
const TASKBAR_LEFT_START_MARGIN: f32 = 18.0;

fn lightweight_safe_left_fallback(
    bar_w: i32,
    scale: f32,
    taskbar_al: Option<u32>,
    rebar_right: Option<i32>,
    gap: i32,
    min_pad: i32,
    tray_left_in_shell: i32,
) -> i32 {
    let safe_scale = scale.max(0.5);
    let icon_group_w =
        (TASKBAR_BUTTON_CONSERVATIVE_WIDTH * TASKBAR_CONSERVATIVE_MAX_BUTTONS * safe_scale).round()
            as i32;
    let rebar_guard = rebar_right.map(|r| r + gap).unwrap_or(min_pad);
    match taskbar_al {
        // 居左模式：ReBarWindow32 在 Win11 XAML 任务栏下不覆盖完整应用图标群，
        // 需额外预留左起始区 + 保守图标组宽度，避免宽幅小说/状态条压住应用图标
        Some(0) => {
            let left_guard =
                (TASKBAR_LEFT_START_MARGIN * safe_scale).round() as i32 + icon_group_w;
            left_guard.max(rebar_guard).max(min_pad)
        }
        // 居中模式（或 Win11 缺省）：从屏幕中线向右预留半个保守图标组宽度与 gap，
        // 该值受系统托盘左界钳制，确保不与居中图标群重叠
        _ => {
            let center_guard = (bar_w / 2 + icon_group_w / 2 + gap)
                .min(tray_left_in_shell.max(min_pad));
            center_guard.max(rebar_guard).max(min_pad)
        }
    }
}

/// 双模式计算任务栏应用图标区安全左边界（相对 Shell_TrayWnd 左界）
#[allow(clippy::too_many_arguments)]
fn compute_safe_left_in_shell(
    shell: HWND,
    shell_rect: RECT,
    bar_w: i32,
    scale: f32,
    tray_left_in_shell: i32,
    gap: i32,
    min_pad: i32,
    mode: TaskbarBoundsMode,
    uia_right_in_shell: Option<i32>,
) -> i32 {
    if mode == TaskbarBoundsMode::Uia
        && let Some(right_in_shell) = uia_right_in_shell
    {
        return (right_in_shell + gap).max(min_pad);
    }

    // Lightweight 模式（及 UIA 尚未就绪或失败时的安全回退）
    let taskbar_al = read_taskbar_alignment();
    let rebar_right = query_rebar_right_in_shell(shell, shell_rect);
    lightweight_safe_left_fallback(
        bar_w,
        scale,
        taskbar_al,
        rebar_right,
        gap,
        min_pad,
        tray_left_in_shell,
    )
}

fn query_rebar_right_in_shell(shell: HWND, shell_rect: RECT) -> Option<i32> {
    unsafe {
        let rebar = FindWindowExW(Some(shell), None, w!("ReBarWindow32"), PCWSTR::null()).ok()?;
        if !IsWindowVisible(rebar).as_bool() {
            return None;
        }
        let mut r = RECT::default();
        GetWindowRect(rebar, &mut r).ok()?;
        if r.right <= r.left {
            return None;
        }
        Some((r.right - shell_rect.left).max(0))
    }
}

/// 读取 HKCU\...\Explorer\Advanced\TaskbarAl（0=居左，1=居中）
fn read_taskbar_alignment() -> Option<u32> {
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced"),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }
        let mut val: u32 = 0;
        let mut val_type = REG_DWORD;
        let mut size = size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("TaskbarAl"),
            None,
            Some(&mut val_type),
            Some((&mut val as *mut u32).cast::<u8>()),
            Some(&mut size),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok.then_some(val)
    }
}

/// 双通道扫描与主任务栏重叠的第三方状态条（返回相对 Shell_TrayWnd 左界的区间列表）
fn scan_taskbar_obstacles(
    shell: HWND,
    self_hwnd: HWND,
    shell_rect: RECT,
    bar_w: i32,
    bar_h: i32,
) -> Vec<(i32, i32)> {
    let mut obstacles = Vec::new();
    scan_shell_children(shell, self_hwnd, shell_rect, bar_w, &mut obstacles);
    scan_toplevel_overlays(shell_rect, bar_w, bar_h, &mut obstacles);
    obstacles
}

struct ChildScanCtx<'a> {
    shell: HWND,
    self_hwnd: HWND,
    shell_rect: RECT,
    max_w: i32,
    out: &'a mut Vec<(i32, i32)>,
}

/// 通道 A：扫描挂载在 Shell_TrayWnd 下的直接子窗口（如 ArgusTaskbarMonitor）
fn scan_shell_children(
    shell: HWND,
    self_hwnd: HWND,
    shell_rect: RECT,
    bar_w: i32,
    out: &mut Vec<(i32, i32)>,
) {
    let mut ctx = ChildScanCtx {
        shell,
        self_hwnd,
        shell_rect,
        max_w: ((bar_w as f32) * 0.6).round() as i32,
        out,
    };
    unsafe {
        let _ = EnumChildWindows(
            Some(shell),
            Some(enum_shell_child_proc),
            LPARAM((&mut ctx as *mut ChildScanCtx<'_>) as isize),
        );
    }
}

unsafe extern "system" fn enum_shell_child_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut ChildScanCtx<'_>) };
    if hwnd == ctx.self_hwnd {
        return BOOL(1);
    }

    let parent = unsafe { GetParent(hwnd).ok() };
    if parent != Some(ctx.shell) {
        return BOOL(1);
    }

    if !unsafe { IsWindowVisible(hwnd).as_bool() } {
        return BOOL(1);
    }

    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r).is_err() } {
        return BOOL(1);
    }

    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 12 || h < 12 || w >= ctx.max_w {
        return BOOL(1);
    }

    if rect_overlap_y(r, ctx.shell_rect) < 12 {
        return BOOL(1);
    }

    let cls = window_class_name(hwnd);
    if NATIVE_SHELL_CHILD_CLASSES.iter().any(|&c| c == cls) {
        return BOOL(1);
    }

    ctx.out
        .push((r.left - ctx.shell_rect.left, r.right - ctx.shell_rect.left));
    BOOL(1)
}

struct TopLevelScanCtx<'a> {
    current_pid: u32,
    shell_rect: RECT,
    max_w: i32,
    max_h: i32,
    out: &'a mut Vec<(i32, i32)>,
}

/// 通道 B：扫描独立悬浮在任务栏带上的第三方顶层窗口
fn scan_toplevel_overlays(
    shell_rect: RECT,
    bar_w: i32,
    bar_h: i32,
    out: &mut Vec<(i32, i32)>,
) {
    let mut ctx = TopLevelScanCtx {
        current_pid: std::process::id(),
        shell_rect,
        max_w: ((bar_w as f32) * 0.45).round() as i32,
        max_h: bar_h + 16,
        out,
    };
    unsafe {
        let _ = EnumWindows(
            Some(enum_toplevel_proc),
            LPARAM((&mut ctx as *mut TopLevelScanCtx<'_>) as isize),
        );
    }
}

unsafe extern "system" fn enum_toplevel_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam.0 as *mut TopLevelScanCtx<'_>) };

    if !unsafe { IsWindowVisible(hwnd).as_bool() } || unsafe { IsIconic(hwnd).as_bool() } {
        return BOOL(1);
    }

    let mut pid: u32 = 0;
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    if pid == ctx.current_pid {
        return BOOL(1);
    }

    let mut cloaked: u32 = 0;
    let cloak_ok = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast(),
            size_of::<u32>() as u32,
        )
        .is_ok()
    };
    if cloak_ok && cloaked != 0 {
        return BOOL(1);
    }

    let cls = window_class_name(hwnd);
    if NATIVE_TOPLEVEL_CLASSES.iter().any(|&c| c == cls) {
        return BOOL(1);
    }

    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) as u32 };
    let exstyle = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 };
    let has_full_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
    let is_floating_tool = (exstyle & (WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0)) != 0;
    if has_full_caption && !is_floating_tool {
        return BOOL(1);
    }

    // 优先使用 DWM 实际视觉边界，彻底排除最大化窗口 8px 隐形阴影外扩框擦边
    let mut r = RECT::default();
    let got_dwm = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&mut r as *mut RECT).cast(),
            size_of::<RECT>() as u32,
        )
        .is_ok()
    };
    if !got_dwm && unsafe { GetWindowRect(hwnd, &mut r).is_err() } {
        return BOOL(1);
    }

    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w < 16 || w > ctx.max_w || h < 12 || h > ctx.max_h {
        return BOOL(1);
    }

    if r.right <= ctx.shell_rect.left || r.left >= ctx.shell_rect.right {
        return BOOL(1);
    }

    // 垂直需覆盖至少半个窗口高度（排除位于任务栏上方的输入法浮窗等）
    if rect_overlap_y(r, ctx.shell_rect) < (h / 2).max(1) {
        return BOOL(1);
    }

    ctx.out
        .push((r.left - ctx.shell_rect.left, r.right - ctx.shell_rect.left));
    BOOL(1)
}

/// 检查 Win11 XAML 宿主层是否处于自身上方，避免日常无意义强抢 HWND_TOP
fn is_xaml_bridge_above_self(shell: HWND, self_hwnd: HWND) -> bool {
    let mut cur = unsafe { GetWindow(shell, GW_CHILD).ok() };
    while let Some(h) = cur {
        if h == self_hwnd {
            return false;
        }
        if window_class_name(h) == "Windows.UI.Composition.DesktopWindowContentBridge" {
            return true;
        }
        cur = unsafe { GetWindow(h, GW_HWNDNEXT).ok() };
    }
    false
}

fn rect_overlap_y(a: RECT, b: RECT) -> i32 {
    (a.bottom.min(b.bottom) - a.top.max(b.top)).max(0)
}

fn window_class_name(hwnd: HWND) -> String {
    let mut buf = [0_u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

/// 后台异步 UI Automation 探测控制器（避免 COM 调用阻塞任务栏主消息循环）
struct UiaSharedState {
    active: AtomicBool,
    quit: AtomicBool,
    shell_hwnd: AtomicIsize,
    cached_right_in_shell: AtomicI32,
    wake_lock: Mutex<()>,
    cvar: Condvar,
}

struct UiaBoundsProbe {
    shared: Arc<UiaSharedState>,
    spawned: bool,
}

impl UiaBoundsProbe {
    fn new() -> Self {
        Self {
            shared: Arc::new(UiaSharedState {
                active: AtomicBool::new(false),
                quit: AtomicBool::new(false),
                shell_hwnd: AtomicIsize::new(0),
                cached_right_in_shell: AtomicI32::new(-1),
                wake_lock: Mutex::new(()),
                cvar: Condvar::new(),
            }),
            spawned: false,
        }
    }

    fn update_mode(&mut self, active: bool, shell: HWND) -> Option<i32> {
        if !active {
            let was_active = self.shared.active.swap(false, Ordering::AcqRel);
            self.shared.cached_right_in_shell.store(-1, Ordering::Release);
            if was_active {
                self.shared.cvar.notify_all();
            }
            return None;
        }

        let shell_raw = shell.0 as isize;
        let prev_shell = self.shared.shell_hwnd.swap(shell_raw, Ordering::AcqRel);
        let shell_changed = prev_shell != shell_raw;
        if shell_changed {
            self.shared.cached_right_in_shell.store(-1, Ordering::Release);
        }

        if !self.spawned {
            self.spawned = true;
            let shared = Arc::clone(&self.shared);
            let _ = std::thread::Builder::new()
                .name("peek-panel-taskbar-uia".to_string())
                .spawn(move || run_uia_probe_loop(shared));
        }

        let was_active = self.shared.active.swap(true, Ordering::AcqRel);
        if !was_active || shell_changed {
            self.shared.cvar.notify_all();
        }

        let cached = self.shared.cached_right_in_shell.load(Ordering::Acquire);
        (cached >= 0).then_some(cached)
    }
}

impl Drop for UiaBoundsProbe {
    fn drop(&mut self) {
        self.shared.quit.store(true, Ordering::Release);
        self.shared.active.store(false, Ordering::Release);
        self.shared.cvar.notify_all();
    }
}

fn run_uia_probe_loop(shared: Arc<UiaSharedState>) {
    let coinit_hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let mut automation: Option<IUIAutomation> = None;

    while !shared.quit.load(Ordering::Acquire) {
        if !shared.active.load(Ordering::Acquire) {
            if let Ok(guard) = shared.wake_lock.lock() {
                drop(shared.cvar.wait_while(guard, |_| {
                    !shared.quit.load(Ordering::Acquire) && !shared.active.load(Ordering::Acquire)
                }));
            }
            continue;
        }

        if automation.is_none() {
            automation = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
        }

        let sampled = automation
            .as_ref()
            .and_then(|uia| query_uia_icon_right_in_shell(uia, &shared))
            .unwrap_or(-1);
        shared
            .cached_right_in_shell
            .store(sampled, Ordering::Release);

        if let Ok(guard) = shared.wake_lock.lock() {
            drop(shared.cvar.wait_timeout(guard, UIA_REFRESH_INTERVAL));
        }
    }

    drop(automation);
    if coinit_hr.is_ok() {
        unsafe {
            CoUninitialize();
        }
    }
}

/// 通过 IUIAutomation 查询 Win11 TaskbarFrame 内应用按钮区（排除系统托盘）的最右边界
fn query_uia_icon_right_in_shell(
    automation: &IUIAutomation,
    shared: &UiaSharedState,
) -> Option<i32> {
    let shell_raw = shared.shell_hwnd.load(Ordering::Acquire);
    let shell = if shell_raw != 0 {
        HWND(shell_raw as *mut core::ffi::c_void)
    } else {
        unsafe { FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()? }
    };

    let mut shell_rect = RECT::default();
    unsafe {
        GetWindowRect(shell, &mut shell_rect).ok()?;
    }

    let tray_left_screen = unsafe {
        FindWindowExW(Some(shell), None, w!("TrayNotifyWnd"), PCWSTR::null())
            .ok()
            .and_then(|tray| {
                let mut tr = RECT::default();
                GetWindowRect(tray, &mut tr).ok().map(|_| tr.left)
            })
            .unwrap_or(shell_rect.right)
    };

    let shell_elem = unsafe { automation.ElementFromHandle(shell).ok()? };
    let true_cond = unsafe { automation.CreateTrueCondition().ok()? };
    let frame = find_taskbar_frame(&shell_elem, &true_cond, 0)?;
    let children = unsafe { frame.FindAll(TreeScope_Children, &true_cond).ok()? };
    let len = unsafe { children.Length().ok()? };

    let mut max_right: Option<i32> = None;
    for i in 0..len {
        let Ok(item) = (unsafe { children.GetElement(i) }) else {
            continue;
        };
        let cls = unsafe { item.CurrentClassName() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let auto_id = unsafe { item.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();

        if cls.starts_with("SystemTray.")
            || auto_id == "SystemTrayIcon"
            || auto_id == "NotifyItemIcon"
        {
            continue;
        }

        let Ok(r) = (unsafe { item.CurrentBoundingRectangle() }) else {
            continue;
        };
        if r.right <= r.left || r.bottom <= r.top {
            continue;
        }
        if r.left >= tray_left_screen || r.right <= shell_rect.left {
            continue;
        }

        let clamped_right = r.right.min(tray_left_screen);
        max_right = Some(max_right.map_or(clamped_right, |m| m.max(clamped_right)));
    }

    max_right.map(|r| (r - shell_rect.left).max(0))
}

/// 浅层遍历查找 Win11 TaskbarFrame 容器，避免深层扫描所有按钮子树
fn find_taskbar_frame(
    root: &IUIAutomationElement,
    true_cond: &IUIAutomationCondition,
    depth: u8,
) -> Option<IUIAutomationElement> {
    if depth > 3 {
        return None;
    }
    let children = unsafe { root.FindAll(TreeScope_Children, true_cond).ok()? };
    let len = unsafe { children.Length().ok()? };

    let mut candidates = Vec::new();
    for i in 0..len {
        let Ok(child) = (unsafe { children.GetElement(i) }) else {
            continue;
        };
        let auto_id = unsafe { child.CurrentAutomationId() }
            .map(|b| b.to_string())
            .unwrap_or_default();
        let cls = unsafe { child.CurrentClassName() }
            .map(|b| b.to_string())
            .unwrap_or_default();

        if auto_id == "TaskbarFrame" || cls == "Taskbar.TaskbarFrameAutomationPeer" {
            return Some(child);
        }

        if cls == "Windows.UI.Input.InputSite.WindowClass"
            || cls == "Windows.UI.Composition.DesktopWindowContentBridge"
        {
            candidates.push(child);
        }
    }

    for next in candidates {
        if let Some(found) = find_taskbar_frame(&next, true_cond, depth + 1) {
            return Some(found);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{HWND, RECT};

    fn query(extra_width: i32) -> LayoutQuery<'static> {
        LayoutQuery {
            shell: HWND::default(),
            self_hwnd: HWND::default(),
            shell_rect: RECT::default(),
            bar_w: 1200,
            bar_h: 48,
            scale: 1.0,
            tray_left_in_shell: 1000,
            total_cells: 3,
            cell_w: 42,
            item_widths: &[],
            pad_x: 6,
            extra_width,
            gap: 8,
            item_gap: 0,
            avoid_overlap: true,
            bounds_mode: TaskbarBoundsMode::Lightweight,
            offset_x: 0,
            freeze_recovery: false,
            config_changed: false,
        }
    }

    #[test]
    fn compute_raw_placement_includes_extra_dev_badge_width() {
        let release = compute_raw_placement(&query(0), 800, 0, &[]).unwrap();
        assert_eq!(release, (3, 800 - (3 * 42 + 12), 3 * 42 + 12));

        let dev = compute_raw_placement(&query(28), 800, 0, &[]).unwrap();
        assert_eq!(dev.0, 3);
        assert_eq!(dev.2, 3 * 42 + 12 + 28);
        assert_eq!(dev.1, 800 - (3 * 42 + 12 + 28));
    }

    #[test]
    fn compute_raw_placement_avoids_obstacle_with_extra_width() {
        let obstacles = [(600, 700)];
        let (items, x, w) = compute_raw_placement(&query(28), 800, 0, &obstacles).unwrap();
        assert_eq!(items, 3);
        assert_eq!(w, 3 * 42 + 12 + 28);
        // 与障碍物 [600,700] 保留 gap=8 后贴靠左侧
        assert_eq!(x + w, 600 - 8);
    }

    #[test]
    fn compute_raw_placement_clips_whole_items_to_max_width_with_extra_width() {
        let mut q = query(28);
        q.bar_w = 500;
        q.total_cells = 5;
        q.tray_left_in_shell = 480;
        q.cell_w = 80;
        // max_strip_w = max(500/3=166, 80+12+28=120) = 166，仅容纳 1 个完整项（120px）
        let (items, x, w) = compute_raw_placement(&q, 480, 0, &[]).unwrap();
        assert_eq!(items, 1);
        assert_eq!(w, 120);
        assert_eq!(x, 480 - 120);
    }

    #[test]
    fn max_continuous_slot_width_accounts_for_merged_obstacles_and_gap() {
        // 无遮挡时等于 [safe_left, base_right] 全宽
        assert_eq!(compute_max_continuous_slot_width(&[], 1000, 200, 8), 800);
        // 中间障碍物把可用区分成左右两段，取较大连续段（左段 200..592=392，右段 708..1000=292）
        assert_eq!(
            compute_max_continuous_slot_width(&[(600, 700)], 1000, 200, 8),
            392
        );
        // 多个邻近障碍物合并后，只计算合并区间之外的最大连续段
        let merged = compute_max_continuous_slot_width(
            &[(500, 600), (590, 650)],
            1000,
            200,
            8,
        );
        assert_eq!(merged, 1000 - 650 - 8);
        // base_right 被障碍物跨住时不能把右侧不可用区域计入
        assert_eq!(
            compute_max_continuous_slot_width(&[(900, 1100)], 1000, 200, 8),
            692
        );
        assert_eq!(compute_max_continuous_slot_width(&[], 200, 200, 8), 0);
    }

    #[test]
    fn lightweight_safe_left_covers_conservative_icon_group_in_both_alignments() {
        // 居左：2560 屏、24 个图标约 960px，保守左界需越过图标右缘并保留起始边距
        let left = lightweight_safe_left_fallback(2560, 1.0, Some(0), Some(355), 8, 12, 1759);
        assert!(left >= 976 + 8, "left={left}");
        // 兼容旧 ReBar 更大右界的情况
        let left_rebar =
            lightweight_safe_left_fallback(2560, 1.0, Some(0), Some(1500), 8, 12, 1759);
        assert_eq!(left_rebar, 1508);
        // 居中：1920 屏保守图标群右缘需明显大于旧版 bar_w/2 + 48
        let centered = lightweight_safe_left_fallback(1920, 1.0, Some(1), Some(355), 8, 12, 1800);
        assert!(centered > 960 + 48, "centered={centered}");
        assert!(centered >= 960 + 480 + 8, "centered={centered}");
        // 居中且托盘过近时钳制到托盘左界，避免越过安全区
        let clamped = lightweight_safe_left_fallback(2560, 1.0, Some(1), None, 8, 12, 1759);
        assert_eq!(clamped, 1759);
    }
}
