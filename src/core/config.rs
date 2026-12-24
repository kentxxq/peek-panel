use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use anyhow::Result;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};

use crate::core::model::{DockEdge, PrimaryMetricMode};

fn default_true() -> bool {
    true
}

/// 界面语言偏好
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppLanguage {
    #[default]
    Auto,
    ZhCn,
    En,
}

/// 应用主题偏好
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    Auto,
    Light,
    Dark,
}

/// 解锁拖拽所需的修饰键
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DragModifier {
    Alt,
    Ctrl,
    Shift,
    CtrlAlt,
}

impl DragModifier {
    /// 用于设置项与拖动提示展示的实际按键名
    pub const fn label(self) -> &'static str {
        match self {
            Self::Alt => "Alt",
            Self::Ctrl => "Ctrl",
            Self::Shift => "Shift",
            Self::CtrlAlt => "Ctrl+Alt",
        }
    }
}

fn default_background_opacity() -> f32 {
    1.0
}

fn default_show_header() -> bool {
    true
}

/// 窗口悬浮与穿透配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OverlayConfig {
    /// 是否显示桌面悬浮展板
    #[serde(default = "default_true")]
    pub enabled: bool,
    /// 整体透明度（0.2..=1.0）
    pub opacity: f32,
    /// 背景透明度（0.0..=1.0，设为 0.0 时完全透明无底框）
    #[serde(default = "default_background_opacity")]
    pub background_opacity: f32,
    /// 是否显示顶部应用标题栏
    #[serde(default = "default_show_header")]
    pub show_header: bool,
    /// 纯文字模式（隐藏进度条与子卡片底框）
    #[serde(default)]
    pub text_only: bool,
    /// 默认是否开启点击穿透
    pub click_through: bool,
    /// 按住此修饰键时临时解除穿透并允许拖拽
    pub drag_modifier: DragModifier,
    /// 上次保存的窗口左上角位置（物理像素）
    pub x: i32,
    pub y: i32,
    /// 展开态逻辑宽度/高度
    pub expanded_width: i32,
    pub expanded_height: i32,
    /// 全局默认展示指标模式（5h 窗口 / 最高值）
    #[serde(default)]
    pub primary_metric: PrimaryMetricMode,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            opacity: 0.88,
            background_opacity: 1.0,
            show_header: true,
            text_only: false,
            click_through: true,
            drag_modifier: DragModifier::Alt,
            x: 120,
            y: 120,
            expanded_width: 340,
            expanded_height: 360,
            primary_metric: PrimaryMetricMode::Highest,
        }
    }
}

/// QQ 风格靠边隐藏配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DockConfig {
    /// 是否启用靠边自动吸附隐藏
    pub enabled: bool,
    /// 当前贴边方向
    pub edge: DockEdge,
    /// 距离屏幕边缘小于该像素时触发吸附
    pub snap_threshold_px: i32,
    /// 贴边隐藏后露出的小边厚度（物理像素）
    pub peek_strip_px: i32,
    /// 鼠标移入触发滑出延时（毫秒，默认 0）
    #[serde(default)]
    pub show_delay_ms: u64,
    /// 鼠标移出自动收回延时（毫秒，默认 0）
    #[serde(default)]
    pub hide_delay_ms: u64,
}

impl Default for DockConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            edge: DockEdge::Right,
            snap_threshold_px: 24,
            peek_strip_px: 6,
            show_delay_ms: 0,
            hide_delay_ms: 0,
        }
    }
}

impl DockConfig {
    pub fn clamped_show_delay_ms(&self) -> u64 {
        self.show_delay_ms.min(2_000)
    }

    pub fn clamped_hide_delay_ms(&self) -> u64 {
        self.hide_delay_ms.min(5_000)
    }
}

/// 面板展开/收起动画效果
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnimationStyle {
    /// 柔和顺滑（临界阻尼弹簧，完整收敛约 350~460ms）
    #[default]
    Smooth,
    /// 紧绷疾速（高频临界阻尼弹簧，约 100~130ms 收敛）
    Snappy,
    /// 关闭动画（单帧直达目标尺寸）
    None,
}

/// 展板展开/收起配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct HoverConfig {
    /// 展开/收起动画效果
    #[serde(default)]
    pub animation_style: AnimationStyle,
}

impl Default for HoverConfig {
    fn default() -> Self {
        Self {
            animation_style: AnimationStyle::Smooth,
        }
    }
}

/// 系统托盘悬停面板配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TrayConfig {
    pub enabled: bool,
    pub hover_card_width: i32,
    pub hover_card_height: i32,
    #[serde(default)]
    pub hover_delay_ms: u64,
    #[serde(default)]
    pub hide_delay_ms: u64,
}

impl TrayConfig {
    pub fn clamped_hover_delay_ms(&self) -> u64 {
        self.hover_delay_ms.min(2_000)
    }

    pub fn clamped_hide_delay_ms(&self) -> u64 {
        self.hide_delay_ms.min(5_000)
    }
}

impl Default for TrayConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            hover_card_width: 320,
            hover_card_height: 320,
            hover_delay_ms: 0,
            hide_delay_ms: 0,
        }
    }
}

/// 任务栏状态条水平偏移下限（逻辑像素）
pub const TASKBAR_OFFSET_X_MIN: i32 = -400;
/// 任务栏状态条水平偏移上限（逻辑像素）
pub const TASKBAR_OFFSET_X_MAX: i32 = 400;

/// Windows 任务栏应用图标区左边界探测模式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarBoundsMode {
    /// 轻量估算（基于注册表与任务栏布局）
    #[default]
    Lightweight,
    /// UI Automation 精准探测
    Uia,
}

/// Windows 任务栏 Token 状态条样式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarTokenStyle {
    /// 紧凑单行
    CompactSingle,
    /// 双行（5h/7d 周期与百分比）
    TwoLine,
    /// 大数字（小标识大数值）
    BigDigits,
    /// 双进度条
    ProgressBars,
    /// 双环（默认；旧 rounded_capsule / signal_bars 配置兼容映射到此）
    #[default]
    #[serde(alias = "rounded_capsule", alias = "signal_bars")]
    Rings,
}

