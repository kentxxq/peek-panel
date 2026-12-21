use serde::{Deserialize, Serialize};

/// 主展示指标选择模式
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryMetricMode {
    /// 优先展示各数据源已用比例最高的窗口（默认）
    #[default]
    Highest,
    /// 优先展示各数据源的 5h 窗口（无 5h 窗口时回退至最高值）
    FiveHour,
}

/// 数据源运行状态
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderStatus {
    Ok,
    AuthMissing,
    RateLimited,
    Error(String),
}

/// 单个额度窗口或模型桶指标
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaWindow {
    /// 窗口唯一标识（如 "5h"、"7d"、"gemini-pro"）
    pub id: String,
    /// 展示标签
    pub label: String,
    /// 已使用百分比（0.0..=100.0）
    pub used_percent: f32,
    /// 剩余百分比（0.0..=100.0）
    pub remaining_percent: f32,
    /// 重置时间（Unix 秒时间戳）
    pub reset_at: Option<i64>,
    /// 展开态附加指标文本（如 Token / 费用）
    pub subtitle: Option<String>,
    /// 窗口周期时长（分钟，如 5h=300、7d=10080）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,
}

impl QuotaWindow {
    /// 根据剩余比例（0.0..=1.0）构造额度窗口
    pub fn from_remaining_fraction(
        id: impl Into<String>,
        label: impl Into<String>,
        remaining_fraction: f32,
        reset_at: Option<i64>,
        subtitle: Option<String>,
    ) -> Self {
        let clamped = remaining_fraction.clamp(0.0, 1.0);
        let remaining_percent = clamped * 100.0;
        let used_percent = (1.0 - clamped) * 100.0;
        Self {
            id: id.into(),
            label: label.into(),
            used_percent,
            remaining_percent,
            reset_at,
            subtitle,
            window_minutes: None,
        }
    }

    /// 根据已使用百分比（0.0..=100.0）构造额度窗口
    pub fn from_used_percent(
        id: impl Into<String>,
        label: impl Into<String>,
        used_percent: f32,
        reset_at: Option<i64>,
        subtitle: Option<String>,
    ) -> Self {
        let used = used_percent.clamp(0.0, 100.0);
        Self {
            id: id.into(),
            label: label.into(),
            used_percent: used,
            remaining_percent: 100.0 - used,
            reset_at,
            subtitle,
            window_minutes: None,
        }
    }

    /// 附加结构化窗口周期时长（分钟）
    pub fn with_window_minutes(mut self, window_minutes: Option<u32>) -> Self {
        self.window_minutes = window_minutes;
        self
    }

    /// 判断是否为 5 小时滚动窗口（优先依据结构化时长，缺省按标识/标签兜底）
    pub fn is_five_hour(&self) -> bool {
        if let Some(mins) = self.window_minutes {
            return mins == 300;
        }
        self.id.eq_ignore_ascii_case("5h")
            || self.id.eq_ignore_ascii_case("five_hour")
            || self.label.to_ascii_lowercase().contains("5h")
    }

    /// 判断是否为每周窗口（优先依据结构化时长，缺省按标识/标签兜底）
    #[cfg(target_os = "windows")]
    pub fn is_weekly(&self) -> bool {
        if let Some(mins) = self.window_minutes {
            return mins == 10_080;
        }
        let id = self.id.to_ascii_lowercase();
        let label = self.label.to_ascii_lowercase();
        id == "7d"
            || id == "weekly"
            || id == "week"
            || label.contains("7d")
            || label.contains("weekly")
            || label.contains("week")
            || self.label.contains('周')
    }
}

/// 单个数据源的标准化快照
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct QuotaSnapshot {
    pub provider_id: String,
    pub display_name: String,
    pub status: ProviderStatus,
    /// 任务栏与托盘图标主指标
    pub primary: Option<QuotaWindow>,
    /// Hover 展开态展示的全部窗口/模型明细
    pub windows: Vec<QuotaWindow>,
    /// 订阅套餐类型展示标签（如 "Plus"、"Pro"、"Go"），无法获取时为 None
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// 最后更新时间（Unix 秒）
    pub updated_at: i64,
}

impl QuotaSnapshot {
    pub fn error(
        provider_id: impl Into<String>,
        display_name: impl Into<String>,
        status: ProviderStatus,
    ) -> Self {
        Self {
            provider_id: provider_id.into(),
            display_name: display_name.into(),
            status,
            primary: None,
            windows: Vec::new(),
            plan: None,
            updated_at: chrono::Utc::now().timestamp(),
        }
    }

    /// 按展示策略选取代表窗口（多 5h 窗口取最紧绷者，无 5h 窗口则优雅回退至最高值）
    pub fn select_primary(&self, mode: PrimaryMetricMode) -> Option<&QuotaWindow> {
        match mode {
            PrimaryMetricMode::Highest => {
                max_used_window(self.windows.iter()).or(self.primary.as_ref())
            }
            PrimaryMetricMode::FiveHour => {
                max_used_window(self.windows.iter().filter(|w| w.is_five_hour()))
                    .or_else(|| max_used_window(self.windows.iter()))
                    .or(self.primary.as_ref())
            }
        }
    }

