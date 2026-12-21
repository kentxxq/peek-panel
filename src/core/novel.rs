//! 小说阅读领域逻辑：文本编码识别、自然断句分页、阅读进度持久化与全局快捷键解析。

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const MAX_NOVEL_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub const PAGE_CHARS_MIN: usize = 8;
pub const PAGE_CHARS_MAX: usize = 200;
pub const PAGE_CHARS_DEFAULT: usize = 24;
pub const AUTO_TURN_SECS_MIN: u64 = 2;
pub const AUTO_TURN_SECS_MAX: u64 = 120;
pub const AUTO_TURN_SECS_DEFAULT: u64 = 10;
pub const PROGRESS_SAVE_DEBOUNCE: Duration = Duration::from_secs(2);
pub const DEFAULT_PREV_HOTKEY: &str = "Alt+-";
pub const DEFAULT_NEXT_HOTKEY: &str = "Alt++";
pub const TASKBAR_WIDTH_MIN: u32 = 120;
pub const TASKBAR_WIDTH_MAX: u32 = 800;
pub const TASKBAR_WIDTH_DEFAULT: u32 = 260;
pub const TASKBAR_LINES_MIN: u8 = 1;
pub const TASKBAR_LINES_MAX: u8 = 3;
pub const TASKBAR_LINES_DEFAULT: u8 = 2;
pub const TASKBAR_FONT_MIN: u8 = 8;
pub const TASKBAR_FONT_DEFAULT: u8 = 12;
#[cfg(target_os = "windows")]
pub const NOVEL_CANDIDATE_MAX_CHARS: usize = 512;

/// 任务栏小说宽度模式
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NovelTaskbarWidthMode {
    /// 默认：占满剩余任务栏安全空间
    #[default]
    Remaining,
    /// 自定义固定宽度（逻辑像素）
    Custom,
}

/// 指定任务栏行数下允许的最大字体大小（逻辑像素）
pub fn max_font_size_for_lines(lines: u8) -> u8 {
    match lines {
        1 => 22,
        2 => 16,
        3 => 11,
        _ => 16,
    }
}

fn default_true() -> bool {
    true
}

fn default_page_chars() -> usize {
    PAGE_CHARS_DEFAULT
}

fn default_auto_turn_secs() -> u64 {
    AUTO_TURN_SECS_DEFAULT
}

fn default_prev_hotkey() -> String {
    DEFAULT_PREV_HOTKEY.to_string()
}

fn default_next_hotkey() -> String {
    DEFAULT_NEXT_HOTKEY.to_string()
}

fn default_taskbar_width_px() -> u32 {
    TASKBAR_WIDTH_DEFAULT
}

fn default_taskbar_lines() -> u8 {
    TASKBAR_LINES_DEFAULT
}

fn default_taskbar_font_size() -> u8 {
    TASKBAR_FONT_DEFAULT
}

/// 小说阅读配置（`[novel]`），缺省关闭且所有字段缺省兼容旧配置
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NovelConfig {
    pub enabled: bool,
    /// 本地 `.txt` 文件路径
    pub path: String,
    #[serde(default = "default_true")]
    pub show_in_panel: bool,
    #[serde(default = "default_true")]
    pub show_in_taskbar: bool,
    #[serde(default = "default_page_chars")]
    pub page_chars: usize,
    #[serde(default)]
    pub auto_turn: bool,
    #[serde(default = "default_auto_turn_secs")]
    pub auto_turn_secs: u64,
    #[serde(default = "default_prev_hotkey")]
    pub prev_hotkey: String,
    #[serde(default = "default_next_hotkey")]
    pub next_hotkey: String,
    #[serde(default)]
    pub taskbar_width_mode: NovelTaskbarWidthMode,
    #[serde(default = "default_taskbar_width_px")]
    pub taskbar_width_px: u32,
    #[serde(default = "default_taskbar_lines")]
    pub taskbar_lines: u8,
    #[serde(default = "default_taskbar_font_size")]
    pub taskbar_font_size: u8,
}

impl Default for NovelConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            path: String::new(),
            show_in_panel: true,
            show_in_taskbar: true,
            page_chars: PAGE_CHARS_DEFAULT,
            auto_turn: false,
            auto_turn_secs: AUTO_TURN_SECS_DEFAULT,
            prev_hotkey: DEFAULT_PREV_HOTKEY.to_string(),
            next_hotkey: DEFAULT_NEXT_HOTKEY.to_string(),
            taskbar_width_mode: NovelTaskbarWidthMode::Remaining,
            taskbar_width_px: TASKBAR_WIDTH_DEFAULT,
            taskbar_lines: TASKBAR_LINES_DEFAULT,
            taskbar_font_size: TASKBAR_FONT_DEFAULT,
        }
    }
}