/// Windows 任务栏股票状态条样式
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarStockStyle {
    /// 紧凑单行（旧 rounded_capsule 配置兼容映射到此）
    #[serde(alias = "rounded_capsule")]
    CompactSingle,
    /// 双行（名称/涨跌幅）
    TwoLine,
    /// 大数字（名称与涨跌幅横排放大）
    BigDigits,
    /// 价格行情（默认）
    #[default]
    PriceQuote,
    /// 分时走势
    IntradayChart,
    /// 极简涨跌
    MinimalChange,
}

/// Windows 任务栏文字大小档位（Token 与股票共用）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskbarTextSize {
    /// 大号（默认）
    #[default]
    Large,
    /// 小号
    Small,
}

/// Windows 任务栏内联状态条配置（参考 Argus Taskbar Monitor）
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TaskbarConfig {
    pub enabled: bool,
    /// 最大展示的数据源格数
    pub max_items: usize,
    /// 是否自动避让其他任务栏插件
    #[serde(default = "default_true")]
    pub avoid_overlap: bool,
    /// 应用图标区左边界探测模式
    #[serde(default)]
    pub bounds_mode: TaskbarBoundsMode,
    /// 手动水平偏移兜底（逻辑像素，负值向左，正值向右）
    #[serde(default)]
    pub offset_x: i32,
    /// Token 状态条样式（缺省兼容旧配置为双环）
    #[serde(default)]
    pub token_style: TaskbarTokenStyle,
    /// 股票状态条样式（缺省兼容旧配置为价格行情）
    #[serde(default)]
    pub stock_style: TaskbarStockStyle,
    /// 文字大小档位（Token 与股票共用，缺省默认大号）
    #[serde(default)]
    pub text_size: TaskbarTextSize,
}

impl TaskbarConfig {
    /// 将水平偏移限制在安全范围内
    pub fn clamp_offset_x(offset_x: i32) -> i32 {
        offset_x.clamp(TASKBAR_OFFSET_X_MIN, TASKBAR_OFFSET_X_MAX)
    }
}

impl Default for TaskbarConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_items: 4,
            avoid_overlap: true,
            bounds_mode: TaskbarBoundsMode::default(),
            offset_x: 0,
            token_style: TaskbarTokenStyle::default(),
            stock_style: TaskbarStockStyle::default(),
            text_size: TaskbarTextSize::default(),
        }
    }
}

/// 应用更新检查配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// GitHub 仓库路径（格式："owner/repo"）
    pub github_repo: String,
}

impl Default for UpdateConfig {
    fn default() -> Self {
        Self {
            github_repo: "kentxxq/peek-panel".to_string(),
        }
    }
}

/// Token 额度顶层数据源总开关（`[tokens]`，缺省开启以兼容旧配置）
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TokensConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for TokensConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// GLM / MiniMax 服务区域
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderRegion {
    #[default]
    #[serde(alias = "china")]
    Cn,
    #[serde(alias = "intl", alias = "overseas")]
    Global,
}

fn default_poll_180() -> u64 {
    180
}

fn default_poll_300() -> u64 {
    300
}

fn default_poll_600() -> u64 {
    600
}

