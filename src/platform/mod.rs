use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use tokio::sync::Notify;

use crate::core::alerts::AlertConfig;
use crate::core::config::{
    AnimationStyle, AppConfig, AppLanguage, AppTheme, BossKeyConfig, DragModifier, ProviderConfig,
    TaskbarConfig,
};
#[cfg(target_os = "windows")]
use crate::core::config::{
    TaskbarBoundsMode, TaskbarStockStyle, TaskbarTextSize, TaskbarTokenStyle,
};
use crate::core::custom::CustomConfig;
use crate::core::model::{
    BoardDisplayState, DockEdge, PrimaryMetricMode, ProviderStatus, QuotaSnapshot,
};
use crate::core::novel::NovelConfig;
use crate::core::scheduler::ContentLayoutInfo;

#[cfg(target_os = "windows")]
pub mod windows;

#[cfg(target_os = "macos")]
pub mod macos;

/// 主展板展开态 GPUI 实测的逻辑高度（逻辑像素）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BoardMeasuredHeights {
    pub expanded: Option<i32>,
}

/// 窗口内逻辑像素矩形（用于记录标题栏设置按钮等交互热区）
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LogicalRect {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// 绑定布局指纹的 GPUI 实测逻辑高度缓存（避免数值刷新引起无意义的高度回退与抖动）
#[derive(Clone, Copy, Debug, Default)]
struct MeasuredHeightsCache {
    expanded: Option<(u64, i32)>,
    tray_card: Option<(u64, i32)>,
}

/// 四源全关闭/无展示项时主展板与悬停卡片的空态内容高度（逻辑像素）
pub const EMPTY_CONTENT_HEIGHT: i32 = 96;

/// 计算数据源快照的结构指纹（仅与卡片数量、窗口行数、状态徽标与时间戳有无相关）
pub fn snapshots_layout_signature(snapshots: &[QuotaSnapshot]) -> u64 {
    let mut hasher = DefaultHasher::new();
    snapshots.len().hash(&mut hasher);
    let mut has_timestamp = false;
    for snap in snapshots {
        snap.provider_id.hash(&mut hasher);
        let rows = if snap.windows.is_empty() {
            usize::from(snap.primary.is_some() || matches!(snap.status, ProviderStatus::Ok))
        } else {
            snap.windows.len()
        };
        rows.hash(&mut hasher);
        let status_kind: u8 = match &snap.status {
            ProviderStatus::Ok => 0,
            ProviderStatus::AuthMissing => 1,
            ProviderStatus::RateLimited => 2,
            ProviderStatus::Error(_) => 3,
        };
        status_kind.hash(&mut hasher);
        if snap.updated_at > 0 {
            has_timestamp = true;
        }
    }
    has_timestamp.hash(&mut hasher);
    hasher.finish()
}

/// 四数据源内容布局指纹（空态切换、小说字数、自定义源行数等变化时使旧实测高度失效）
pub fn content_layout_signature(info: &ContentLayoutInfo) -> u64 {
    let mut hasher = DefaultHasher::new();
    info.tokens_rows.hash(&mut hasher);
    info.market_rows.hash(&mut hasher);
    info.novel_chars.hash(&mut hasher);
    info.custom_rows.hash(&mut hasher);
    info.custom_chars.hash(&mut hasher);
    info.work_panel.hash(&mut hasher);
    info.work_earned.hash(&mut hasher);
    info.work_taskbar.hash(&mut hasher);
    info.is_empty().hash(&mut hasher);
    (info.latest_updated_at > 0).hash(&mut hasher);
    hasher.finish()
}

/// 计算主展板布局指纹（结合全部四数据源内容结构与主展板外观选项）
pub fn board_layout_signature_with_content(
    snapshots: &[QuotaSnapshot],
    info: &ContentLayoutInfo,
    show_header: bool,
    text_only: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    snapshots_layout_signature(snapshots).hash(&mut hasher);
    content_layout_signature(info).hash(&mut hasher);
    show_header.hash(&mut hasher);
    text_only.hash(&mut hasher);
    hasher.finish()
}

/// 兼容旧入口的主展板布局指纹（仅含 Token 快照与外观选项）
#[allow(dead_code)]
pub fn board_layout_signature(
    snapshots: &[QuotaSnapshot],
    show_header: bool,
    text_only: bool,
) -> u64 {
    let mut info = ContentLayoutInfo::default();
    info.tokens_rows = snapshots.len();
    board_layout_signature_with_content(snapshots, &info, show_header, text_only)
}

/// 悬停卡片与 **全部四数据源** 内容布局指纹（供实测高度缓存校验）
pub fn tray_layout_signature_with_content(
    snapshots: &[QuotaSnapshot],
    info: &ContentLayoutInfo,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    snapshots_layout_signature(snapshots).hash(&mut hasher);
    content_layout_signature(info).hash(&mut hasher);
    hasher.finish()
}

/// 兼容旧入口的悬停卡片布局指纹
#[allow(dead_code)]
pub fn tray_layout_signature(snapshots: &[QuotaSnapshot]) -> u64 {
    let mut info = ContentLayoutInfo::default();
    info.tokens_rows = snapshots.len();
    tray_layout_signature_with_content(snapshots, &info)
}

fn fallback_content_info(cfg: &AppConfig, snapshots: &[QuotaSnapshot]) -> ContentLayoutInfo {
    ContentLayoutInfo {
        tokens_rows: if cfg.tokens.enabled { snapshots.len() } else { 0 },
        market_rows: if cfg.market.enabled { cfg.market.watchlist.len() } else { 0 },
        novel_chars: 0,
        custom_rows: if cfg.custom.enabled {
            cfg.custom.sources.iter().filter(|s| s.enabled).count()
        } else {
            0
        },
        custom_chars: 0,
        work_panel: cfg.work.show_in_panel,
        work_earned: cfg.work.earned_visible_on_panel(),
        work_taskbar: false,
        latest_updated_at: snapshots.iter().map(|s| s.updated_at).max().unwrap_or(0),
    }
}

fn estimate_novel_height(cfg: &AppConfig, chars: usize, text_only: bool) -> i32 {
    let width = (cfg.overlay.expanded_width.max(120) - 28) as f32;
    let per_line = ((width / 12.5).floor() as usize).max(4);
    let lines = chars.div_ceil(per_line).max(1) as i32;
    if text_only {
        10 + lines * 18
    } else {
        24 + lines * 18 + 8
    }
}

/// 根据当前四数据源内容动态估算主展板展开态逻辑高度（首帧与未实测时回退）
pub fn estimate_board_logical_height_with_content(
    cfg: &AppConfig,
    snapshots: Option<&[QuotaSnapshot]>,
    info: &ContentLayoutInfo,
) -> i32 {
    estimate_expanded_logical_height(
        cfg,
        snapshots,
        info,
        cfg.overlay.show_header,
        cfg.overlay.text_only,
        true,
    )
}

/// 根据当前数据源快照动态估算主展板展开态逻辑高度（兼容旧入口）
pub fn estimate_board_logical_height(
    cfg: &AppConfig,
    snapshots: Option<&[QuotaSnapshot]>,
) -> i32 {
    let Some(list) = snapshots else {
        return cfg.overlay.expanded_height;
    };
    let info = fallback_content_info(cfg, list);
    estimate_expanded_logical_height(
        cfg,
        snapshots,
        &info,
        cfg.overlay.show_header,
        cfg.overlay.text_only,
        true,
    )
}

fn estimate_expanded_logical_height(
    cfg: &AppConfig,
    snapshots: Option<&[QuotaSnapshot]>,
    info: &ContentLayoutInfo,
    show_header: bool,
    text_only: bool,
    include_work: bool,
) -> i32 {
    let header_h = if show_header { 24 } else { 0 };
    let Some(list) = snapshots else {
        return cfg.overlay.expanded_height;
    };
    let has_work = include_work && (info.work_panel || info.work_earned);
    if info.is_empty() && !has_work {
        // 空态：内边距 + 居中「暂无内容」占位高度 + 外层边框
        let padding = if text_only { 16 } else { 20 };
        return (header_h + padding + EMPTY_CONTENT_HEIGHT + 2).max(96);
    }

    let market_h = info.market_rows as i32
        * if text_only {
            26
        } else if cfg.market.show_chart {
            100
        } else {
            44
        };
    let novel_h = if info.novel_chars > 0 {
        estimate_novel_height(cfg, info.novel_chars, text_only)
    } else {
        0
    };
    let custom_h = if info.custom_rows > 0 {
        info.custom_rows as i32 * if text_only { 24 } else { 54 }
    } else {
        0
    };
    let work_h = if has_work {
        if info.work_panel {
            if text_only {
                18 + if info.work_earned { 18 } else { 0 }
            } else {
                44 + if info.work_earned { 20 } else { 0 }
            }
        } else if text_only {
            18
        } else {
            30
        }
    } else {
        0
    };

    let token_h = if info.tokens_rows == 0 {
        0
    } else if text_only {
        // 纯文字展开态：无子卡片边框/内边距、无进度条
        let mut h = 18_i32 + header_h;
        for snap in list {
            let rows = if snap.windows.is_empty() {
                i32::from(snap.primary.is_some() || matches!(snap.status, ProviderStatus::Ok))
            } else {
                snap.windows.len() as i32
            };
            h += 24 + rows * 20 + 6;
        }
        h
    } else {
        // 外层边框 2 + 上下 padding 20 + 可选顶栏；每张卡片约 38 + 行高 31 * rows + 卡片间距 8
        let mut h = 16_i32 + header_h;
        for snap in list {
            let rows = if snap.windows.is_empty() {
                i32::from(snap.primary.is_some() || matches!(snap.status, ProviderStatus::Ok))
            } else {
                snap.windows.len() as i32
            };
            h += 38 + rows * 31 + 8;
        }
        h
    };
    let mut base = if token_h > 0 {
        token_h
    } else {
        header_h + if text_only { 12 } else { 16 }
    };
    base += market_h + novel_h + custom_h + work_h;
    if !text_only && token_h > 0 {
        let min_h = if show_header {
            cfg.overlay.expanded_height.min(220)
        } else {
            120
        };
        base = base.max(min_h);
    }
    // 存在有效更新时间时统一追加底部时间戳行高度（普通模式 +24，纯文字模式 +20）
    let has_timestamp = info.latest_updated_at > 0
        || list.iter().any(|s| s.updated_at > 0);
    if has_timestamp {
        base + if text_only { 20 } else { 24 }
    } else {
        base
    }
}

/// 估算托盘 / 任务栏悬停卡片逻辑高度（含四数据源内容）
pub fn estimate_tray_card_logical_height_with_content(
    cfg: &AppConfig,
    snapshots: Option<&[QuotaSnapshot]>,
    info: &ContentLayoutInfo,
) -> i32 {
    estimate_expanded_logical_height(cfg, snapshots, info, true, false, false)
}

/// 根据当前数据源快照估算托盘 / 任务栏悬停卡片逻辑高度（兼容旧入口）
#[allow(dead_code)]
pub fn estimate_tray_card_logical_height(
    cfg: &AppConfig,
    snapshots: Option<&[QuotaSnapshot]>,
) -> i32 {
    let Some(list) = snapshots else {
        return cfg.overlay.expanded_height;
    };
    let info = fallback_content_info(cfg, list);
    estimate_expanded_logical_height(cfg, snapshots, &info, true, false, false)
}

/// 主展板固定透明画布内的对齐方式与目标逻辑尺寸
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BoardLayoutMetrics {
    /// 是否在透明画布内靠右对齐
    pub align_right: bool,
    /// 是否在透明画布内靠底对齐
    pub align_bottom: bool,
    /// 当前目标展示态的面板逻辑尺寸
    pub target_width: f32,
    pub target_height: f32,
    /// 展开态逻辑尺寸（用于定宽内容排版，防止动画中反复折行）
    pub expanded_width: f32,
    pub expanded_height: f32,
}

impl BoardLayoutMetrics {
    pub fn from_config(cfg: &AppConfig, edge: DockEdge, state: BoardDisplayState) -> Self {
        let expanded_w = cfg.overlay.expanded_width.max(120) as f32;
        let expanded_h = cfg.overlay.expanded_height.max(96) as f32;
        let strip = cfg.dock.peek_strip_px.max(5) as f32;

        let (target_width, target_height) = match state {
            BoardDisplayState::DockedEdge => match edge {
                DockEdge::Left | DockEdge::Right => (strip, expanded_h),
                DockEdge::Top => (expanded_w, strip),
                DockEdge::None => (expanded_w, expanded_h),
            },
            BoardDisplayState::Expanded => (expanded_w, expanded_h),
        };

        Self {
            align_right: edge == DockEdge::Right,
            align_bottom: false,
            target_width,
            target_height,
            expanded_width: expanded_w,
            expanded_height: expanded_h,
        }
    }
}

/// 全局快捷键注册状态（仅 Windows 实际写入，冲突时供设置页展示警告）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HotkeyStatus {
    pub registered: bool,
    pub warnings: Vec<String>,
    /// 一键隐匿（老板键）注册冲突警告
    pub boss_warnings: Vec<String>,
}