impl NovelConfig {
    pub fn clamped_page_chars(&self) -> usize {
        self.page_chars.clamp(PAGE_CHARS_MIN, PAGE_CHARS_MAX)
    }

    pub fn clamped_auto_turn_secs(&self) -> u64 {
        self.auto_turn_secs
            .clamp(AUTO_TURN_SECS_MIN, AUTO_TURN_SECS_MAX)
    }

    pub fn clamped_taskbar_width_px(&self) -> u32 {
        self.taskbar_width_px
            .clamp(TASKBAR_WIDTH_MIN, TASKBAR_WIDTH_MAX)
    }

    pub fn clamped_taskbar_lines(&self) -> u8 {
        self.taskbar_lines
            .clamp(TASKBAR_LINES_MIN, TASKBAR_LINES_MAX)
    }

    pub fn clamped_taskbar_font_size(&self) -> u8 {
        self.taskbar_font_size.clamp(
            TASKBAR_FONT_MIN,
            max_font_size_for_lines(self.clamped_taskbar_lines()),
        )
    }

    /// 切换任务栏行数并在当前字号超限时自动向下钳制
    pub fn set_taskbar_lines(&mut self, lines: u8) {
        self.taskbar_lines = lines.clamp(TASKBAR_LINES_MIN, TASKBAR_LINES_MAX);
        self.taskbar_font_size = self.clamped_taskbar_font_size();
    }

    /// 规范化任务栏排版相关字段（用于设置变更持久化前统一钳制）
    pub fn clamp_taskbar_layout(&mut self) {
        self.taskbar_width_px = self.clamped_taskbar_width_px();
        self.taskbar_lines = self.clamped_taskbar_lines();
        self.taskbar_font_size = self.clamped_taskbar_font_size();
    }
}

/// 是否启用由任务栏实测 fitted_chars 驱动的分页（仅 Windows 且任务栏开启时）
pub fn use_taskbar_fit(cfg: &NovelConfig) -> bool {
    cfg!(target_os = "windows") && cfg.enabled && cfg.show_in_taskbar
}

/// 规范连续空白为单个 ASCII 空格并去除首尾空白，保留自然文本与标点
pub fn normalize_novel_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

/// 常用无冲突预设快捷键组合（上一页 / 下一页）
pub const HOTKEY_PRESETS: [(&str, &str); 4] = [
    ("Alt+-", "Alt++"),
    ("Alt+[", "Alt+]"),
    ("Alt+,", "Alt+."),
    ("Ctrl+Alt+Left", "Ctrl+Alt+Right"),
];

/// 小说文件读取与解码错误（返回已本地化文本，便于 UI 透传）
pub fn decode_novel_bytes(bytes: &[u8]) -> Result<String, String> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Ok(encoding_rs::UTF_8.decode(bytes).0.into_owned());
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        return Ok(encoding_rs::UTF_16LE.decode(bytes).0.into_owned());
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Ok(encoding_rs::UTF_16BE.decode(bytes).0.into_owned());
    }
    if let Ok(strict) = std::str::from_utf8(bytes) {
        return Ok(strict.to_string());
    }
    Ok(encoding_rs::GB18030.decode(bytes).0.into_owned())
}

pub fn load_novel_file(path: &Path) -> Result<String, String> {
    let meta = fs::metadata(path).map_err(|err| {
        crate::tr!(
            "novel.error.open_failed",
            error = err.to_string()
        )
        .into_owned()
    })?;
    if meta.len() > MAX_NOVEL_FILE_BYTES {
        return Err(crate::tr!(
            "novel.error.too_large",
            limit = (MAX_NOVEL_FILE_BYTES / (1024 * 1024)).to_string()
        )
        .into_owned());
    }
    let bytes = fs::read(path).map_err(|err| {
        crate::tr!(
            "novel.error.open_failed",
            error = err.to_string()
        )
        .into_owned()
    })?;
    decode_novel_bytes(&bytes)
}

/// 规范化图书路径作为进度 JSON 的键（尽量 canonicalize，Windows 下忽略大小写）
pub fn normalize_book_path(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let raw = resolved.to_string_lossy().to_string();
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_string();
    #[cfg(target_os = "windows")]
    {
        raw.to_lowercase()
    }
    #[cfg(not(target_os = "windows"))]
    {
        raw
    }
}

/// 单本书的阅读进度记录（按字符偏移量 + 翻页历史栈）
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NovelProgressEntry {
    #[serde(default)]
    pub char_offset: usize,
    #[serde(default)]
    pub history: Vec<usize>,
}

