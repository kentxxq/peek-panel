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
    /// 是否显示顶部 "Peek Panel" 标题栏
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
}

#[allow(dead_code)]
impl ProviderConfig {
    pub fn id(&self) -> &str {
        match self {
            Self::Codex { id, .. }
            | Self::Agy { id, .. }
            | Self::OpenCode { id, .. }
            | Self::Command { id, .. }
            | Self::Http { id, .. } => id,
        }
    }

    pub fn display_name(&self) -> &str {
        match self {
            Self::Codex { display_name, .. }
            | Self::Agy { display_name, .. }
            | Self::OpenCode { display_name, .. }
            | Self::Command { display_name, .. }
            | Self::Http { display_name, .. } => display_name,
        }
    }

    pub fn kind_label(&self) -> &'static str {
        match self {
            Self::Codex { .. } => "Codex",
            Self::Agy { .. } => "Antigravity",
            Self::OpenCode { .. } => "OpenCode",
            Self::Command { .. } => "CLI",
            Self::Http { .. } => "HTTP",
        }
    }

    pub fn enabled(&self) -> bool {
        match self {
            Self::Codex { enabled, .. }
            | Self::Agy { enabled, .. }
            | Self::OpenCode { enabled, .. }
            | Self::Command { enabled, .. }
            | Self::Http { enabled, .. } => *enabled,
        }
    }

    pub fn set_enabled(&mut self, value: bool) {
        match self {
            Self::Codex { enabled, .. }
            | Self::Agy { enabled, .. }
            | Self::OpenCode { enabled, .. }
            | Self::Command { enabled, .. }
            | Self::Http { enabled, .. } => *enabled = value,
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
    pub market: super::market::MarketConfig,
    #[serde(default)]
    pub novel: super::novel::NovelConfig,
    #[serde(default)]
    pub custom: super::custom::CustomConfig,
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
            market: Default::default(),
            novel: Default::default(),
            custom: Default::default(),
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
}