/// 主展板与托盘卡片之间的共享交互状态（跨 Win32 观察线程与 GPUI 渲染线程）
pub struct UiRuntimeState {
    /// 展板当前显示形态（边条 / 展开）
    display_state: Mutex<BoardDisplayState>,
    /// 当前是否处于按住修饰键解锁拖拽态
    drag_unlocked: AtomicBool,
    /// 光标当前是否悬停在主展板可见面板内（用于拖动提示显隐）
    board_hovered: AtomicBool,
    /// 是否显示桌面悬浮展板总开关
    overlay_enabled: AtomicBool,
    /// 一键隐匿（老板键）运行时状态：仅隐藏展示，不修改任何持久化配置
    all_hidden: AtomicBool,
    /// 是否启用靠边自动隐藏（总开关，与当前停靠边正交）
    dock_enabled: AtomicBool,
    /// 当前贴边方向
    dock_edge: Mutex<DockEdge>,
    /// 当前是否启用点击穿透
    click_through: AtomicBool,
    /// 当前整体透明度（50..=255）
    opacity_u8: AtomicU8,
    /// 当前背景透明度（0..=255）
    background_opacity_u8: AtomicU8,
    /// 是否显示主展板顶部标题栏
    show_header: AtomicBool,
    /// 是否开启纯文字模式
    text_only: AtomicBool,
    /// Token 顶层数据源总开关（仅保留运行时缓存，持久化写入配置）
    tokens_enabled: AtomicBool,
    /// 全局快捷键注册状态
    hotkey_status: Mutex<HotkeyStatus>,
    /// 运行时缓存的系统应用主题是否为浅色（不落盘）
    system_light_theme: AtomicBool,
    /// 界面语言偏好（0=Auto, 1=ZhCn, 2=En）
    app_language: AtomicU8,
    /// 应用主题偏好（0=Auto, 1=Light, 2=Dark）
    app_theme: AtomicU8,
    /// 托盘悬停卡片是否可见
    tray_card_visible: AtomicBool,
    /// 请求立即收起托盘/任务栏悬停卡片（一次性消费）
    tray_card_hide_requested: AtomicBool,
    /// 任务栏内联状态条开关
    #[cfg(any(target_os = "windows", test))]
    taskbar_enabled: AtomicBool,
    /// 任务栏状态条是否自动避让其他任务栏插件
    #[cfg(target_os = "windows")]
    taskbar_avoid_overlap: AtomicBool,
    /// 任务栏应用图标区左边界探测模式（0=Lightweight, 1=Uia）
    #[cfg(target_os = "windows")]
    taskbar_bounds_mode: AtomicU8,
    /// 任务栏状态条手动水平偏移（逻辑像素）
    taskbar_offset_x: AtomicI32,
    /// 展开/收起动画效果（0=Smooth, 1=Snappy, 2=None，无锁读取供高刷渲染）
    animation_style: AtomicU8,
    /// 全局默认展示指标模式（0=Highest, 1=FiveHour，无锁读取供全端同步）
    primary_metric: AtomicU8,
    /// 状态版本号（每次变更自增，供 GPUI 轻量刷新）
    ui_version: AtomicU64,
    /// 跨线程即时唤醒通知（替代固定长轮询，避免状态与动画脱节）
    ui_notify: Arc<Notify>,
    /// 主展板在固定透明画布内的对齐与目标逻辑尺寸
    board_layout: Mutex<BoardLayoutMetrics>,
    /// GPUI 实测的内容逻辑高度缓存（按布局指纹校验）
    measured_heights: Mutex<MeasuredHeightsCache>,
    /// 主展板标题栏「设置」按钮热区（窗口内逻辑像素；关闭标题栏或贴边收起态时无效）
    settings_button_rect: Mutex<Option<LogicalRect>>,
    /// 穿透时由平台只读采集鼠标位置，坐标相对展板画布。
    chart_cursor: Mutex<Option<(i32, i32)>>,
    /// 最近一次主展板快照结构指纹（供无 SnapshotStore 引用的拖拽收敛读取匹配的实测高度）
    last_board_layout_sig: AtomicU64,
    /// 打开或激活设置主窗口的请求标记
    settings_open_requested: AtomicBool,
    /// 打开设置窗口时是否直接定位到「关于与更新」
    settings_about_requested: AtomicBool,
    /// 应用退出请求标记
    quit_requested: AtomicBool,
    /// 实时配置副本
    config: Mutex<AppConfig>,
}