/// 多本书独立进度 JSON 持久化（与 config.toml 同级的 novel-progress.json）
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NovelProgressStore {
    #[serde(default)]
    pub books: HashMap<String, NovelProgressEntry>,
}

impl NovelProgressStore {
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Self>(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let raw = serde_json::to_string_pretty(self).map_err(|err| err.to_string())?;
        fs::write(path, raw).map_err(|err| err.to_string())
    }
}

/// 当前页快照
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NovelPage {
    pub start: usize,
    pub end: usize,
    pub text: String,
    pub total_chars: usize,
    pub has_prev: bool,
    pub has_next: bool,
}

/// 供 UI 与平台壳层读取的小说展示视图
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NovelView {
    pub enabled: bool,
    pub show_in_panel: bool,
    pub show_in_taskbar: bool,
    pub path: String,
    pub error: Option<String>,
    pub text: String,
    pub char_offset: usize,
    pub total_chars: usize,
    pub has_prev: bool,
    pub has_next: bool,
    pub page_chars: usize,
    pub auto_turn: bool,
    pub auto_turn_secs: u64,
    pub prev_hotkey: String,
    pub next_hotkey: String,
}

impl NovelView {
    /// 是否应在指定入口显示（`taskbar = false` 表示桌面面板/悬停卡片）
    pub fn visible_text(&self, taskbar: bool) -> Option<&str> {
        let visible = self.enabled && if taskbar { self.show_in_taskbar } else { self.show_in_panel };
        (visible && !self.text.is_empty()).then_some(self.text.as_str())
    }
}

pub(crate) fn char_len(text: &str) -> usize {
    text.chars().count()
}

fn is_natural_break(ch: char) -> bool {
    matches!(
        ch,
        '\n' | '。' | '！' | '？' | '!' | '?' | '；' | ';' | '，' | ',' | '…' | '.' | '"' | '”' | '」' | '』'
    )
}

/// 在 `[start, start + page_chars)` 内靠近末尾的自然断句位置切页，避免截断句子
pub fn page_end_index(chars: &[char], start: usize, page_chars: usize) -> usize {
    let total = chars.len();
    if start >= total {
        return total;
    }
    let page_chars = page_chars.max(1);
    let mut max_end = (start + page_chars).min(total);
    if max_end >= total {
        return total;
    }
    let floor = start + (page_chars / 3).max(1);
    for idx in (floor..max_end).rev() {
        if is_natural_break(chars[idx]) {
            max_end = idx + 1;
            break;
        }
    }
    max_end.max(start + 1)
}

fn previous_start_from_chars(chars: &[char], current_start: usize, page_chars: usize) -> usize {
    if current_start == 0 {
        return 0;
    }
    let raw = current_start.saturating_sub(page_chars.max(1));
    let floor = raw;
    // 优先回退到区间开头之后的第一个自然断点，否则直接回退一页
    for idx in floor..current_start {
        if idx > 0 && is_natural_break(chars[idx - 1]) {
            return idx;
        }
    }
    floor
}