/// 单个数据源配置
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProviderConfig {
    Codex {
        id: String,
        display_name: String,
        enabled: bool,
        poll_interval_secs: u64,
        /// 可选自定义 auth.json 路径
        auth_path: Option<String>,
    },
    Agy {
        id: String,
        display_name: String,
        enabled: bool,
        poll_interval_secs: u64,
        /// 可选 agy 可执行文件路径（默认 "agy"）
        binary: Option<String>,
        /// 是否显示 Claude/GPT 共享额度池
        #[serde(default = "default_true")]
        show_claude_pool: bool,
    },
    OpenCode {
        id: String,
        display_name: String,
        enabled: bool,
        poll_interval_secs: u64,
        /// 可选 opencode.db 路径
        db_path: Option<String>,
        /// 日消费预算参考上限（美元），cost > 0 时用于换算百分比条
        daily_budget_usd: Option<f64>,
        /// 日 Token 参考上限（无计费/免费或包月模型时用于换算百分比条）
        daily_token_budget: Option<u64>,
    },
    /// 自定义 CLI 命令数据源（stdout 输出 QuotaSnapshot JSON 或精简 JSON）
    Command {
        id: String,
        display_name: String,
        enabled: bool,
        poll_interval_secs: u64,
        program: String,
        args: Vec<String>,
    },
    /// 自定义 HTTP JSON 数据源
    Http {
        id: String,
        display_name: String,
        enabled: bool,
        poll_interval_secs: u64,
        url: String,
        headers: HashMap<String, String>,
        /// 从响应 JSON 中提取已使用百分比的点路径（如 "quota.used_percent"）
        used_percent_path: String,
        /// 可选重置时间戳路径
        reset_at_path: Option<String>,
    },
    /// GLM / Z.ai 原生 API Key 数据源
    Glm {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_180")]
        poll_interval_secs: u64,
        #[serde(default)]
        region: ProviderRegion,
        #[serde(default)]
        api_key: String,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// Kimi Code 原生 API Key 数据源
    Kimi {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_180")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: String,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// MiniMax 原生 API Key 数据源
    Minimax {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_180")]
        poll_interval_secs: u64,
        #[serde(default)]
        region: ProviderRegion,
        #[serde(default)]
        api_key: String,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// OpenKodo 原生 API Key 数据源
    #[serde(rename = "openkodo")]
    OpenKodo {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_180")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: String,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// Command Go（Command Code）原生 API Key 数据源
    #[serde(rename = "commandgo")]
    CommandGo {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_180")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: Option<String>,
        #[serde(default)]
        base_url: Option<String>,
    },
    /// Claude Code OAuth / 本地凭据数据源
    ClaudeCode {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_600")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: Option<String>,
    },
    /// GitHub Copilot PAT / 本地 gh 凭据数据源
    Copilot {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_300")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: Option<String>,
    },
    /// Gemini CLI OAuth / 本地凭据数据源
    Gemini {
        id: String,
        display_name: String,
        enabled: bool,
        #[serde(default = "default_poll_300")]
        poll_interval_secs: u64,
        #[serde(default)]
        api_key: Option<String>,
    },
}

/// 内置可添加平台目录（11 个内置 Token 数据源）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BuiltinPlatform {
    Codex,
    Agy,
    OpenCode,
    Glm,
    Kimi,
    Minimax,
    OpenKodo,
    CommandGo,
    ClaudeCode,
    Copilot,
    Gemini,
}

impl BuiltinPlatform {
    pub const ALL: [Self; 11] = [
        Self::Codex,
        Self::Agy,
        Self::OpenCode,
        Self::Glm,
        Self::Kimi,
        Self::Minimax,
        Self::OpenKodo,
        Self::CommandGo,
        Self::ClaudeCode,
        Self::Copilot,
        Self::Gemini,
    ];

    /// 自动生成唯一 id 时使用的前缀
    pub fn id_prefix(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Agy => "agy",
            Self::OpenCode => "opencode",
            Self::Glm => "glm",
            Self::Kimi => "kimi",
            Self::Minimax => "minimax",
            Self::OpenKodo => "openkodo",
            Self::CommandGo => "commandgo",
            Self::ClaudeCode => "claude_code",
            Self::Copilot => "copilot",
            Self::Gemini => "gemini",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Agy => "Antigravity",
            Self::OpenCode => "OpenCode",
            Self::Glm => "GLM",
            Self::Kimi => "Kimi",
            Self::Minimax => "MiniMax",
            Self::OpenKodo => "OpenKodo",
            Self::CommandGo => "Command Code",
            Self::ClaudeCode => "Claude Code",
            Self::Copilot => "GitHub Copilot",
            Self::Gemini => "Gemini CLI",
        }
    }

    /// 是否允许重复添加同平台实例：读取本机唯一登录态/CLI 的原生源为单实例，其余支持独立凭据配置的平台可多实例
    pub fn supports_multiple(&self) -> bool {
        !matches!(self, Self::Codex | Self::Agy | Self::OpenCode)
    }

    /// 当前配置下是否可添加该平台
    pub fn can_add_to(&self, providers: &[ProviderConfig]) -> bool {
        self.supports_multiple()
            || !providers
                .iter()
                .any(|provider| provider.builtin_platform() == Some(*self))
    }

    /// 校验是否允许添加该平台，单实例平台已存在时返回错误
    pub fn ensure_addable(&self, providers: &[ProviderConfig]) -> Result<(), String> {
        if self.can_add_to(providers) {
            Ok(())
        } else {
            Err(format!(
                "single-instance provider already exists: {}",
                self.display_name()
            ))
        }
    }

    /// 计算当前配置下「添加数据源」下拉框可选的平台列表
    pub fn available_for(providers: &[ProviderConfig]) -> Vec<Self> {
        Self::ALL
            .into_iter()
            .filter(|platform| platform.can_add_to(providers))
            .collect()
    }

    pub fn default_poll_interval_secs(self) -> u64 {
        match self {
            Self::Codex => 180,
            Self::Agy => 180,
            Self::OpenCode => 60,
            Self::Glm | Self::Kimi | Self::Minimax | Self::OpenKodo | Self::CommandGo => 180,
            Self::ClaudeCode => 600,
            Self::Copilot | Self::Gemini => 300,
        }
    }

    pub fn create_config(self, id: String) -> ProviderConfig {
        let display_name = self.display_name().to_string();
        let enabled = true;
        let poll_interval_secs = self.default_poll_interval_secs();
        match self {
            Self::Codex => ProviderConfig::Codex {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                auth_path: None,
            },
            Self::Agy => ProviderConfig::Agy {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                binary: None,
                show_claude_pool: true,
            },
            Self::OpenCode => ProviderConfig::OpenCode {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                db_path: None,
                daily_budget_usd: Some(20.0),
                daily_token_budget: Some(5_000_000),
            },
            Self::Glm => ProviderConfig::Glm {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                region: ProviderRegion::Cn,
                api_key: String::new(),
                base_url: None,
            },
            Self::Kimi => ProviderConfig::Kimi {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: String::new(),
                base_url: None,
            },
            Self::Minimax => ProviderConfig::Minimax {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                region: ProviderRegion::Cn,
                api_key: String::new(),
                base_url: None,
            },
            Self::OpenKodo => ProviderConfig::OpenKodo {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: String::new(),
                base_url: None,
            },
            Self::CommandGo => ProviderConfig::CommandGo {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: None,
                base_url: None,
            },
            Self::ClaudeCode => ProviderConfig::ClaudeCode {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: None,
            },
            Self::Copilot => ProviderConfig::Copilot {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: None,
            },
            Self::Gemini => ProviderConfig::Gemini {
                id,
                display_name,
                enabled,
                poll_interval_secs,
                api_key: None,
            },
        }
    }
}

#[allow(dead_code)]
impl ProviderConfig {
    pub fn id(&self) -> &str {
        match self {
            Self::Codex { id, .. }
            | Self::Agy { id, .. }
            | Self::OpenCode { id, .. }
            | Self::Command { id, .. }
            | Self::Http { id, .. }
            | Self::Glm { id, .. }
            | Self::Kimi { id, .. }
            | Self::Minimax { id, .. }
            | Self::OpenKodo { id, .. }
            | Self::CommandGo { id, .. }
            | Self::ClaudeCode { id, .. }
            | Self::Copilot { id, .. }
            | Self::Gemini { id, .. } => id,
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::Codex { display_name, .. }
            | Self::Agy { display_name, .. }
            | Self::OpenCode { display_name, .. }
            | Self::Command { display_name, .. }
            | Self::Http { display_name, .. }
            | Self::Glm { display_name, .. }
            | Self::Kimi { display_name, .. }
            | Self::Minimax { display_name, .. }
            | Self::OpenKodo { display_name, .. }
            | Self::CommandGo { display_name, .. }
            | Self::ClaudeCode { display_name, .. }
            | Self::Copilot { display_name, .. }
            | Self::Gemini { display_name, .. } => display_name,
        }
    }

    /// 映射内置数据源配置到其平台目录项（自定义 Command/Http 返回 None）
    pub fn builtin_platform(&self) -> Option<BuiltinPlatform> {
        match self {
            Self::Codex { .. } => Some(BuiltinPlatform::Codex),
            Self::Agy { .. } => Some(BuiltinPlatform::Agy),
            Self::OpenCode { .. } => Some(BuiltinPlatform::OpenCode),
            Self::Glm { .. } => Some(BuiltinPlatform::Glm),
            Self::Kimi { .. } => Some(BuiltinPlatform::Kimi),
            Self::Minimax { .. } => Some(BuiltinPlatform::Minimax),
            Self::OpenKodo { .. } => Some(BuiltinPlatform::OpenKodo),
            Self::CommandGo { .. } => Some(BuiltinPlatform::CommandGo),
            Self::ClaudeCode { .. } => Some(BuiltinPlatform::ClaudeCode),
            Self::Copilot { .. } => Some(BuiltinPlatform::Copilot),
            Self::Gemini { .. } => Some(BuiltinPlatform::Gemini),
            Self::Command { .. } | Self::Http { .. } => None,
        }
    }

    pub fn set_display_name(&mut self, name: String) -> bool {
        let slot = match self {
            Self::Codex { display_name, .. }
            | Self::Agy { display_name, .. }
            | Self::OpenCode { display_name, .. }
            | Self::Command { display_name, .. }
            | Self::Http { display_name, .. }
            | Self::Glm { display_name, .. }
            | Self::Kimi { display_name, .. }
            | Self::Minimax { display_name, .. }
            | Self::OpenKodo { display_name, .. }
            | Self::CommandGo { display_name, .. }
            | Self::ClaudeCode { display_name, .. }
            | Self::Copilot { display_name, .. }
            | Self::Gemini { display_name, .. } => display_name,
        };
        if *slot == name {
            return false;
        }
        *slot = name;
        true
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Codex { .. } => "Codex",
            Self::Agy { .. } => "Antigravity",
            Self::OpenCode { .. } => "OpenCode",
            Self::Command { .. } => "CLI",
            Self::Http { .. } => "HTTP",
            Self::Glm { .. } => "GLM",
            Self::Kimi { .. } => "Kimi",
            Self::Minimax { .. } => "MiniMax",
            Self::OpenKodo { .. } => "OpenKodo",
            Self::CommandGo { .. } => "Command Code",
            Self::ClaudeCode { .. } => "Claude Code",
            Self::Copilot { .. } => "GitHub Copilot",
            Self::Gemini { .. } => "Gemini CLI",
        }
    }

    pub fn enabled(&self) -> bool {
        match self {
            Self::Codex { enabled, .. }
            | Self::Agy { enabled, .. }
            | Self::OpenCode { enabled, .. }
            | Self::Command { enabled, .. }
            | Self::Http { enabled, .. }
            | Self::Glm { enabled, .. }
            | Self::Kimi { enabled, .. }
            | Self::Minimax { enabled, .. }
            | Self::OpenKodo { enabled, .. }
            | Self::CommandGo { enabled, .. }
            | Self::ClaudeCode { enabled, .. }
            | Self::Copilot { enabled, .. }
            | Self::Gemini { enabled, .. } => *enabled,
        }
    }

    pub fn set_enabled(&mut self, value: bool) {
        match self {
            Self::Codex { enabled, .. }
            | Self::Agy { enabled, .. }
            | Self::OpenCode { enabled, .. }
            | Self::Command { enabled, .. }
            | Self::Http { enabled, .. }
            | Self::Glm { enabled, .. }
            | Self::Kimi { enabled, .. }
            | Self::Minimax { enabled, .. }
            | Self::OpenKodo { enabled, .. }
            | Self::CommandGo { enabled, .. }
            | Self::ClaudeCode { enabled, .. }
            | Self::Copilot { enabled, .. }
            | Self::Gemini { enabled, .. } => *enabled = value,
        }
    }

    pub fn poll_interval_secs(&self) -> u64 {
        match self {
            Self::Codex {
                poll_interval_secs, ..
            }
            | Self::Agy {
                poll_interval_secs, ..
            }
            | Self::OpenCode {
                poll_interval_secs, ..
            }
            | Self::Command {
                poll_interval_secs, ..
            }
            | Self::Http {
                poll_interval_secs, ..
            }
            | Self::Glm {
                poll_interval_secs, ..
            }
            | Self::Kimi {
                poll_interval_secs, ..
            }
            | Self::Minimax {
                poll_interval_secs, ..
            }
            | Self::OpenKodo {
                poll_interval_secs, ..
            }
            | Self::CommandGo {
                poll_interval_secs, ..
            }
            | Self::ClaudeCode {
                poll_interval_secs, ..
            }
            | Self::Copilot {
                poll_interval_secs, ..
            }
            | Self::Gemini {
                poll_interval_secs, ..
            } => (*poll_interval_secs).max(15),
        }
    }

    pub fn set_poll_interval_secs(&mut self, secs: u64) {
        let clamped = secs.max(15);
        match self {
            Self::Codex {
                poll_interval_secs, ..
            }
            | Self::Agy {
                poll_interval_secs, ..
            }
            | Self::OpenCode {
                poll_interval_secs, ..
            }
            | Self::Command {
                poll_interval_secs, ..
            }
            | Self::Http {
                poll_interval_secs, ..
            }
            | Self::Glm {
                poll_interval_secs, ..
            }
            | Self::Kimi {
                poll_interval_secs, ..
            }
            | Self::Minimax {
                poll_interval_secs, ..
            }
            | Self::OpenKodo {
                poll_interval_secs, ..
            }
            | Self::CommandGo {
                poll_interval_secs, ..
            }
            | Self::ClaudeCode {
                poll_interval_secs, ..
            }
            | Self::Copilot {
                poll_interval_secs, ..
            }
            | Self::Gemini {
                poll_interval_secs, ..
            } => *poll_interval_secs = clamped,
        }
    }

    pub fn set_agy_show_claude_pool(&mut self, show: bool) -> bool {
        if let Self::Agy {
            show_claude_pool, ..
        } = self
            && *show_claude_pool != show
        {
            *show_claude_pool = show;
            return true;
        }
        false
    }

    pub fn has_api_key_field(&self) -> bool {
        matches!(
            self,
            Self::Glm { .. }
                | Self::Kimi { .. }
                | Self::Minimax { .. }
                | Self::OpenKodo { .. }
                | Self::CommandGo { .. }
                | Self::ClaudeCode { .. }
                | Self::Copilot { .. }
                | Self::Gemini { .. }
        )
    }

    pub fn api_key(&self) -> Option<&str> {
        match self {
            Self::Glm { api_key, .. }
            | Self::Kimi { api_key, .. }
            | Self::Minimax { api_key, .. }
            | Self::OpenKodo { api_key, .. } => Some(api_key.as_str()),
            Self::CommandGo { api_key, .. }
            | Self::ClaudeCode { api_key, .. }
            | Self::Copilot { api_key, .. }
            | Self::Gemini { api_key, .. } => api_key.as_deref(),
            _ => None,
        }
    }

    pub fn set_api_key(&mut self, value: String) -> bool {
        match self {
            Self::Glm { api_key, .. }
            | Self::Kimi { api_key, .. }
            | Self::Minimax { api_key, .. }
            | Self::OpenKodo { api_key, .. } => {
                if *api_key == value {
                    return false;
                }
                *api_key = value;
                true
            }
            Self::CommandGo { api_key, .. }
            | Self::ClaudeCode { api_key, .. }
            | Self::Copilot { api_key, .. }
            | Self::Gemini { api_key, .. } => {
                let next = if value.trim().is_empty() {
                    None
                } else {
                    Some(value)
                };
                if *api_key == next {
                    return false;
                }
                *api_key = next;
                true
            }
            _ => false,
        }
    }

    pub fn supports_region(&self) -> bool {
        matches!(self, Self::Glm { .. } | Self::Minimax { .. })
    }

    pub fn region(&self) -> Option<ProviderRegion> {
        match self {
            Self::Glm { region, .. } | Self::Minimax { region, .. } => Some(*region),
            _ => None,
        }
    }

    pub fn set_region(&mut self, value: ProviderRegion) -> bool {
        match self {
            Self::Glm { region, .. } | Self::Minimax { region, .. } => {
                if *region == value {
                    return false;
                }
                *region = value;
                true
            }
            _ => false,
        }
    }

    pub fn supports_base_url(&self) -> bool {
        matches!(
            self,
            Self::Glm { .. }
                | Self::Kimi { .. }
                | Self::Minimax { .. }
                | Self::OpenKodo { .. }
                | Self::CommandGo { .. }
        )
    }

    pub fn base_url(&self) -> Option<&str> {
        match self {
            Self::Glm { base_url, .. }
            | Self::Kimi { base_url, .. }
            | Self::Minimax { base_url, .. }
            | Self::OpenKodo { base_url, .. }
            | Self::CommandGo { base_url, .. } => base_url.as_deref(),
            _ => None,
        }
    }

    pub fn set_base_url(&mut self, value: Option<String>) -> bool {
        let normalized = value.and_then(|v| {
            let trimmed = v.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(v)
            }
        });
        match self {
            Self::Glm { base_url, .. }
            | Self::Kimi { base_url, .. }
            | Self::Minimax { base_url, .. }
            | Self::OpenKodo { base_url, .. }
            | Self::CommandGo { base_url, .. } => {
                if *base_url == normalized {
                    return false;
                }
                *base_url = normalized;
                true
            }
            _ => false,
        }
    }

    /// 当前数据源可选的自定义地址默认值（用于输入框占位提示）
    pub fn default_base_url(&self) -> Option<&'static str> {
        match self {
            Self::Glm { region, .. } => Some(match region {
                ProviderRegion::Cn => "https://open.bigmodel.cn",
                ProviderRegion::Global => "https://api.z.ai",
            }),
            Self::Kimi { .. } => Some("https://api.kimi.com"),
            Self::Minimax { region, .. } => Some(match region {
                ProviderRegion::Cn => "https://api.minimaxi.com",
                ProviderRegion::Global => "https://api.minimax.io",
            }),
            Self::OpenKodo { .. } => Some("https://openkodo.ai"),
            Self::CommandGo { .. } => Some("https://api.commandcode.ai"),
            _ => None,
        }
    }
}