impl UiRuntimeState {
    pub fn new(config: AppConfig) -> Arc<Self> {
        let dock_enabled = config.dock.enabled;
        let initial_edge = if dock_enabled {
            config.dock.edge
        } else {
            DockEdge::None
        };
        let overlay_enabled = config.overlay.enabled;
        let initial_display = if initial_edge != DockEdge::None {
            BoardDisplayState::DockedEdge
        } else {
            BoardDisplayState::Expanded
        };
        let opacity = (config.overlay.opacity.clamp(0.2, 1.0) * 255.0).round() as u8;
        let bg_opacity = (config.overlay.background_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        let show_header = config.overlay.show_header;
        let text_only = config.overlay.text_only;
        let tokens_enabled = config.tokens.enabled;
        let app_language_raw = app_language_to_u8(config.language);
        let app_theme_raw = app_theme_to_u8(config.theme);
        let system_light = is_system_light_theme();
        let click_through = config.overlay.click_through;
        #[cfg(any(target_os = "windows", test))]
        let taskbar_enabled = config.taskbar.enabled;
        #[cfg(target_os = "windows")]
        let taskbar_avoid_overlap = config.taskbar.avoid_overlap;
        #[cfg(target_os = "windows")]
        let taskbar_bounds_mode_raw = taskbar_bounds_mode_to_u8(config.taskbar.bounds_mode);
        let taskbar_offset_x = TaskbarConfig::clamp_offset_x(config.taskbar.offset_x);
        let anim_style_raw = animation_style_to_u8(config.hover.animation_style);
        let primary_metric_raw = primary_metric_to_u8(config.overlay.primary_metric);
        let initial_layout = BoardLayoutMetrics::from_config(&config, initial_edge, initial_display);

        Arc::new(Self {
            display_state: Mutex::new(initial_display),
            drag_unlocked: AtomicBool::new(false),
            board_hovered: AtomicBool::new(false),
            overlay_enabled: AtomicBool::new(overlay_enabled),
            all_hidden: AtomicBool::new(false),
            dock_enabled: AtomicBool::new(dock_enabled),
            dock_edge: Mutex::new(initial_edge),
            click_through: AtomicBool::new(click_through),
            opacity_u8: AtomicU8::new(opacity),
            background_opacity_u8: AtomicU8::new(bg_opacity),
            show_header: AtomicBool::new(show_header),
            text_only: AtomicBool::new(text_only),
            tokens_enabled: AtomicBool::new(tokens_enabled),
            hotkey_status: Mutex::new(HotkeyStatus::default()),
            system_light_theme: AtomicBool::new(system_light),
            app_language: AtomicU8::new(app_language_raw),
            app_theme: AtomicU8::new(app_theme_raw),
            tray_card_visible: AtomicBool::new(false),
            tray_card_hide_requested: AtomicBool::new(false),
            #[cfg(any(target_os = "windows", test))]
            taskbar_enabled: AtomicBool::new(taskbar_enabled),
            #[cfg(target_os = "windows")]
            taskbar_avoid_overlap: AtomicBool::new(taskbar_avoid_overlap),
            #[cfg(target_os = "windows")]
            taskbar_bounds_mode: AtomicU8::new(taskbar_bounds_mode_raw),
            taskbar_offset_x: AtomicI32::new(taskbar_offset_x),
            animation_style: AtomicU8::new(anim_style_raw),
            primary_metric: AtomicU8::new(primary_metric_raw),
            ui_version: AtomicU64::new(1),
            ui_notify: Arc::new(Notify::new()),
            board_layout: Mutex::new(initial_layout),
            measured_heights: Mutex::new(MeasuredHeightsCache::default()),
            settings_button_rect: Mutex::new(None),
            chart_cursor: Mutex::new(None),
            last_board_layout_sig: AtomicU64::new(0),
            settings_open_requested: AtomicBool::new(false),
            settings_about_requested: AtomicBool::new(false),
            quit_requested: AtomicBool::new(false),
            config: Mutex::new(config),
        })
    }

    pub fn ui_version(&self) -> u64 {
        self.ui_version.load(Ordering::Acquire)
    }

    pub fn ui_notify(&self) -> Arc<Notify> {
        Arc::clone(&self.ui_notify)
    }

    /// 显式唤醒 UI 渲染视图（例如外部数据快照版本递增时）
    pub fn notify_ui(&self) {
        self.ui_notify.notify_waiters();
    }

    fn bump(&self) {
        self.ui_version.fetch_add(1, Ordering::Release);
        self.ui_notify.notify_waiters();
    }

    pub fn board_layout(&self) -> BoardLayoutMetrics {
        *self
            .board_layout
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    pub fn set_board_layout(&self, layout: BoardLayoutMetrics) {
        let mut guard = self
            .board_layout
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != layout {
            *guard = layout;
            drop(guard);
            self.bump();
        }
    }

    /// 查询与当前快照结构指纹匹配的主展板实测逻辑高度
    pub fn measured_board_heights(&self, layout_sig: u64) -> BoardMeasuredHeights {
        self.last_board_layout_sig
            .store(layout_sig, Ordering::Release);
        let guard = self
            .measured_heights
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        BoardMeasuredHeights {
            expanded: guard
                .expanded
                .and_then(|(sig, h)| (sig == layout_sig).then_some(h)),
        }
    }

    /// 按最近一次记录的快照结构指纹查询主展板实测高度（用于拖拽松手收敛等无 SnapshotStore 场景）
    #[cfg(target_os = "windows")]
    pub fn current_measured_board_heights(&self) -> BoardMeasuredHeights {
        let sig = self.last_board_layout_sig.load(Ordering::Acquire);
        if sig == 0 {
            return BoardMeasuredHeights::default();
        }
        self.measured_board_heights(sig)
    }

    /// 写入 GPUI 实测的主展板内容逻辑高度（仅值变化时更新）
    pub fn set_measured_board_height(
        &self,
        state: BoardDisplayState,
        layout_sig: u64,
        height_px: i32,
    ) {
        if height_px <= 0 {
            return;
        }
        self.last_board_layout_sig
            .store(layout_sig, Ordering::Release);
        let mut guard = self
            .measured_heights
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let slot = match state {
            BoardDisplayState::Expanded => &mut guard.expanded,
            BoardDisplayState::DockedEdge => return,
        };
        let next = Some((layout_sig, height_px));
        if *slot != next {
            *slot = next;
        }
    }

    /// 查询与当前快照结构指纹匹配的托盘卡片实测逻辑高度
    pub fn measured_tray_card_height(&self, layout_sig: u64) -> Option<i32> {
        let guard = self
            .measured_heights
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard
            .tray_card
            .and_then(|(sig, h)| (sig == layout_sig).then_some(h))
    }

    /// 写入 GPUI 实测的托盘卡片内容逻辑高度（仅值变化时更新）
    pub fn set_measured_tray_card_height(&self, layout_sig: u64, height_px: i32) {
        if height_px <= 0 {
            return;
        }
        let mut guard = self
            .measured_heights
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let next = Some((layout_sig, height_px));
        if guard.tray_card != next {
            guard.tray_card = next;
        }
    }

    pub fn display_state(&self) -> BoardDisplayState {
        *self
            .display_state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// 按已缓存的展开尺寸同步更新 board_layout 目标宽高，避免非几何线程切态时出现 1 帧尺寸滞后
    fn sync_layout_target_size(&self, state: BoardDisplayState) {
        let mut layout = self
            .board_layout
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        match state {
            BoardDisplayState::Expanded => {
                layout.target_width = layout.expanded_width;
                layout.target_height = layout.expanded_height;
            }
            BoardDisplayState::DockedEdge => {}
        }
    }

    pub fn set_display_state(&self, state: BoardDisplayState) {
        let mut guard = self
            .display_state
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != state {
            *guard = state;
            drop(guard);
            if state == BoardDisplayState::DockedEdge {
                self.set_settings_button_rect(None);
            }
            self.sync_layout_target_size(state);
            self.bump();
        }
    }

    /// 原子合并更新显示形态与布局，仅触发一次 UI 唤醒，避免双 bump() 竞态
    #[cfg(target_os = "windows")]
    pub fn set_display_and_layout(&self, state: BoardDisplayState, layout: BoardLayoutMetrics) {
        let mut changed = false;
        {
            let mut guard = self
                .board_layout
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *guard != layout {
                *guard = layout;
                changed = true;
            }
        }
        let mut entered_docked = false;
        {
            let mut guard = self
                .display_state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *guard != state {
                *guard = state;
                changed = true;
                entered_docked = state == BoardDisplayState::DockedEdge;
            }
        }
        if entered_docked {
            self.set_settings_button_rect(None);
        }
        if changed {
            self.bump();
        }
    }

    /// 获取当前有效的标题栏「设置」按钮热区（仅开启标题栏且处于非贴边收起态时返回）
    pub fn set_chart_cursor(&self, cursor: Option<(i32, i32)>) {
        let mut last = self.chart_cursor.lock().unwrap();
        if *last != cursor {
            *last = cursor;
            drop(last);
            self.notify_ui();
        }
    }

    pub fn chart_cursor(&self) -> Option<(i32, i32)> {
        *self.chart_cursor.lock().unwrap()
    }

    pub fn settings_button_rect(&self) -> Option<LogicalRect> {
        if !self.is_overlay_effectively_enabled()
            || !self.show_header()
            || self.display_state() == BoardDisplayState::DockedEdge
        {
            return None;
        }
        *self
            .settings_button_rect
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// 更新标题栏「设置」按钮热区（仅内部状态变更，不触发 UI 版本号重绘）
    pub fn set_settings_button_rect(&self, rect: Option<LogicalRect>) {
        let mut guard = self
            .settings_button_rect
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != rect {
            *guard = rect;
        }
    }

    pub fn is_drag_unlocked(&self) -> bool {
        self.drag_unlocked.load(Ordering::Acquire)
    }

    pub fn set_drag_unlocked(&self, unlocked: bool) {
        if self.drag_unlocked.swap(unlocked, Ordering::AcqRel) != unlocked {
            self.bump();
        }
    }

    pub fn is_board_hovered(&self) -> bool {
        self.board_hovered.load(Ordering::Acquire)
    }

    /// 更新主展板悬停态；仅在变化时递增版本唤醒展板重绘拖动提示
    pub fn set_board_hovered(&self, hovered: bool) {
        if self.board_hovered.swap(hovered, Ordering::AcqRel) != hovered {
            self.bump();
        }
    }

    pub fn is_overlay_enabled(&self) -> bool {
        self.overlay_enabled.load(Ordering::Acquire)
    }

    /// 一键隐匿运行时状态（不落盘，不覆盖用户持久化的展板/任务栏开关）
    pub fn is_all_hidden(&self) -> bool {
        self.all_hidden.load(Ordering::Acquire)
    }

    /// 切换一键隐匿：隐藏时立即收起悬停卡片，恢复后按原持久化开关与形态重新展示
    #[cfg(any(target_os = "windows", test))]
    pub fn toggle_all_hidden(&self) -> bool {
        let next = !self.is_all_hidden();
        self.set_all_hidden(next);
        next
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn set_all_hidden(&self, hidden: bool) {
        if self.all_hidden.swap(hidden, Ordering::AcqRel) == hidden {
            return;
        }
        if hidden {
            self.set_settings_button_rect(None);
            self.drag_unlocked.store(false, Ordering::Release);
            self.board_hovered.store(false, Ordering::Release);
            self.request_hide_tray_card();
        }
        self.bump();
    }

    /// 桌面展板实际是否应显示（用户总开关开启且不处于一键隐匿态）
    pub fn is_overlay_effectively_enabled(&self) -> bool {
        self.is_overlay_enabled() && !self.is_all_hidden()
    }

    /// 任务栏状态条实际是否应显示（用户总开关开启且不处于一键隐匿态）
    #[cfg(any(target_os = "windows", test))]
    pub fn is_taskbar_effectively_enabled(&self) -> bool {
        self.is_taskbar_enabled() && !self.is_all_hidden()
    }

    pub fn set_overlay_enabled(&self, enabled: bool) -> Result<(), String> {
        let changed = self.overlay_enabled.swap(enabled, Ordering::AcqRel) != enabled;
        if !enabled {
            self.set_settings_button_rect(None);
            self.drag_unlocked.store(false, Ordering::Release);
            self.board_hovered.store(false, Ordering::Release);
        }
        if !changed {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.overlay.enabled = enabled;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    pub fn is_dock_enabled(&self) -> bool {
        self.dock_enabled.load(Ordering::Acquire)
    }

    pub fn dock_edge(&self) -> DockEdge {
        *self.dock_edge.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(target_os = "windows")]
    pub fn set_dock_edge(&self, edge: DockEdge) {
        let mut guard = self.dock_edge.lock().unwrap_or_else(|e| e.into_inner());
        if *guard != edge {
            *guard = edge;
            drop(guard);
            if let Ok(mut cfg) = self.config.lock() {
                cfg.dock.edge = edge;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    pub fn is_click_through(&self) -> bool {
        self.click_through.load(Ordering::Acquire)
    }

    pub fn set_click_through(&self, enabled: bool) -> Result<(), String> {
        if self.click_through.swap(enabled, Ordering::AcqRel) == enabled {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.overlay.click_through = enabled;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    #[allow(dead_code)]
    pub fn opacity_u8(&self) -> u8 {
        self.opacity_u8.load(Ordering::Acquire)
    }

    pub fn opacity_ratio(&self) -> f32 {
        (self.opacity_u8.load(Ordering::Acquire) as f32 / 255.0).clamp(0.2, 1.0)
    }

    pub fn set_opacity_ratio(&self, ratio: f32) {
        let clamped = ratio.clamp(0.2, 1.0);
        let alpha = (clamped * 255.0).round() as u8;
        if self.opacity_u8.swap(alpha, Ordering::AcqRel) != alpha {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.overlay.opacity = clamped;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    pub fn background_opacity_ratio(&self) -> f32 {
        (self.background_opacity_u8.load(Ordering::Acquire) as f32 / 255.0).clamp(0.0, 1.0)
    }

    pub fn set_background_opacity_ratio(&self, ratio: f32) {
        let clamped = ratio.clamp(0.0, 1.0);
        let alpha = (clamped * 255.0).round() as u8;
        if self.background_opacity_u8.swap(alpha, Ordering::AcqRel) != alpha {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.overlay.background_opacity = clamped;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    pub fn show_header(&self) -> bool {
        self.show_header.load(Ordering::Acquire)
    }

    pub fn set_show_header(&self, show: bool) -> Result<(), String> {
        if self.show_header.swap(show, Ordering::AcqRel) == show {
            return Ok(());
        }
        if !show {
            self.set_settings_button_rect(None);
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.overlay.show_header = show;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    pub fn is_text_only(&self) -> bool {
        self.text_only.load(Ordering::Acquire)
    }

    pub fn set_text_only(&self, text_only: bool) -> Result<(), String> {
        if self.text_only.swap(text_only, Ordering::AcqRel) == text_only {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.overlay.text_only = text_only;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    pub fn is_tokens_enabled(&self) -> bool {
        self.tokens_enabled.load(Ordering::Acquire)
    }

    pub fn set_tokens_enabled(&self, enabled: bool) -> Result<(), String> {
        if self.tokens_enabled.swap(enabled, Ordering::AcqRel) == enabled {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.tokens.enabled = enabled;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    pub fn update_novel_config(
        &self,
        novel: NovelConfig,
        persist: bool,
    ) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.novel == novel && !persist {
            return Ok(());
        }
        cfg.novel = novel;
        let save_result = if persist {
            cfg.save().map_err(|err| err.to_string())
        } else {
            Ok(())
        };
        drop(cfg);
        self.bump();
        save_result
    }

    pub fn update_custom_config(
        &self,
        custom: CustomConfig,
        persist: bool,
    ) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.custom == custom && !persist {
            return Ok(());
        }
        cfg.custom = custom;
        let save_result = if persist {
            cfg.save().map_err(|err| err.to_string())
        } else {
            Ok(())
        };
        drop(cfg);
        self.bump();
        save_result
    }

    /// 持久化告警配置（设置页修改后立即写盘并发出运行时热重载信号）
    pub fn update_alerts_config(&self, alerts: AlertConfig) -> Result<(), String> {
        let clamped = alerts.clamped();
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.alerts == clamped {
            return Ok(());
        }
        cfg.alerts = clamped;
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result
    }

    pub fn update_work_config(
        &self,
        work: crate::core::work::WorkConfig,
        persist: bool,
    ) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.work == work && !persist {
            return Ok(());
        }
        cfg.work = work;
        let save_result = if persist {
            cfg.save().map_err(|err| err.to_string())
        } else {
            Ok(())
        };
        drop(cfg);
        self.bump();
        save_result
    }

    /// 持久化老板键配置并触发快捷键热重载（设置页修改）
    pub fn update_boss_key_config(&self, boss_key: BossKeyConfig) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.boss_key == boss_key {
            return Ok(());
        }
        cfg.boss_key = boss_key;
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result
    }

    /// 外部热重载时同步老板键配置到内存（不写盘，递增版本通知托盘重新注册热键）
    pub fn sync_boss_key_config(&self, boss_key: BossKeyConfig) {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.boss_key == boss_key {
            return;
        }
        cfg.boss_key = boss_key;
        drop(cfg);
        self.bump();
    }

    pub fn hotkey_status(&self) -> HotkeyStatus {
        self.hotkey_status
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(target_os = "windows")]
    pub fn set_hotkey_status(&self, status: HotkeyStatus) {
        let mut guard = self
            .hotkey_status
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if *guard != status {
            *guard = status;
            drop(guard);
            self.bump();
        }
    }

    pub fn is_system_light_theme(&self) -> bool {
        self.system_light_theme.load(Ordering::Acquire)
    }

    pub fn set_system_light_theme(&self, light: bool) {
        if self.system_light_theme.swap(light, Ordering::AcqRel) != light {
            self.bump();
        }
    }

    pub fn app_language(&self) -> AppLanguage {
        app_language_from_u8(self.app_language.load(Ordering::Acquire))
    }

    pub fn set_app_language(&self, language: AppLanguage) {
        let raw = app_language_to_u8(language);
        if self.app_language.swap(raw, Ordering::AcqRel) != raw {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.language = language;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    pub fn app_theme(&self) -> AppTheme {
        app_theme_from_u8(self.app_theme.load(Ordering::Acquire))
    }

    pub fn set_app_theme(&self, theme: AppTheme) {
        let raw = app_theme_to_u8(theme);
        if self.app_theme.swap(raw, Ordering::AcqRel) != raw {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.theme = theme;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    /// 当前解析后的应用主题是否为浅色（Auto 跟随系统）
    pub fn is_app_light_theme(&self) -> bool {
        match self.app_theme() {
            AppTheme::Auto => self.is_system_light_theme(),
            AppTheme::Light => true,
            AppTheme::Dark => false,
        }
    }

    pub fn is_tray_card_visible(&self) -> bool {
        self.tray_card_visible.load(Ordering::Acquire)
    }

    pub fn set_tray_card_visible(&self, visible: bool) {
        if self.tray_card_visible.swap(visible, Ordering::AcqRel) != visible {
            self.bump();
        }
    }

    /// 请求立即收起托盘/任务栏悬停卡片
    pub fn request_hide_tray_card(&self) {
        self.tray_card_hide_requested.store(true, Ordering::Release);
    }

    /// 取出并清除悬停卡片收起请求（一次性消费）
    pub fn take_hide_tray_card_request(&self) -> bool {
        self.tray_card_hide_requested.swap(false, Ordering::AcqRel)
    }

    #[cfg(any(target_os = "windows", test))]
    pub fn is_taskbar_enabled(&self) -> bool {
        self.taskbar_enabled.load(Ordering::Acquire)
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_enabled(&self, enabled: bool) -> Result<(), String> {
        if self.taskbar_enabled.swap(enabled, Ordering::AcqRel) == enabled {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.taskbar.enabled = enabled;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    #[cfg(target_os = "windows")]
    pub fn is_taskbar_avoid_overlap(&self) -> bool {
        self.taskbar_avoid_overlap.load(Ordering::Acquire)
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_avoid_overlap(&self, enabled: bool) -> Result<(), String> {
        if self.taskbar_avoid_overlap.swap(enabled, Ordering::AcqRel) == enabled {
            return Ok(());
        }
        let save_result = {
            let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
            cfg.taskbar.avoid_overlap = enabled;
            cfg.save().map_err(|err| err.to_string())
        };
        self.bump();
        save_result
    }

    #[cfg(target_os = "windows")]
    pub fn taskbar_bounds_mode(&self) -> TaskbarBoundsMode {
        taskbar_bounds_mode_from_u8(self.taskbar_bounds_mode.load(Ordering::Acquire))
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_bounds_mode(&self, mode: TaskbarBoundsMode) {
        let raw = taskbar_bounds_mode_to_u8(mode);
        if self.taskbar_bounds_mode.swap(raw, Ordering::AcqRel) != raw {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.taskbar.bounds_mode = mode;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    #[cfg(target_os = "windows")]
    pub fn taskbar_offset_x(&self) -> i32 {
        self.taskbar_offset_x.load(Ordering::Acquire)
    }

    pub fn set_taskbar_offset_x(&self, offset_x: i32) {
        let clamped = TaskbarConfig::clamp_offset_x(offset_x);
        if self.taskbar_offset_x.swap(clamped, Ordering::AcqRel) != clamped {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.taskbar.offset_x = clamped;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_token_style(&self, style: TaskbarTokenStyle) {
        if let Ok(mut cfg) = self.config.lock()
            && cfg.taskbar.token_style != style
        {
            cfg.taskbar.token_style = style;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_stock_style(&self, style: TaskbarStockStyle) {
        if let Ok(mut cfg) = self.config.lock()
            && cfg.taskbar.stock_style != style
        {
            cfg.taskbar.stock_style = style;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_text_size(&self, size: TaskbarTextSize) {
        if let Ok(mut cfg) = self.config.lock()
            && cfg.taskbar.text_size != size
        {
            cfg.taskbar.text_size = size;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    pub fn is_quit_requested(&self) -> bool {
        self.quit_requested.load(Ordering::Acquire)
    }

    pub fn request_quit(&self) {
        self.quit_requested.store(true, Ordering::Release);
        self.bump();
    }

    /// 请求打开或激活设置主窗口（由托盘双击/菜单等跨线程触发）
    pub fn request_open_settings(&self) {
        self.settings_about_requested.store(false, Ordering::Release);
        self.settings_open_requested.store(true, Ordering::Release);
        self.bump();
    }

    /// 请求打开设置主窗口并直接定位到「关于与更新」
    pub fn request_open_settings_about(&self) {
        self.settings_about_requested.store(true, Ordering::Release);
        self.settings_open_requested.store(true, Ordering::Release);
        self.bump();
    }

    /// 取出并清除设置主窗口打开请求
    pub fn take_open_settings_request(&self) -> bool {
        self.settings_open_requested.swap(false, Ordering::AcqRel)
    }

    /// 取出并清除「关于与更新」定位请求
    pub fn take_open_settings_about_request(&self) -> bool {
        self.settings_about_requested.swap(false, Ordering::AcqRel)
    }

    pub fn drag_modifier(&self) -> DragModifier {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .overlay
            .drag_modifier
    }

    pub fn set_drag_modifier(&self, modifier: DragModifier) {
        if let Ok(mut cfg) = self.config.lock()
            && cfg.overlay.drag_modifier != modifier
        {
            cfg.overlay.drag_modifier = modifier;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    pub fn animation_style(&self) -> AnimationStyle {
        animation_style_from_u8(self.animation_style.load(Ordering::Acquire))
    }

    pub fn set_animation_style(&self, style: AnimationStyle) {
        let raw = animation_style_to_u8(style);
        if self.animation_style.swap(raw, Ordering::AcqRel) != raw {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.hover.animation_style = style;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    /// 同步设置主展板贴边滑出延迟
    pub fn set_hover_trigger_delay_ms(&self, ms: u64) {
        let clamped = ms.min(2_000);
        if let Ok(mut cfg) = self.config.lock()
            && cfg.dock.show_delay_ms != clamped
        {
            cfg.dock.show_delay_ms = clamped;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    /// 同步设置移出收起延迟（同时更新贴边收回与托盘/任务栏悬停卡片隐藏）
    pub fn set_hover_leave_delay_ms(&self, ms: u64) {
        let clamped = ms.min(5_000);
        if let Ok(mut cfg) = self.config.lock()
            && (cfg.dock.hide_delay_ms != clamped || cfg.tray.hide_delay_ms != clamped)
        {
            cfg.dock.hide_delay_ms = clamped;
            cfg.tray.hide_delay_ms = clamped;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    /// 设置托盘/任务栏悬停卡片弹出延迟
    pub fn set_tray_hover_delay_ms(&self, ms: u64) {
        let clamped = ms.min(2_000);
        if let Ok(mut cfg) = self.config.lock()
            && cfg.tray.hover_delay_ms != clamped
        {
            cfg.tray.hover_delay_ms = clamped;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    /// 一键应用响应速度预设（仅更新响应延迟，不改变动画效果；单次写盘与单次 UI 唤醒，联动托盘隐藏延迟）
    pub fn apply_speed_preset(&self, trigger_ms: u64, leave_ms: u64, tray_ms: u64) {
        let clamped_leave = leave_ms.min(5_000);
        if let Ok(mut cfg) = self.config.lock() {
            cfg.dock.show_delay_ms = trigger_ms.min(2_000);
            cfg.dock.hide_delay_ms = clamped_leave;
            cfg.tray.hover_delay_ms = tray_ms.min(2_000);
            cfg.tray.hide_delay_ms = clamped_leave;
            let _ = cfg.save();
        }
        self.bump();
    }

    pub fn set_dock_enabled(&self, enabled: bool) -> Result<(), String> {
        if self.dock_enabled.swap(enabled, Ordering::AcqRel) == enabled {
            return Ok(());
        }

        if !enabled {
            let mut edge_guard = self.dock_edge.lock().unwrap_or_else(|e| e.into_inner());
            let had_edge = *edge_guard != DockEdge::None;
            if had_edge {
                *edge_guard = DockEdge::None;
            }
            drop(edge_guard);

            let save_result = {
                let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
                cfg.dock.enabled = false;
                if had_edge {
                    cfg.dock.edge = DockEdge::None;
                }
                cfg.save().map_err(|err| err.to_string())
            };

            if had_edge {
                let fallback = BoardDisplayState::Expanded;
                {
                    let mut disp = self
                        .display_state
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *disp = fallback;
                }
                self.sync_layout_target_size(fallback);
            }
            self.bump();
            save_result
        } else {
            let save_result = {
                let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
                cfg.dock.enabled = true;
                cfg.save().map_err(|err| err.to_string())
            };
            self.bump();
            save_result
        }
    }

    pub fn set_tray_enabled(&self, enabled: bool) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if cfg.tray.enabled == enabled {
            return Ok(());
        }
        cfg.tray.enabled = enabled;
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result
    }

    #[cfg(target_os = "windows")]
    pub fn set_taskbar_max_items(&self, max_items: usize) {
        let clamped = max_items.clamp(1, 5);
        if let Ok(mut cfg) = self.config.lock()
            && cfg.taskbar.max_items != clamped
        {
            cfg.taskbar.max_items = clamped;
            let _ = cfg.save();
            drop(cfg);
            self.bump();
        }
    }

    pub fn set_provider_enabled(&self, provider_id: &str, enabled: bool) -> Result<bool, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = cfg.providers.iter_mut().find(|p| p.id() == provider_id) else {
            return Ok(false);
        };
        if p.enabled() == enabled {
            return Ok(false);
        }
        p.set_enabled(enabled);
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result.map(|()| true)
    }

    pub fn set_provider_poll_interval(&self, provider_id: &str, secs: u64) -> bool {
        let clamped = secs.max(15);
        if let Ok(mut cfg) = self.config.lock()
            && let Some(p) = cfg.providers.iter_mut().find(|p| p.id() == provider_id)
            && p.poll_interval_secs() != clamped
        {
            p.set_poll_interval_secs(clamped);
            let _ = cfg.save();
            drop(cfg);
            self.bump();
            return true;
        }
        false
    }

    /// 替换同 id 数据源配置并落盘（保持原有顺序）
    pub fn replace_provider_config(&self, provider: ProviderConfig) -> Result<bool, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let Some(existing) = cfg
            .providers
            .iter_mut()
            .find(|p| p.id() == provider.id())
        else {
            return Ok(false);
        };
        if *existing == provider {
            return Ok(false);
        }
        *existing = provider;
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result.map(|()| true)
    }

    /// 追加一个新的内置数据源实例并落盘（拒绝重复单实例平台与重复 id）
    pub fn add_provider_config(&self, provider: ProviderConfig) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(platform) = provider.builtin_platform() {
            platform.ensure_addable(&cfg.providers)?;
        }
        if cfg.providers.iter().any(|p| p.id() == provider.id()) {
            return Err(format!("duplicate provider id: {}", provider.id()));
        }
        cfg.providers.push(provider);
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result
    }

    /// 移除指定 id 的数据源并落盘
    pub fn remove_provider_config(&self, provider_id: &str) -> Result<bool, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let Some(index) = cfg.providers.iter().position(|p| p.id() == provider_id) else {
            return Ok(false);
        };
        cfg.providers.remove(index);
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result.map(|()| true)
    }

    pub fn primary_metric(&self) -> PrimaryMetricMode {
        primary_metric_from_u8(self.primary_metric.load(Ordering::Acquire))
    }

    pub fn set_primary_metric(&self, mode: PrimaryMetricMode) {
        let raw = primary_metric_to_u8(mode);
        if self.primary_metric.swap(raw, Ordering::AcqRel) != raw {
            if let Ok(mut cfg) = self.config.lock() {
                cfg.overlay.primary_metric = mode;
                let _ = cfg.save();
            }
            self.bump();
        }
    }

    pub fn set_agy_show_claude_pool(
        &self,
        provider_id: &str,
        show: bool,
    ) -> Result<bool, String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        let Some(p) = cfg.providers.iter_mut().find(|p| p.id() == provider_id) else {
            return Ok(false);
        };
        if !p.set_agy_show_claude_pool(show) {
            return Ok(false);
        }
        let save_result = cfg.save().map_err(|err| err.to_string());
        drop(cfg);
        self.bump();
        save_result.map(|()| true)
    }

    pub fn update_market(
        &self,
        market: crate::core::market::MarketConfig,
        persist: bool,
    ) -> Result<(), String> {
        let mut cfg = self.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.market = market;
        let save_result = if persist {
            cfg.save().map_err(|err| err.to_string())
        } else {
            Ok(())
        };
        drop(cfg);
        self.bump();
        save_result
    }

    pub fn config_snapshot(&self) -> AppConfig {
        self.config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    #[cfg(target_os = "windows")]
    pub fn save_position(&self, x: i32, y: i32) {
        if let Ok(mut cfg) = self.config.lock() {
            cfg.overlay.x = x;
            cfg.overlay.y = y;
            let _ = cfg.save();
        }
    }
}

fn animation_style_to_u8(style: AnimationStyle) -> u8 {
    match style {
        AnimationStyle::Smooth => 0,
        AnimationStyle::Snappy => 1,
        AnimationStyle::None => 2,
    }
}

fn animation_style_from_u8(raw: u8) -> AnimationStyle {
    match raw {
        1 => AnimationStyle::Snappy,
        2 => AnimationStyle::None,
        _ => AnimationStyle::Smooth,
    }
}

fn primary_metric_to_u8(mode: PrimaryMetricMode) -> u8 {
    match mode {
        PrimaryMetricMode::Highest => 0,
        PrimaryMetricMode::FiveHour => 1,
    }
}

fn primary_metric_from_u8(raw: u8) -> PrimaryMetricMode {
    match raw {
        1 => PrimaryMetricMode::FiveHour,
        _ => PrimaryMetricMode::Highest,
    }
}

fn app_language_to_u8(language: AppLanguage) -> u8 {
    match language {
        AppLanguage::Auto => 0,
        AppLanguage::ZhCn => 1,
        AppLanguage::En => 2,
    }
}

fn app_language_from_u8(raw: u8) -> AppLanguage {
    match raw {
        1 => AppLanguage::ZhCn,
        2 => AppLanguage::En,
        _ => AppLanguage::Auto,
    }
}

fn app_theme_to_u8(theme: AppTheme) -> u8 {
    match theme {
        AppTheme::Auto => 0,
        AppTheme::Light => 1,
        AppTheme::Dark => 2,
    }
}

fn app_theme_from_u8(raw: u8) -> AppTheme {
    match raw {
        1 => AppTheme::Light,
        2 => AppTheme::Dark,
        _ => AppTheme::Auto,
    }
}

#[cfg(target_os = "windows")]
fn taskbar_bounds_mode_to_u8(mode: TaskbarBoundsMode) -> u8 {
    match mode {
        TaskbarBoundsMode::Lightweight => 0,
        TaskbarBoundsMode::Uia => 1,
    }
}

#[cfg(target_os = "windows")]
fn taskbar_bounds_mode_from_u8(raw: u8) -> TaskbarBoundsMode {
    match raw {
        1 => TaskbarBoundsMode::Uia,
        _ => TaskbarBoundsMode::Lightweight,
    }
}

/// 同步设置主窗口原生标题栏明暗与底色（Windows DWM / macOS NSAppearance）
pub fn sync_settings_window_theme(window: &gpui::Window, light: bool, caption_rgb: Option<u32>) {
    #[cfg(target_os = "windows")]
    {
        windows::sync_settings_window_theme(window, light, caption_rgb);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = caption_rgb;
        macos::sync_settings_window_theme(window, light);
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, light, caption_rgb);
    }
}

/// 跨平台检测系统应用是否为浅色主题
pub fn is_system_light_theme() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::is_system_light_theme()
    }
    #[cfg(target_os = "macos")]
    {
        macos::is_system_light_theme()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

/// 当前构建平台是否提供可用的开机自启能力（仅 Windows 正式版可用，DEV 构建禁用）
pub const fn is_autostart_available() -> bool {
    cfg!(all(target_os = "windows", not(debug_assertions)))
}

/// 跨平台查询开机自启状态
pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::is_autostart_enabled()
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

/// 跨平台设置开机自启状态
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::autostart::set_autostart_enabled(enabled)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
        Ok(())
    }
}

/// 使用系统默认浏览器打开外部 HTTP/HTTPS 链接
pub fn open_external_url(url: &str) {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return;
    }

    #[cfg(target_os = "windows")]
    {
        use ::windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use ::windows::Win32::UI::Shell::ShellExecuteW;
        use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use ::windows::core::{PCWSTR, w};

        // 在独立短生命周期线程内调用 ShellExecuteW，避免 Win32 同步消息重入 GPUI 主线程
        let url_owned = url.to_string();
        let spawned = std::thread::Builder::new()
            .name("peek-panel-open-url".to_string())
            .spawn(move || {
                let wide: Vec<u16> = url_owned.encode_utf16().chain(std::iter::once(0)).collect();
                let com_initialized = unsafe {
                    CoInitializeEx(
                        None,
                        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                    )
                    .is_ok()
                };
                let result = unsafe {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        PCWSTR(wide.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    )
                };
                if com_initialized {
                    unsafe {
                        CoUninitialize();
                    }
                }
                let code = result.0 as isize;
                if code <= 32 {
                    crate::core::logging::error(format!(
                        "打开外部链接失败 url={url_owned} ShellExecuteW(code={code})"
                    ));
                }
            });
        if let Err(err) = spawned {
            crate::core::logging::error(format!(
                "启动打开外部链接线程失败 url={url}: {err}"
            ));
        }
    }

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
}

/// 使用系统文件管理器打开指定目录
pub fn open_directory(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|err| {
        crate::tr!(
            "platform.open_dir_create_failed",
            path = path.display().to_string(),
            error = err.to_string()
        )
        .into_owned()
    })?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::ffi::OsStrExt;

        use ::windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use ::windows::Win32::UI::Shell::ShellExecuteW;
        use ::windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
        use ::windows::core::{PCWSTR, w};

        // 在独立短生命周期线程内调用 ShellExecuteW，避免 Win32 同步消息重入 GPUI 主线程
        let path_owned = path.to_path_buf();
        let spawned = std::thread::Builder::new()
            .name("peek-panel-open-dir".to_string())
            .spawn(move || {
                let wide: Vec<u16> = path_owned
                    .as_os_str()
                    .encode_wide()
                    .chain(std::iter::once(0))
                    .collect();
                let com_initialized = unsafe {
                    CoInitializeEx(
                        None,
                        COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                    )
                    .is_ok()
                };
                let result = unsafe {
                    ShellExecuteW(
                        None,
                        w!("open"),
                        PCWSTR(wide.as_ptr()),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        SW_SHOWNORMAL,
                    )
                };
                if com_initialized {
                    unsafe {
                        CoUninitialize();
                    }
                }
                let code = result.0 as isize;
                if code <= 32 {
                    match std::process::Command::new("explorer.exe")
                        .arg(&path_owned)
                        .spawn()
                    {
                        Ok(_) => {}
                        Err(err) => {
                            crate::core::logging::error(format!(
                                "打开目录失败 path={} ShellExecuteW(code={code}) explorer={err}",
                                path_owned.display()
                            ));
                        }
                    }
                }
            });
        spawned.map_err(|err| {
            crate::tr!("platform.open_dir_thread_failed", error = err.to_string()).into_owned()
        })?;
        Ok(())
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|err| {
                crate::tr!("platform.open_dir_failed", error = err.to_string()).into_owned()
            })
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = path;
        Err(crate::tr!("platform.open_dir_unsupported").into_owned())
    }
}

/// 检测当前程序所在位置是否可被原地更新替换
pub fn check_self_update_writable() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::updater::check_self_update_writable()
    }
    #[cfg(target_os = "macos")]
    {
        macos::check_self_update_writable()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Err(crate::tr!("platform.auto_update_unsupported").into_owned())
    }
}

/// 拉起平台独立替换助手，等待当前进程退出后覆盖安装并重启新版
pub fn launch_staged_update_installer(staged_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::updater::launch_staged_update_installer(staged_path)
    }
    #[cfg(target_os = "macos")]
    {
        macos::launch_staged_update_installer(staged_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = staged_path;
        Err(crate::tr!("platform.auto_update_unsupported").into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::model::QuotaWindow;

    fn snapshot(updated_at: i64) -> QuotaSnapshot {
        QuotaSnapshot {
            provider_id: "codex".to_string(),
            display_name: "Codex".to_string(),
            status: ProviderStatus::Ok,
            primary: None,
            windows: vec![QuotaWindow::from_used_percent(
                "5h",
                "5h",
                42.0,
                None,
                None,
            )],
            plan: None,
            updated_at,
        }
    }

    #[test]
    fn set_overlay_enabled_false_clears_settings_rect_and_drag_unlocked() {
        let mut cfg = AppConfig::default();
        cfg.overlay.enabled = false;
        let state = UiRuntimeState::new(cfg);
        state.set_settings_button_rect(Some(LogicalRect {
            left: 1.0,
            top: 2.0,
            right: 21.0,
            bottom: 22.0,
        }));
        state.set_drag_unlocked(true);
        state.set_board_hovered(true);

        let _ = state.set_overlay_enabled(false);

        assert!(state.settings_button_rect().is_none());
        assert!(
            state
                .settings_button_rect
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_none()
        );
        assert!(!state.is_drag_unlocked());
        assert!(!state.is_board_hovered());
    }

    #[test]
    fn board_hover_and_drag_state_changes_bump_ui_without_pointer_motion() {
        let state = UiRuntimeState::new(AppConfig::default());
        let v0 = state.ui_version();

        state.set_board_hovered(true);
        let v1 = state.ui_version();
        assert!(v1 > v0);
        assert!(state.is_board_hovered());

        // 重复相同悬停态不产生额外版本递增
        state.set_board_hovered(true);
        assert_eq!(state.ui_version(), v1);

        // 鼠标静止时按下/松开修饰键，仅 drag_unlocked 变化也必须立即唤醒 UI
        state.set_drag_unlocked(true);
        let v2 = state.ui_version();
        assert!(v2 > v1);
        assert!(state.is_drag_unlocked());
        assert!(state.is_board_hovered());

        state.set_drag_unlocked(false);
        let v3 = state.ui_version();
        assert!(v3 > v2);
        assert!(!state.is_drag_unlocked());
        assert!(state.is_board_hovered());

        state.set_board_hovered(false);
        assert!(state.ui_version() > v3);
        assert!(!state.is_board_hovered());
    }

    #[test]
    fn hide_tray_card_request_is_one_shot() {
        let state = UiRuntimeState::new(AppConfig::default());
        assert!(!state.take_hide_tray_card_request());

        state.request_hide_tray_card();
        assert!(state.take_hide_tray_card_request());
        assert!(!state.take_hide_tray_card_request());
    }

    #[test]
    fn height_estimates_include_footer_without_double_counting() {
        let cfg = AppConfig::default();
        let without_ts = [snapshot(0)];
        let with_ts = [snapshot(1_700_000_000)];

        let base = estimate_board_logical_height(&cfg, Some(&without_ts));
        let with_footer = estimate_board_logical_height(&cfg, Some(&with_ts));
        assert_eq!(with_footer - base, 24);

        let tray_base = estimate_tray_card_logical_height(&cfg, Some(&without_ts));
        let tray_with_footer = estimate_tray_card_logical_height(&cfg, Some(&with_ts));
        assert_eq!(tray_with_footer - tray_base, 24);
        assert_eq!(tray_with_footer, with_footer);

        let mut text_cfg = cfg.clone();
        text_cfg.overlay.text_only = true;
        let text_base = estimate_board_logical_height(&text_cfg, Some(&without_ts));
        let text_with_footer = estimate_board_logical_height(&text_cfg, Some(&with_ts));
        assert_eq!(text_with_footer - text_base, 20);
    }

    #[test]
    fn empty_state_signature_and_height_estimates_for_all_sources_off() {
        let mut cfg = AppConfig::default();
        cfg.tokens.enabled = false;
        cfg.market.enabled = false;
        cfg.novel.enabled = false;
        cfg.custom.enabled = false;
        let empty = ContentLayoutInfo::default();
        assert!(empty.is_empty());

        let empty_sig = board_layout_signature_with_content(&[], &empty, true, false);
        let mut with_token = ContentLayoutInfo::default();
        with_token.tokens_rows = 1;
        let token_sig = board_layout_signature_with_content(&[], &with_token, true, false);
        assert_ne!(empty_sig, token_sig);

        let empty_board =
            estimate_board_logical_height_with_content(&cfg, Some(&[]), &empty);
        assert_eq!(empty_board, 24 + 20 + EMPTY_CONTENT_HEIGHT + 2);
        let empty_tray =
            estimate_tray_card_logical_height_with_content(&cfg, Some(&[]), &empty);
        assert_eq!(empty_tray, 24 + 20 + EMPTY_CONTENT_HEIGHT + 2);
        let mut text_cfg = cfg.clone();
        text_cfg.overlay.text_only = true;
        let empty_board_text =
            estimate_board_logical_height_with_content(&text_cfg, Some(&[]), &empty);
        assert_eq!(empty_board_text, 24 + 16 + EMPTY_CONTENT_HEIGHT + 2);
        assert!(empty_board > 0);
    }

    #[test]
    fn layout_signature_and_height_include_novel_and_custom_content() {
        let mut cfg = AppConfig::default();
        cfg.overlay.expanded_height = 100;
        let base = ContentLayoutInfo {
            tokens_rows: 1,
            ..Default::default()
        };
        let mut novel = base;
        novel.novel_chars = 80;
        let mut custom = base;
        custom.custom_rows = 2;
        custom.custom_chars = 40;
        custom.latest_updated_at = 1_700_000_000;

        assert_ne!(
            tray_layout_signature_with_content(&[snapshot(0)], &base),
            tray_layout_signature_with_content(&[snapshot(0)], &novel)
        );
        assert_ne!(
            board_layout_signature_with_content(&[snapshot(0)], &base, true, false),
            board_layout_signature_with_content(&[snapshot(0)], &custom, true, false)
        );

        let base_h = estimate_board_logical_height_with_content(&cfg, Some(&[snapshot(0)]), &base);
        let novel_h =
            estimate_board_logical_height_with_content(&cfg, Some(&[snapshot(0)]), &novel);
        let custom_h =
            estimate_board_logical_height_with_content(&cfg, Some(&[snapshot(0)]), &custom);
        assert!(novel_h > base_h);
        assert!(custom_h > base_h);
        assert_eq!(custom_h - base_h, 2 * 54 + 24);
    }

    #[test]
    fn boss_key_hide_all_preserves_persisted_toggles_and_restores_state() {
        // 场景一：展板与任务栏原本均开启
        let mut cfg = AppConfig::default();
        cfg.overlay.enabled = true;
        cfg.taskbar.enabled = true;
        let state = UiRuntimeState::new(cfg);
        assert!(state.is_overlay_effectively_enabled());
        assert!(state.is_taskbar_effectively_enabled());
        state.set_board_hovered(true);
        state.set_drag_unlocked(true);
        let hidden = state.toggle_all_hidden();
        assert!(hidden);
        assert!(state.is_all_hidden());
        assert!(!state.is_overlay_effectively_enabled());
        assert!(!state.is_taskbar_effectively_enabled());
        assert!(!state.is_board_hovered());
        assert!(!state.is_drag_unlocked());
        // 运行时隐藏不覆盖持久化总开关
        assert!(state.is_overlay_enabled());
        assert!(state.is_taskbar_enabled());
        let snap = state.config_snapshot();
        assert!(snap.overlay.enabled);
        assert!(snap.taskbar.enabled);
        let restored = state.toggle_all_hidden();
        assert!(!restored);
        assert!(state.is_overlay_effectively_enabled());
        assert!(state.is_taskbar_effectively_enabled());

        // 场景二：只开任务栏、未开启桌面展板，恢复后仍保持原状态
        let mut cfg = AppConfig::default();
        cfg.overlay.enabled = false;
        cfg.taskbar.enabled = true;
        let state = UiRuntimeState::new(cfg);
        state.set_all_hidden(true);
        assert!(!state.is_overlay_effectively_enabled());
        assert!(!state.is_taskbar_effectively_enabled());
        state.set_all_hidden(false);
        assert!(!state.is_overlay_effectively_enabled());
        assert!(state.is_taskbar_effectively_enabled());
        assert!(!state.is_overlay_enabled());
    }
}