/// 按字符偏移与每页字数计算当前页（不持有历史栈）
pub fn page_at(text: &str, offset: usize, page_chars: usize) -> NovelPage {
    let chars: Vec<char> = text.chars().collect();
    let total = chars.len();
    let page_chars = page_chars.max(1);
    let start = offset.min(total);
    if start >= total {
        return NovelPage {
            start: total,
            end: total,
            text: String::new(),
            total_chars: total,
            has_prev: total > 0,
            has_next: false,
        };
    }
    let end = page_end_index(&chars, start, page_chars);
    let previous_exists = start > 0;
    NovelPage {
        start,
        end,
        text: chars[start..end].iter().collect(),
        total_chars: total,
        has_prev: previous_exists,
        has_next: end < total,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TaskbarLayoutPrefs {
    width_mode: NovelTaskbarWidthMode,
    width_px: u32,
    lines: u8,
    font_size: u8,
    show_in_taskbar: bool,
    enabled: bool,
}

impl TaskbarLayoutPrefs {
    fn from_config(cfg: &NovelConfig) -> Self {
        Self {
            width_mode: cfg.taskbar_width_mode,
            width_px: cfg.clamped_taskbar_width_px(),
            lines: cfg.clamped_taskbar_lines(),
            font_size: cfg.clamped_taskbar_font_size(),
            show_in_taskbar: cfg.show_in_taskbar,
            enabled: cfg.enabled,
        }
    }
}

/// 小说阅读器运行时状态（保存在 SnapshotStore 中，跨线程共享）
pub struct NovelReader {
    progress_file: PathBuf,
    progress: NovelProgressStore,
    configured_path: String,
    book_key: Option<String>,
    content: String,
    total_chars: usize,
    page_chars: usize,
    char_offset: usize,
    history: Vec<usize>,
    taskbar_fits: HashMap<usize, usize>,
    taskbar_prefs: Option<TaskbarLayoutPrefs>,
    load_error: Option<String>,
    dirty: bool,
    last_dirty: Option<Instant>,
}

impl NovelReader {
    pub fn new(progress_file: PathBuf) -> Self {
        let progress = NovelProgressStore::load(&progress_file);
        Self {
            progress_file,
            progress,
            configured_path: String::new(),
            book_key: None,
            content: String::new(),
            total_chars: 0,
            page_chars: PAGE_CHARS_DEFAULT,
            char_offset: 0,
            history: Vec::new(),
            taskbar_fits: HashMap::new(),
            taskbar_prefs: None,
            load_error: None,
            dirty: false,
            last_dirty: None,
        }
    }

    pub fn apply_config(&mut self, cfg: &NovelConfig) {
        let next_prefs = TaskbarLayoutPrefs::from_config(cfg);
        if self.taskbar_prefs != Some(next_prefs) {
            self.taskbar_fits.clear();
            self.taskbar_prefs = Some(next_prefs);
        }
        let next_page_chars = cfg.clamped_page_chars();
        let page_chars_changed = self.page_chars != next_page_chars;
        if page_chars_changed {
            self.page_chars = next_page_chars;
            // 修改每页字数时保留字符偏移，仅重置旧分页边界历史
            if self.total_chars > 0 {
                self.char_offset = self.char_offset.min(self.total_chars);
                if self.char_offset >= self.total_chars {
                    self.char_offset = self.char_offset.saturating_sub(1);
                }
                self.history.clear();
            }
        }
        let normalized = if cfg.path.trim().is_empty() {
            String::new()
        } else {
            normalize_book_path(Path::new(cfg.path.trim()))
        };
        let path_changed = normalized != self.configured_path;
        if path_changed {
            let _ = self.flush();
            self.configured_path = normalized;
            self.load_configured_book(cfg.path.trim());
        }
    }

    fn load_configured_book(&mut self, raw_path: &str) {
        self.content.clear();
        self.total_chars = 0;
        self.char_offset = 0;
        self.history.clear();
        self.taskbar_fits.clear();
        self.load_error = None;
        if raw_path.is_empty() {
            self.book_key = None;
            return;
        }
        let normalized = normalize_book_path(Path::new(raw_path));
        self.book_key = Some(normalized.clone());
        match load_novel_file(Path::new(raw_path)) {
            Ok(raw_text) => {
                let text = normalize_novel_whitespace(&raw_text);
                let chars = char_len(&text);
                self.content = text;
                self.total_chars = chars;
                if let Some(entry) = self.progress.books.get(&normalized) {
                    self.char_offset = entry.char_offset.min(chars.saturating_sub(1));
                    self.history = entry
                        .history
                        .iter()
                        .copied()
                        .filter(|&offset| offset < self.char_offset)
                        .collect();
                }
            }
            Err(err) => {
                self.load_error = Some(err);
            }
        }
    }

    /// 返回从当前 char_offset 起最多 max_chars 字的候选文本（内容已在加载时规范连续空白）
    #[cfg(any(target_os = "windows", test))]
    pub fn candidate_slice(&self, max_chars: usize) -> Option<(usize, String)> {
        if max_chars == 0 || self.total_chars == 0 {
            return None;
        }
        let offset = self.char_offset.min(self.total_chars);
        if offset >= self.total_chars {
            return None;
        }
        let text: String = self
            .content
            .chars()
            .skip(offset)
            .take(max_chars)
            .collect();
        if text.is_empty() {
            None
        } else {
            Some((offset, text))
        }
    }

    /// 任务栏上报当前页精确放下的字符数；仅当当前偏移对应的适配值变化时返回 true
    #[cfg(any(target_os = "windows", test))]
    pub fn report_taskbar_fit(&mut self, char_offset: usize, fitted_chars: usize) -> bool {
        if fitted_chars == 0 || self.total_chars == 0 || char_offset >= self.total_chars {
            return false;
        }
        let clamped = fitted_chars.min(self.total_chars - char_offset).max(1);
        let is_current = char_offset == self.char_offset;
        let previous_for_offset = self.taskbar_fits.get(&char_offset).copied();
        if previous_for_offset == Some(clamped) {
            return false;
        }
        if self.taskbar_fits.len() >= 4096 {
            let current_fit = self.taskbar_fits.get(&self.char_offset).copied();
            self.taskbar_fits.clear();
            if let Some(fit) = current_fit {
                self.taskbar_fits.insert(self.char_offset, fit);
            }
        }
        self.taskbar_fits.insert(char_offset, clamped);
        is_current
    }

    pub fn view(&self, cfg: &NovelConfig) -> NovelView {
        let page = self.current_page_with_fit(use_taskbar_fit(cfg));
        let mut error = self.load_error.clone();
        if error.is_none() && !cfg.path.trim().is_empty() && self.content.is_empty() {
            error = Some(crate::tr!("novel.error.empty").into_owned());
        }
        NovelView {
            enabled: cfg.enabled,
            show_in_panel: cfg.show_in_panel,
            show_in_taskbar: cfg.show_in_taskbar,
            path: cfg.path.clone(),
            error,
            text: page.text,
            char_offset: page.start,
            total_chars: page.total_chars,
            has_prev: page.has_prev,
            has_next: page.has_next,
            page_chars: self.page_chars,
            auto_turn: cfg.auto_turn,
            auto_turn_secs: cfg.clamped_auto_turn_secs(),
            prev_hotkey: cfg.prev_hotkey.clone(),
            next_hotkey: cfg.next_hotkey.clone(),
        }
    }

    #[cfg(test)]
    pub fn current_page(&self) -> NovelPage {
        self.current_page_with_fit(false)
    }

    pub fn current_page_with_fit(&self, use_fit: bool) -> NovelPage {
        if use_fit
            && let Some(&fitted) = self.taskbar_fits.get(&self.char_offset)
            && fitted > 0
            && self.char_offset < self.total_chars
        {
            let total = self.total_chars;
            let start = self.char_offset;
            let end = (start + fitted).min(total);
            let text: String = self
                .content
                .chars()
                .skip(start)
                .take(end - start)
                .collect();
            return NovelPage {
                start,
                end,
                text,
                total_chars: total,
                has_prev: start > 0,
                has_next: end < total,
            };
        }
        page_at(&self.content, self.char_offset, self.page_chars)
    }

    #[cfg(test)]
    pub fn next_page(&mut self) -> bool {
        self.next_page_with_fit(false)
    }

    pub fn next_page_with_fit(&mut self, use_fit: bool) -> bool {
        let page = self.current_page_with_fit(use_fit);
        if !page.has_next || page.end >= page.total_chars {
            return false;
        }
        self.history.push(self.char_offset);
        self.char_offset = page.end;
        self.mark_dirty();
        true
    }

    pub fn prev_page(&mut self) -> bool {
        if self.char_offset == 0 {
            return false;
        }
        let next = if let Some(prev) = self.history.pop() {
            prev.min(self.total_chars.saturating_sub(1))
        } else {
            let chars: Vec<char> = self.content.chars().collect();
            previous_start_from_chars(&chars, self.char_offset, self.page_chars)
        };
        if next == self.char_offset {
            return false;
        }
        self.char_offset = next;
        self.mark_dirty();
        true
    }

    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.last_dirty = Some(Instant::now());
    }

    pub fn flush_if_due(&mut self) -> bool {
        let due = self
            .last_dirty
            .is_some_and(|t| t.elapsed() >= PROGRESS_SAVE_DEBOUNCE);
        if self.dirty && due {
            let _ = self.flush();
            return true;
        }
        false
    }

    pub fn flush(&mut self) -> Result<(), String> {
        if !self.dirty {
            return Ok(());
        }
        if let Some(key) = self.book_key.clone() {
            self.progress.books.insert(
                key,
                NovelProgressEntry {
                    char_offset: self.char_offset,
                    history: self.history.clone(),
                },
            );
        }
        let result = self.progress.save(&self.progress_file);
        if result.is_ok() {
            self.dirty = false;
            self.last_dirty = None;
        }
        result
    }

    /// 测试入口：直接写入指定进度文件路径（不依赖全局配置目录）
    #[cfg(test)]
    pub fn with_progress_for_test(progress_file: PathBuf) -> Self {
        Self::new(progress_file)
    }
}

/// 快捷键按键语义（跨平台解析结果）
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HotkeyKey {
    OemMinus,
    NumpadSubtract,
    OemPlus,
    NumpadAdd,
    BracketLeft,
    BracketRight,
    Comma,
    Period,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    ArrowDown,
    Char(char),
}

/// 解析后的全局快捷键定义（一个组合可能映射到主键盘 + 小键盘多个按键）
#[cfg(any(target_os = "windows", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyDefinition {
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub win: bool,
    pub keys: Vec<HotkeyKey>,
}