/// 默认一键隐匿（老板键）组合
pub const DEFAULT_BOSS_HOTKEY: &str = "Ctrl+Alt+H";
/// 常用一键隐匿快捷键预设
pub const BOSS_HOTKEY_PRESETS: [&str; 4] = ["Ctrl+Alt+H", "Ctrl+Shift+H", "Alt+H", "Ctrl+Alt+B"];

/// 一键隐匿（老板键）配置（`[boss_key]`），默认关闭
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BossKeyConfig {
    pub enabled: bool,
    pub hotkey: String,
}

impl Default for BossKeyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            hotkey: DEFAULT_BOSS_HOTKEY.to_string(),
        }
    }
}

/// 应用总配置
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub language: AppLanguage,
    #[serde(default)]
    pub theme: AppTheme,
    #[serde(default)]
    pub tokens: TokensConfig,
    #[serde(default)]
    pub alerts: super::alerts::AlertConfig,
    #[serde(default)]
    pub boss_key: BossKeyConfig,
    #[serde(default)]
    pub market: super::market::MarketConfig,
    #[serde(default)]
    pub novel: super::novel::NovelConfig,
    #[serde(default)]
    pub custom: super::custom::CustomConfig,
    #[serde(default)]
    pub work: super::work::WorkConfig,
    pub overlay: OverlayConfig,
    pub dock: DockConfig,
    pub hover: HoverConfig,
    pub tray: TrayConfig,
    #[serde(default)]
    pub taskbar: TaskbarConfig,
    #[serde(default)]
    pub update: UpdateConfig,
    pub providers: Vec<ProviderConfig>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            language: AppLanguage::Auto,
            theme: AppTheme::Auto,
            tokens: Default::default(),
            alerts: Default::default(),
            boss_key: Default::default(),
            market: Default::default(),
            novel: Default::default(),
            custom: Default::default(),
            work: Default::default(),
            overlay: OverlayConfig::default(),
            dock: DockConfig::default(),
            hover: HoverConfig::default(),
            tray: TrayConfig::default(),
            taskbar: TaskbarConfig::default(),
            update: UpdateConfig::default(),
            providers: vec![
                ProviderConfig::Codex {
                    id: "codex".to_string(),
                    display_name: "Codex".to_string(),
                    enabled: true,
                    poll_interval_secs: 180,
                    auth_path: None,
                },
                ProviderConfig::Agy {
                    id: "agy".to_string(),
                    display_name: "Antigravity".to_string(),
                    enabled: true,
                    poll_interval_secs: 180,
                    binary: None,
                    show_claude_pool: true,
                },
                ProviderConfig::OpenCode {
                    id: "opencode".to_string(),
                    display_name: "OpenCode".to_string(),
                    enabled: true,
                    poll_interval_secs: 60,
                    db_path: None,
                    daily_budget_usd: Some(20.0),
                    daily_token_budget: Some(5_000_000),
                },
            ],
        }
    }
}