    /// 任务栏样式取值：单指标优先 5h，其次周，再最高；双指标需 5h 与周同时存在，缺一简化为单层
    #[cfg(target_os = "windows")]
    pub fn select_taskbar_metrics(&self) -> TaskbarMetricSelection<'_> {
        fn pick(
            snap: &QuotaSnapshot,
            pred: impl Fn(&QuotaWindow) -> bool + Copy,
        ) -> Option<&QuotaWindow> {
            max_used_window(snap.windows.iter().filter(|w| pred(w)))
                .or_else(|| snap.primary.as_ref().filter(|w| pred(w)))
        }
        let five = pick(self, QuotaWindow::is_five_hour);
        let weekly = pick(self, QuotaWindow::is_weekly);
        let (primary, secondary) = match (five, weekly) {
            (Some(f), Some(w)) => (Some(f), Some(w)),
            (Some(f), None) => (Some(f), None),
            (None, Some(w)) => (Some(w), None),
            (None, None) => (pick(self, |_| true), None),
        };
        let primary_label = match primary {
            Some(w) if w.is_five_hour() => "5h",
            Some(w) if w.is_weekly() => "7d",
            _ => "",
        };
        TaskbarMetricSelection {
            primary,
            secondary,
            primary_label,
        }
    }
}

/// 任务栏 Token 指标选择结果
#[cfg(target_os = "windows")]
#[derive(Clone, Copy, Debug)]
pub struct TaskbarMetricSelection<'a> {
    pub primary: Option<&'a QuotaWindow>,
    pub secondary: Option<&'a QuotaWindow>,
    pub primary_label: &'static str,
}

fn max_used_window<'a>(iter: impl Iterator<Item = &'a QuotaWindow>) -> Option<&'a QuotaWindow> {
    let mut best: Option<&'a QuotaWindow> = None;
    for win in iter {
        match best {
            None => best = Some(win),
            // 仅严格大于时替换，使同值（如全为 0%）稳定保持窗口出现顺序的首项
            Some(cur) if win.used_percent > cur.used_percent => best = Some(win),
            _ => {}
        }
    }
    best
}

/// 贴边方向（类似 QQ 靠边吸附）
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DockEdge {
    None,
    Left,
    Right,
    Top,
}

/// 主展板当前展示形态
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoardDisplayState {
    /// 贴边收起态（仅露出细小边条）
    DockedEdge,
    /// 展开态（显示全部模型/窗口与重置倒计时）
    Expanded,
}

/// 格式化订阅套餐类型展示标签（规范化常见值并安全截断至最多 16 字符）
pub fn format_plan_tag(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let known = match lower.as_str() {
        "plus" => Some("Plus"),
        "pro" => Some("Pro"),
        "ultra" => Some("Ultra"),
        "free" => Some("Free"),
        "team" => Some("Team"),
        "teams" => Some("Teams"),
        "enterprise" => Some("Enterprise"),
        "edu" => Some("Edu"),
        "go" => Some("Go"),
        "go_plus" | "go-plus" => Some("Go Plus"),
        "go_teams" | "go-teams" => Some("Go Teams"),
        _ => None,
    };
    let formatted = if let Some(value) = known {
        value.to_string()
    } else {
        let mut parts = Vec::new();
        for token in trimmed.split(|c: char| c == '_' || c == '-' || c.is_whitespace()) {
            if token.is_empty() {
                continue;
            }
            // 保留短全大写缩写（如 API / MAX）
            let is_short_upper = token.chars().count() <= 3
                && token.chars().any(|c| c.is_ascii_uppercase())
                && token
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
            if is_short_upper {
                parts.push(token.to_string());
            } else {
                let mut chars = token.chars();
                if let Some(first) = chars.next() {
                    let mut part = first.to_uppercase().to_string();
                    part.extend(chars.flat_map(|c| c.to_lowercase()));
                    parts.push(part);
                }
            }
        }
        if parts.is_empty() {
            return None;
        }
        parts.join(" ")
    };
    Some(formatted.chars().take(16).collect::<String>().trim_end().to_string())
}

/// 格式化重置倒计时（如 "2h 15m" / "45m"）
pub fn format_reset_countdown(reset_at: Option<i64>) -> Option<String> {
    let ts = reset_at?;
    let now = chrono::Utc::now().timestamp();
    let diff = ts - now;
    if diff <= 0 {
        return Some(crate::tr!("common.reset_done").into_owned());
    }
    let days = diff / 86_400;
    let hours = (diff % 86_400) / 3_600;
    let mins = (diff % 3_600) / 60;
    if days > 0 {
        Some(format!("{}d {}h", days, hours))
    } else if hours > 0 {
        Some(format!("{}h {}m", hours, mins))
    } else {
        Some(format!("{}m", mins.max(1)))
    }
}