#[cfg(any(target_os = "windows", test))]
impl HotkeyDefinition {
    pub fn modifiers_bits(&self) -> u32 {
        let mut bits = 0u32;
        if self.alt {
            bits |= 1;
        }
        if self.ctrl {
            bits |= 2;
        }
        if self.shift {
            bits |= 4;
        }
        if self.win {
            bits |= 8;
        }
        bits
    }
}

/// 解析 `Alt+-`、`Alt++`、`Ctrl+Alt+Left`、`Alt+[` 等快捷键字符串
#[cfg(any(target_os = "windows", test))]
pub fn parse_hotkey(spec: &str) -> Result<HotkeyDefinition, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(crate::tr!("novel.error.hotkey_invalid", hotkey = spec).into_owned());
    }
    let mut rest = trimmed.to_string();
    let (mut alt, mut ctrl, mut shift, mut win) = (false, false, false, false);
    loop {
        let lower = rest.to_ascii_lowercase();
        if let Some(next) = lower.strip_prefix("alt+") {
            alt = true;
            rest = rest[rest.len() - next.len()..].to_string();
        } else if let Some(next) = lower.strip_prefix("ctrl+").or_else(|| lower.strip_prefix("control+")) {
            ctrl = true;
            rest = rest[rest.len() - next.len()..].to_string();
        } else if let Some(next) = lower.strip_prefix("shift+") {
            shift = true;
            rest = rest[rest.len() - next.len()..].to_string();
        } else if let Some(next) = lower.strip_prefix("win+") {
            win = true;
            rest = rest[rest.len() - next.len()..].to_string();
        } else {
            break;
        }
    }
    let key_part = rest.trim();
    if key_part.is_empty() {
        return Err(crate::tr!("novel.error.hotkey_invalid", hotkey = spec).into_owned());
    }
    let lower_key = key_part.to_ascii_lowercase();
    let keys = match lower_key.as_str() {
        "+" => vec![HotkeyKey::OemPlus, HotkeyKey::NumpadAdd],
        "-" => vec![HotkeyKey::OemMinus, HotkeyKey::NumpadSubtract],
        "[" => vec![HotkeyKey::BracketLeft],
        "]" => vec![HotkeyKey::BracketRight],
        "," => vec![HotkeyKey::Comma],
        "." => vec![HotkeyKey::Period],
        "left" => vec![HotkeyKey::ArrowLeft],
        "right" => vec![HotkeyKey::ArrowRight],
        "up" => vec![HotkeyKey::ArrowUp],
        "down" => vec![HotkeyKey::ArrowDown],
        "plus" => vec![HotkeyKey::OemPlus, HotkeyKey::NumpadAdd],
        "minus" => vec![HotkeyKey::OemMinus, HotkeyKey::NumpadSubtract],
        _ => {
            let mut chars = key_part.chars();
            let Some(ch) = chars.next() else {
                return Err(crate::tr!("novel.error.hotkey_invalid", hotkey = spec).into_owned());
            };
            if chars.next().is_some() || !ch.is_ascii_alphanumeric() {
                return Err(crate::tr!("novel.error.hotkey_invalid", hotkey = spec).into_owned());
            }
            vec![HotkeyKey::Char(ch.to_ascii_uppercase())]
        }
    };
    let def = HotkeyDefinition {
        alt,
        ctrl,
        shift,
        win,
        keys,
    };
    if def.modifiers_bits() == 0 {
        return Err(crate::tr!("novel.error.hotkey_invalid", hotkey = spec).into_owned());
    }
    Ok(def)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("peek-panel-{prefix}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn decode_utf8_bom_strict_utf8_utf16_and_gb18030() {
        assert_eq!(decode_novel_bytes("\u{feff}你好".as_bytes()).unwrap(), "你好");
        assert_eq!(decode_novel_bytes("hello 中文".as_bytes()).unwrap(), "hello 中文");
        let text = "第一章 测试";
        let mut utf16le = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16le.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(decode_novel_bytes(&utf16le).unwrap(), text);
        let mut utf16be = vec![0xFE, 0xFF];
        for unit in text.encode_utf16() {
            utf16be.extend_from_slice(&unit.to_be_bytes());
        }
        assert_eq!(decode_novel_bytes(&utf16be).unwrap(), text);
        let (gb, _, _) = encoding_rs::GB18030.encode("中文GBK内容");
        assert_eq!(decode_novel_bytes(&gb).unwrap(), "中文GBK内容");
    }

    #[test]
    fn pagination_respects_natural_breaks_and_history() {
        let text = "第一句话。第二句话！第三句话？第四句话……";
        let first = page_at(text, 0, 6);
        assert_eq!(first.text, "第一句话。");
        assert!(first.has_next);
        let mut reader = NovelReader::with_progress_for_test(PathBuf::from("unused.json"));
        reader.configured_path = normalize_book_path(Path::new("book.txt"));
        reader.book_key = Some("book".to_string());
        reader.content = text.to_string();
        reader.total_chars = text.chars().count();
        reader.page_chars = 6;
        assert!(reader.next_page());
        let second = reader.current_page();
        assert_eq!(second.start, first.end);
        assert!(reader.prev_page());
        let back = reader.current_page();
        assert_eq!(back.start, 0);
    }

    #[test]
    fn changing_page_chars_keeps_char_offset() {
        let mut cfg = NovelConfig {
            path: String::new(),
            page_chars: 10,
            ..Default::default()
        };
        let mut reader = NovelReader::with_progress_for_test(PathBuf::from("unused.json"));
        reader.content = "0123456789abcdefghijklmnopqrstuvwxyz".to_string();
        reader.total_chars = 36;
        reader.page_chars = 10;
        reader.char_offset = 10;
        reader.history = vec![0];
        cfg.page_chars = 20;
        reader.apply_config(&cfg);
        assert_eq!(reader.char_offset, 10);
        assert!(reader.history.is_empty());
        assert!(reader.current_page().text.starts_with("abc"));
    }

    #[test]
    fn progress_json_keeps_multiple_books_independently() {
        let dir = temp_dir("novel-progress");
        let progress_path = dir.join("novel-progress.json");
        let book_a = dir.join("a.txt");
        let book_b = dir.join("b.txt");
        fs::write(&book_a, "ABCDEFGHIJKLMNOPQRSTUVWXYZ").unwrap();
        fs::write(&book_b, "abcdefghijklmnopqrstuvwxyz").unwrap();

        let mut store = NovelProgressStore::default();
        store.books.insert(
            normalize_book_path(&book_a),
            NovelProgressEntry {
                char_offset: 5,
                history: vec![0],
            },
        );
        store.books.insert(
            normalize_book_path(&book_b),
            NovelProgressEntry {
                char_offset: 12,
                history: Vec::new(),
            },
        );
        store.save(&progress_path).unwrap();

        let loaded = NovelProgressStore::load(&progress_path);
        assert_eq!(loaded.books[&normalize_book_path(&book_a)].char_offset, 5);
        assert_eq!(loaded.books[&normalize_book_path(&book_b)].char_offset, 12);

        let cfg_a = NovelConfig {
            path: book_a.to_string_lossy().to_string(),
            page_chars: 8,
            ..Default::default()
        };
        let mut reader = NovelReader::with_progress_for_test(progress_path.clone());
        reader.apply_config(&cfg_a);
        assert_eq!(reader.view(&cfg_a).char_offset, 5);

        let cfg_b = NovelConfig {
            path: book_b.to_string_lossy().to_string(),
            ..cfg_a.clone()
        };
        reader.apply_config(&cfg_b);
        assert_eq!(reader.view(&cfg_b).char_offset, 12);

        reader.next_page();
        reader.flush().unwrap();
        let reloaded = NovelProgressStore::load(&progress_path);
        assert_eq!(
            reloaded.books[&normalize_book_path(&book_b)].char_offset,
            20
        );
        assert_eq!(reloaded.books[&normalize_book_path(&book_a)].char_offset, 5);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn novel_config_taskbar_defaults_and_legacy_compat() {
        let default = NovelConfig::default();
        assert_eq!(default.taskbar_width_mode, NovelTaskbarWidthMode::Remaining);
        assert_eq!(default.taskbar_width_px, TASKBAR_WIDTH_DEFAULT);
        assert_eq!(default.taskbar_lines, TASKBAR_LINES_DEFAULT);
        assert_eq!(default.taskbar_font_size, TASKBAR_FONT_DEFAULT);

        // 旧配置缺少任务栏排版字段时自动回落默认值
        let legacy: NovelConfig = toml::from_str(
            r#"
            enabled = true
            path = "book.txt"
            page_chars = 40
            auto_turn_secs = 15
            "#,
        )
        .unwrap();
        assert!(legacy.enabled);
        assert_eq!(legacy.path, "book.txt");
        assert_eq!(legacy.page_chars, 40);
        assert_eq!(legacy.taskbar_width_mode, NovelTaskbarWidthMode::Remaining);
        assert_eq!(legacy.taskbar_width_px, 260);
        assert_eq!(legacy.taskbar_lines, 2);
        assert_eq!(legacy.taskbar_font_size, 12);

        let custom: NovelConfig = toml::from_str(
            r#"
            taskbar_width_mode = "custom"
            taskbar_width_px = 320
            taskbar_lines = 3
            taskbar_font_size = 10
            "#,
        )
        .unwrap();
        assert_eq!(custom.taskbar_width_mode, NovelTaskbarWidthMode::Custom);
        assert_eq!(custom.taskbar_width_px, 320);
        assert_eq!(custom.taskbar_lines, 3);
        assert_eq!(custom.taskbar_font_size, 10);
    }

    #[test]
    fn novel_taskbar_font_limit_follows_lines_and_clamps() {
        assert_eq!(max_font_size_for_lines(1), 22);
        assert_eq!(max_font_size_for_lines(2), 16);
        assert_eq!(max_font_size_for_lines(3), 11);

        let mut cfg = NovelConfig::default();
        cfg.set_taskbar_lines(1);
        cfg.taskbar_font_size = 22;
        assert_eq!(cfg.clamped_taskbar_font_size(), 22);
        cfg.set_taskbar_lines(2);
        assert_eq!(cfg.taskbar_lines, 2);
        assert_eq!(cfg.taskbar_font_size, 16);
        cfg.taskbar_font_size = 16;
        cfg.set_taskbar_lines(3);
        assert_eq!(cfg.taskbar_font_size, 11);
        // 切回更宽松行数不应自动抬升字号
        cfg.set_taskbar_lines(1);
        assert_eq!(cfg.taskbar_font_size, 11);

        cfg.taskbar_font_size = 3;
        assert_eq!(cfg.clamped_taskbar_font_size(), TASKBAR_FONT_MIN);
        cfg.taskbar_width_px = 50;
        cfg.clamp_taskbar_layout();
        assert_eq!(cfg.taskbar_width_px, TASKBAR_WIDTH_MIN);
        cfg.taskbar_width_px = 999;
        cfg.clamp_taskbar_layout();
        assert_eq!(cfg.taskbar_width_px, TASKBAR_WIDTH_MAX);
    }

    #[test]
    fn candidate_slice_normalizes_whitespace_and_respects_offset() {
        let dir = temp_dir("novel-slice");
        let book = dir.join("book.txt");
        fs::write(&book, "第一行  文本\n\n第二段落\t结束").unwrap();
        let mut reader = NovelReader::with_progress_for_test(dir.join("progress.json"));
        let cfg = NovelConfig {
            path: book.to_string_lossy().to_string(),
            ..Default::default()
        };
        reader.apply_config(&cfg);
        let (offset, slice) = reader.candidate_slice(4).unwrap();
        assert_eq!(offset, 0);
        assert_eq!(slice, "第一行 ");
        let (_, full) = reader.candidate_slice(100).unwrap();
        assert_eq!(full, "第一行 文本 第二段落 结束");
        assert!(reader.candidate_slice(0).is_none());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn taskbar_fit_ignored_when_taskbar_or_reader_disabled() {
        let mut reader = NovelReader::with_progress_for_test(PathBuf::from("unused.json"));
        let content = "0123456789abcdefghij";
        reader.content = content.to_string();
        reader.total_chars = content.chars().count();
        reader.page_chars = 5;
        let mut cfg = NovelConfig {
            enabled: true,
            show_in_taskbar: true,
            ..Default::default()
        };
        assert!(reader.report_taskbar_fit(0, 8));
        if cfg!(target_os = "windows") {
            assert_eq!(reader.view(&cfg).text, "01234567");
        } else {
            assert_eq!(reader.view(&cfg).text, "01234");
        }

        cfg.show_in_taskbar = false;
        assert_eq!(reader.view(&cfg).text, "01234");
        cfg.show_in_taskbar = true;
        cfg.enabled = false;
        assert_eq!(reader.view(&cfg).text, "01234");
    }

    #[test]
    fn hotkey_parser_handles_default_and_presets() {
        let prev = parse_hotkey("Alt+-").unwrap();
        assert!(prev.alt && !prev.ctrl);
        assert_eq!(prev.modifiers_bits(), 1);
        assert_eq!(prev.keys, vec![HotkeyKey::OemMinus, HotkeyKey::NumpadSubtract]);

        let next = parse_hotkey("Alt++").unwrap();
        assert_eq!(next.keys, vec![HotkeyKey::OemPlus, HotkeyKey::NumpadAdd]);

        let brackets = parse_hotkey("Alt+[").unwrap();
        assert_eq!(brackets.keys, vec![HotkeyKey::BracketLeft]);
        let ctrl_alt = parse_hotkey("Ctrl+Alt+Left").unwrap();
        assert!(ctrl_alt.ctrl && ctrl_alt.alt);
        assert_eq!(ctrl_alt.keys, vec![HotkeyKey::ArrowLeft]);
        assert!(parse_hotkey("").is_err());
        assert!(parse_hotkey("Alt+").is_err());
        assert!(parse_hotkey("-").is_err());
    }
}