impl AppConfig {
    /// 获取配置文件路径（Windows: %APPDATA%\peek-panel\peek-panel\config\config.toml；DEV 版隔离至 peek-panel-dev）
    pub fn config_path() -> PathBuf {
        let slug = crate::core::app_identity::APP_SLUG;
        if let Some(dirs) = ProjectDirs::from("dev", "peek-panel", slug) {
            dirs.config_dir().join("config.toml")
        } else {
            PathBuf::from(format!("{slug}.toml"))
        }
    }

    /// 加载配置；若不存在则自动写入默认配置
    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(content) = fs::read_to_string(&path)
            && let Ok(cfg) = toml::from_str::<Self>(&content)
        {
            return cfg;
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    /// 持久化配置到磁盘
    pub fn save(&self) -> Result<()> {
        let path = Self::config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        fs::write(path, raw)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL_OVERLAY: &str = r#"
opacity = 0.88
click_through = true
drag_modifier = "alt"
x = 0
y = 0
expanded_width = 340
expanded_height = 360
"#;

    #[test]
    fn overlay_config_enabled_defaults_true_when_missing() {
        let cfg: OverlayConfig = toml::from_str(MINIMAL_OVERLAY).unwrap();
        assert!(cfg.enabled);
    }

    #[test]
    fn overlay_config_enabled_false_parses() {
        let raw = format!("enabled = false\n{MINIMAL_OVERLAY}");
        let cfg: OverlayConfig = toml::from_str(&raw).unwrap();
        assert!(!cfg.enabled);
    }

    #[test]
    fn overlay_config_ignores_legacy_text_theme() {
        for legacy in ["dark", "light", "auto"] {
            let raw = format!("text_theme = \"{legacy}\"\n{MINIMAL_OVERLAY}");
            let cfg: OverlayConfig = toml::from_str(&raw).unwrap();
            assert_eq!(cfg.opacity, 0.88);
        }
    }

    #[cfg(debug_assertions)]
    #[test]
    fn dev_config_path_uses_isolated_slug() {
        let path = AppConfig::config_path();
        assert!(path.to_string_lossy().contains("peek-panel-dev"));
    }

    #[test]
    fn legacy_config_without_new_sections_upgrades_losslessly() {
        let legacy = format!(
            r#"
[overlay]
{MINIMAL_OVERLAY}
[dock]
enabled = true
edge = "right"
snap_threshold_px = 24
peek_strip_px = 6
[hover]
animation_style = "smooth"
[tray]
enabled = true
hover_card_width = 320
hover_card_height = 320
[[providers]]
kind = "command"
id = "cli"
display_name = "CLI"
enabled = true
poll_interval_secs = 60
program = "echo"
args = []
[[providers]]
kind = "http"
id = "http"
display_name = "HTTP"
enabled = false
poll_interval_secs = 60
url = "https://example.com"
headers = {{}}
used_percent_path = "used"
"#
        );
        let cfg: AppConfig = toml::from_str(&legacy).unwrap();
        assert!(cfg.tokens.enabled);
        // 新增配置节缺省兼容：告警与老板键默认关闭，旧配置无损解析
        assert_eq!(cfg.alerts, super::super::alerts::AlertConfig::default());
        assert!(!cfg.alerts.any_enabled());
        assert_eq!(cfg.boss_key, BossKeyConfig::default());
        assert!(!cfg.boss_key.enabled);
        assert_eq!(cfg.boss_key.hotkey, DEFAULT_BOSS_HOTKEY);
        assert!(!cfg.novel.enabled);
        assert!(cfg.novel.show_in_panel);
        assert!(cfg.novel.show_in_taskbar);
        assert_eq!(cfg.novel.page_chars, super::super::novel::PAGE_CHARS_DEFAULT);
        assert_eq!(cfg.novel.auto_turn_secs, super::super::novel::AUTO_TURN_SECS_DEFAULT);
        assert_eq!(cfg.novel.prev_hotkey, "Alt+-");
        assert_eq!(cfg.novel.next_hotkey, "Alt++");
        assert!(!cfg.custom.enabled);
        assert!(cfg.custom.sources.is_empty());
        assert!(matches!(cfg.providers[0], ProviderConfig::Command { .. }));
        assert!(matches!(cfg.providers[1], ProviderConfig::Http { .. }));
    }

    #[test]
    fn app_config_roundtrip_preserves_four_sources() {
        let mut cfg = AppConfig::default();
        cfg.tokens.enabled = false;
        cfg.novel.enabled = true;
        cfg.novel.path = "C:/books/demo.txt".to_string();
        cfg.novel.page_chars = 42;
        cfg.novel.auto_turn = true;
        cfg.novel.auto_turn_secs = 15;
        cfg.custom.enabled = true;
        cfg.custom.sources.push(super::super::custom::CustomSourceConfig {
            id: "weather".to_string(),
            name: "Weather".to_string(),
            enabled: true,
            taskbar: true,
            url: "https://example.com/weather".to_string(),
            method: super::super::custom::CustomMethod::Post,
            auth: super::super::custom::CustomAuth::Bearer {
                token: "fake_key".to_string(),
            },
            headers: vec![super::super::custom::CustomHeader {
                key: "X-Test".to_string(),
                value: "fake_info".to_string(),
            }],
            body: "{\"city\":\"demo\"}".to_string(),
            extractor: super::super::custom::CustomExtractor::Regex {
                pattern: "temp=(\\d+)".to_string(),
                group: 1,
            },
            prefix: "温度 ".to_string(),
            suffix: "℃".to_string(),
            poll_interval_secs: 30,
            preset: None,
            preset_endpoint: None,
        });
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.tokens, cfg.tokens);
        assert_eq!(parsed.novel, cfg.novel);
        assert_eq!(parsed.custom, cfg.custom);
        assert_eq!(parsed.providers, cfg.providers);
        assert_eq!(parsed.market.watchlist, cfg.market.watchlist);
    }

    #[test]
    fn alerts_and_boss_key_config_roundtrip_and_clamp() {
        let mut cfg = AppConfig::default();
        cfg.alerts.token_threshold_enabled = true;
        cfg.alerts.token_threshold_percent = 200.0;
        cfg.alerts.market_move_enabled = true;
        cfg.alerts.market_move_percent = 0.0;
        cfg.alerts.cooldown_secs = 0;
        cfg.boss_key.enabled = true;
        cfg.boss_key.hotkey = "Ctrl+Shift+H".to_string();
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&raw).unwrap();
        assert!(parsed.alerts.token_threshold_enabled);
        assert!(parsed.alerts.market_move_enabled);
        assert_eq!(parsed.boss_key, cfg.boss_key);
        let clamped = parsed.alerts.clamped();
        assert_eq!(clamped.token_threshold_percent, 100.0);
        assert_eq!(clamped.market_move_percent, 0.1);
        assert_eq!(clamped.cooldown_secs, 10);
    }

    #[test]
    fn custom_source_config_defaults_fill_missing_fields() {
        let raw = r#"
enabled = true
sources = [
  { id = "s1", name = "One", url = "https://example.com", extractor = { kind = "regex", pattern = "x=(\\d+)" } },
]
"#;
        let cfg: super::super::custom::CustomConfig = toml::from_str(raw).unwrap();
        assert!(cfg.enabled);
        let source = &cfg.sources[0];
        assert!(source.enabled);
        assert!(!source.taskbar);
        assert_eq!(source.method, super::super::custom::CustomMethod::Get);
        assert_eq!(source.poll_interval_secs, 60);
        match &source.extractor {
            super::super::custom::CustomExtractor::Regex { group, .. } => assert_eq!(*group, 1),
            _ => panic!("expected regex extractor"),
        }
    }

    #[test]
    fn default_config_keeps_only_three_builtin_providers() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.providers.len(), 3);
        assert!(matches!(cfg.providers[0], ProviderConfig::Codex { .. }));
        assert!(matches!(cfg.providers[1], ProviderConfig::Agy { .. }));
        assert!(matches!(cfg.providers[2], ProviderConfig::OpenCode { .. }));
    }

    #[test]
    fn new_provider_variants_roundtrip_with_defaults() {
        let raw = r#"
[[providers]]
kind = "glm"
id = "glm"
display_name = "GLM"
enabled = true
api_key = "$GLM_KEY"

[[providers]]
kind = "kimi"
id = "kimi"
display_name = "Kimi"
enabled = true
api_key = "fake_key"

[[providers]]
kind = "minimax"
id = "minimax"
display_name = "MiniMax"
enabled = false
region = "global"
api_key = "fake_key"

[[providers]]
kind = "openkodo"
id = "openkodo"
display_name = "OpenKodo"
enabled = true
api_key = "ok_live_fake_key"

[[providers]]
kind = "commandgo"
id = "commandgo"
display_name = "Command Code"
enabled = true

[[providers]]
kind = "claude_code"
id = "claude_code"
display_name = "Claude Code"
enabled = true

[[providers]]
kind = "copilot"
id = "copilot"
display_name = "GitHub Copilot"
enabled = true

[[providers]]
kind = "gemini"
id = "gemini"
display_name = "Gemini CLI"
enabled = true
"#;
        #[derive(serde::Deserialize)]
        struct ProvidersDoc {
            providers: Vec<ProviderConfig>,
        }
        let cfg: ProvidersDoc = toml::from_str(raw).unwrap();
        let cfg = AppConfig {
            providers: cfg.providers,
            ..AppConfig::default()
        };
        assert_eq!(cfg.providers.len(), 8);
        assert_eq!(cfg.providers[0].poll_interval_secs(), 180);
        assert_eq!(cfg.providers[0].region(), Some(ProviderRegion::Cn));
        assert_eq!(cfg.providers[2].region(), Some(ProviderRegion::Global));
        assert_eq!(cfg.providers[5].poll_interval_secs(), 600);
        assert_eq!(cfg.providers[6].poll_interval_secs(), 300);
        assert_eq!(cfg.providers[7].poll_interval_secs(), 300);
        assert_eq!(cfg.providers[0].kind_label(), "GLM");
        assert_eq!(cfg.providers[5].kind_label(), "Claude Code");
        assert!(cfg.providers[0].supports_region());
        assert!(cfg.providers[0].supports_base_url());
        assert!(!cfg.providers[5].supports_base_url());
        assert!(!cfg.providers[5].enabled() || cfg.providers[5].api_key().is_none());
        let encoded = toml::to_string_pretty(&cfg).unwrap();
        let decoded: AppConfig = toml::from_str(&encoded).unwrap();
        assert_eq!(decoded.providers, cfg.providers);
    }

    #[test]
    fn builtin_platform_catalog_builds_all_eleven_unique_ids() {
        assert_eq!(BuiltinPlatform::ALL.len(), 11);
        let mut cfg = AppConfig::default();
        for platform in BuiltinPlatform::ALL {
            let prefix = platform.id_prefix();
            let mut index = 1;
            let id = loop {
                let candidate = if index == 1 {
                    prefix.to_string()
                } else {
                    format!("{prefix}-{index}")
                };
                if !cfg.providers.iter().any(|p| p.id() == candidate) {
                    break candidate;
                }
                index += 1;
            };
            cfg.providers.push(platform.create_config(id));
        }
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let parsed: AppConfig = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.providers.len(), 14);
        let mut ids: Vec<_> = parsed.providers.iter().map(|p| p.id().to_string()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 14);
    }

    #[test]
    fn builtin_platform_supports_multiple_only_for_configurable_credentials() {
        assert!(!BuiltinPlatform::Codex.supports_multiple());
        assert!(!BuiltinPlatform::Agy.supports_multiple());
        assert!(!BuiltinPlatform::OpenCode.supports_multiple());
        for platform in [
            BuiltinPlatform::Glm,
            BuiltinPlatform::Kimi,
            BuiltinPlatform::Minimax,
            BuiltinPlatform::OpenKodo,
            BuiltinPlatform::CommandGo,
            BuiltinPlatform::ClaudeCode,
            BuiltinPlatform::Copilot,
            BuiltinPlatform::Gemini,
        ] {
            assert!(platform.supports_multiple(), "{platform:?} should support multiple");
        }
    }

    #[test]
    fn provider_config_maps_builtin_platform_for_all_variants() {
        assert_eq!(
            ProviderConfig::Codex {
                id: "codex".to_string(),
                display_name: "Codex".to_string(),
                enabled: true,
                poll_interval_secs: 180,
                auth_path: None,
            }
            .builtin_platform(),
            Some(BuiltinPlatform::Codex)
        );
        assert_eq!(
            BuiltinPlatform::Glm.create_config("glm".to_string()).builtin_platform(),
            Some(BuiltinPlatform::Glm)
        );
        let command = ProviderConfig::Command {
            id: "cli".to_string(),
            display_name: "CLI".to_string(),
            enabled: true,
            poll_interval_secs: 60,
            program: "echo".to_string(),
            args: Vec::new(),
        };
        assert_eq!(command.builtin_platform(), None);
        let http = ProviderConfig::Http {
            id: "http".to_string(),
            display_name: "HTTP".to_string(),
            enabled: true,
            poll_interval_secs: 60,
            url: "https://example.com".to_string(),
            headers: HashMap::new(),
            used_percent_path: "used".to_string(),
            reset_at_path: None,
        };
        assert_eq!(http.builtin_platform(), None);
    }

    #[test]
    fn available_builtin_platforms_filter_single_instance_dynamically() {
        let mut providers = AppConfig::default().providers;
        let available = BuiltinPlatform::available_for(&providers);
        assert_eq!(available.len(), 8);
        assert!(!available.contains(&BuiltinPlatform::Codex));
        assert!(!available.contains(&BuiltinPlatform::Agy));
        assert!(!available.contains(&BuiltinPlatform::OpenCode));
        assert!(available.contains(&BuiltinPlatform::Glm));
        assert!(available.contains(&BuiltinPlatform::ClaudeCode));

        providers.retain(|p| !matches!(p, ProviderConfig::OpenCode { .. }));
        let available = BuiltinPlatform::available_for(&providers);
        assert_eq!(available.len(), 9);
        assert!(available.contains(&BuiltinPlatform::OpenCode));

        providers.push(BuiltinPlatform::Glm.create_config("glm".to_string()));
        providers.push(BuiltinPlatform::Glm.create_config("glm-2".to_string()));
        let available = BuiltinPlatform::available_for(&providers);
        assert!(available.contains(&BuiltinPlatform::Glm));
    }

    #[test]
    fn single_instance_platform_add_guard_rejects_duplicates() {
        let providers = AppConfig::default().providers;
        for platform in [
            BuiltinPlatform::Codex,
            BuiltinPlatform::Agy,
            BuiltinPlatform::OpenCode,
        ] {
            assert!(!platform.can_add_to(&providers));
            assert!(platform.ensure_addable(&providers).is_err());
        }
        assert!(BuiltinPlatform::Glm.can_add_to(&providers));
        assert!(BuiltinPlatform::Glm.ensure_addable(&providers).is_ok());

        let without_codex: Vec<_> = providers
            .into_iter()
            .filter(|p| !matches!(p, ProviderConfig::Codex { .. }))
            .collect();
        assert!(BuiltinPlatform::Codex.can_add_to(&without_codex));
        assert!(BuiltinPlatform::Codex.ensure_addable(&without_codex).is_ok());
    }
}
