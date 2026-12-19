//! 打工人组件领域逻辑：上下班/周末/发薪/节假日倒计时、排班日历缓存与今日已赚计算。

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use chrono::{
    DateTime, Datelike, Duration as ChronoDuration, Local, LocalResult, NaiveDate, TimeZone,
    Timelike, Utc,
};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::core::config::AppConfig;
use crate::core::scheduler::SnapshotStore;

pub const WORK_START_DEFAULT_MIN: u16 = 9 * 60;
pub const WORK_END_DEFAULT_MIN: u16 = 18 * 60;
pub const LUNCH_START_DEFAULT_MIN: u16 = 12 * 60;
pub const LUNCH_END_DEFAULT_MIN: u16 = 13 * 60;
pub const PAYDAY_DEFAULT: u8 = 15;
pub const FIXED_WORKDAYS_DEFAULT: f64 = 21.75;
pub const FIXED_WORKDAYS_MAX: f64 = 31.0;
pub const HOLIDAY_CACHE_TTL_SECS: i64 = 7 * 24 * 60 * 60;
pub const HOLIDAY_API_BASE: &str = "https://timor.tech/api/holiday/year/";

/// 倒计时模式（展板与任务栏共用一种）
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkCountdown {
    /// 下班倒计时（默认）
    #[default]
    OffWork,
    /// 距本周最后一个工作日下班
    Weekend,
    /// 距下次发薪日
    Payday,
    /// 距下个节假日
    Holiday,
}

/// 计薪天数除数模式
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkDivisorMode {
    /// 当月实际排班天数（默认，基于国家日历缓存与双休估算）
    #[default]
    Calendar,
    /// 用户固定正小数天数（默认 21.75）
    Fixed,
}

fn default_work_start() -> String {
    format_hhmm(WORK_START_DEFAULT_MIN)
}

fn default_work_end() -> String {
    format_hhmm(WORK_END_DEFAULT_MIN)
}

fn default_lunch_start() -> String {
    format_hhmm(LUNCH_START_DEFAULT_MIN)
}

fn default_lunch_end() -> String {
    format_hhmm(LUNCH_END_DEFAULT_MIN)
}

fn default_lunch_enabled() -> bool {
    true
}

fn default_payday() -> u8 {
    PAYDAY_DEFAULT
}

fn default_fixed_workdays() -> f64 {
    FIXED_WORKDAYS_DEFAULT
}

/// 打工人组件配置（`[work]`），缺省全部关闭并兼容旧配置
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkConfig {
    /// 展板底部显示（默认关闭）
    pub show_in_panel: bool,
    /// Windows 任务栏显示（默认关闭）
    pub show_in_taskbar: bool,
    /// 倒计时模式（默认下班）
    pub countdown: WorkCountdown,
    /// 上班时间（HH:MM，默认 09:00）
    pub work_start: String,
    /// 下班时间（HH:MM，默认 18:00）
    pub work_end: String,
    /// 是否启用午休暂停（默认启用）
    pub lunch_enabled: bool,
    /// 午休开始（HH:MM，默认 12:00）
    pub lunch_start: String,
    /// 午休结束（HH:MM，默认 13:00）
    pub lunch_end: String,
    /// 发薪日（1..=31，默认 15，短月取月末）
    pub payday: u8,
    /// 月薪（选填，默认空；仅本地保存，不上传不写日志）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub salary: Option<f64>,
    /// 独立显示今日已赚（默认关闭，仅展板显示）
    pub show_today_earned: bool,
    /// 计薪天数除数模式（默认国家日历）
    pub divisor_mode: WorkDivisorMode,
    /// 固定计薪天数（正小数，默认 21.75；仅固定模式使用与展示）
    pub fixed_workdays: f64,
}

impl Default for WorkConfig {
    fn default() -> Self {
        Self {
            show_in_panel: false,
            show_in_taskbar: false,
            countdown: WorkCountdown::default(),
            work_start: default_work_start(),
            work_end: default_work_end(),
            lunch_enabled: default_lunch_enabled(),
            lunch_start: default_lunch_start(),
            lunch_end: default_lunch_end(),
            payday: default_payday(),
            salary: None,
            show_today_earned: false,
            divisor_mode: WorkDivisorMode::default(),
            fixed_workdays: default_fixed_workdays(),
        }
    }
}

impl WorkConfig {
    /// 任一展示项启用时才需要拉取/刷新节假日日历
    pub fn is_active(&self) -> bool {
        self.show_in_panel || self.show_in_taskbar || self.earned_visible_on_panel()
    }

    /// 有效月薪（仅接受有限正数）
    pub fn effective_salary(&self) -> Option<f64> {
        self.salary.filter(|value| value.is_finite() && *value > 0.0)
    }

    /// 是否在展板底部展示今日已赚（独立于展板倒计时开关，主动开启且有有效月薪）
    pub fn earned_visible_on_panel(&self) -> bool {
        self.show_today_earned && self.effective_salary().is_some()
    }

    pub fn clamped_payday(&self) -> u8 {
        self.payday.clamp(1, 31)
    }

    pub fn clamped_fixed_workdays(&self) -> f64 {
        if self.fixed_workdays.is_finite()
            && self.fixed_workdays > 0.0
            && self.fixed_workdays <= FIXED_WORKDAYS_MAX
        {
            self.fixed_workdays
        } else {
            FIXED_WORKDAYS_DEFAULT
        }
    }

    pub fn start_minutes(&self) -> u16 {
        parse_hhmm(&self.work_start).unwrap_or(WORK_START_DEFAULT_MIN)
    }

    pub fn end_minutes(&self) -> u16 {
        parse_hhmm(&self.work_end).unwrap_or(WORK_END_DEFAULT_MIN)
    }

    pub fn lunch_start_minutes(&self) -> u16 {
        parse_hhmm(&self.lunch_start).unwrap_or(LUNCH_START_DEFAULT_MIN)
    }

    pub fn lunch_end_minutes(&self) -> u16 {
        parse_hhmm(&self.lunch_end).unwrap_or(LUNCH_END_DEFAULT_MIN)
    }

    fn schedule(&self) -> Schedule {
        Schedule {
            start: self.start_minutes() as i64 * 60,
            end: self.end_minutes() as i64 * 60,
            lunch_start: self.lunch_start_minutes() as i64 * 60,
            lunch_end: self.lunch_end_minutes() as i64 * 60,
            lunch_enabled: self.lunch_enabled,
        }
    }
}

/// 解析 HH:MM 为当日分钟数（00:00..=23:59）
pub fn parse_hhmm(text: &str) -> Option<u16> {
    let text = text.trim();
    let (hour_text, minute_text) = text.split_once(':')?;
    if hour_text.is_empty() || minute_text.is_empty() || minute_text.contains(':') {
        return None;
    }
    if hour_text.len() > 2 || minute_text.len() > 2 {
        return None;
    }
    if !hour_text.chars().all(|c| c.is_ascii_digit())
        || !minute_text.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let hour: u16 = hour_text.parse().ok()?;
    let minute: u16 = minute_text.parse().ok()?;
    if hour > 23 || minute > 59 {
        return None;
    }
    Some(hour * 60 + minute)
}

pub fn format_hhmm(minutes: u16) -> String {
    let minutes = minutes.min(23 * 60 + 59);
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Schedule {
    start: i64,
    end: i64,
    lunch_start: i64,
    lunch_end: i64,
    lunch_enabled: bool,
}

fn overlap(start_a: i64, end_a: i64, start_b: i64, end_b: i64) -> i64 {
    (end_a.min(end_b) - start_a.max(start_b)).max(0)
}

impl Schedule {
    fn effective_total(&self) -> i64 {
        let shift = (self.end - self.start).max(0);
        let lunch = if self.lunch_enabled {
            overlap(self.start, self.end, self.lunch_start, self.lunch_end)
        } else {
            0
        };
        (shift - lunch).max(0)
    }

    /// 当日有效已工作秒数：班前 0、午休暂停、下班封顶
    fn effective_elapsed(&self, now_sec: i64) -> i64 {
        let total = self.effective_total();
        if total <= 0 || self.end <= self.start {
            return 0;
        }
        let current = now_sec.clamp(self.start, self.end);
        let worked = (current - self.start).max(0);
        let lunch = if self.lunch_enabled {
            overlap(self.start, current, self.lunch_start, self.lunch_end)
        } else {
            0
        };
        (worked - lunch).clamp(0, total)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HolidayDay {
    pub holiday: bool,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CachedHolidayYear {
    pub fetched_at: i64,
    #[serde(default)]
    pub days: BTreeMap<String, HolidayDay>,
}

impl CachedHolidayYear {
    fn needs_refresh(&self, now_ts: i64) -> bool {
        if self.fetched_at > now_ts {
            return true;
        }
        let age = now_ts.saturating_sub(self.fetched_at);
        !(0..HOLIDAY_CACHE_TTL_SECS).contains(&age)
    }
}

/// 本地节假日/调休日历缓存（仅包含 API 返回的日期条目，不存储任何薪资信息）
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorkCalendar {
    #[serde(default)]
    pub years: BTreeMap<i32, CachedHolidayYear>,
}

impl WorkCalendar {
    fn holiday_day(&self, date: NaiveDate) -> Option<&HolidayDay> {
        let year = self.years.get(&date.year())?;
        let key = date.format("%Y-%m-%d").to_string();
        year.days.get(&key)
    }

    /// 是否工作日：holiday=false 为补班工作日，holiday=true 为休息日，无缓存按普通双休估算
    pub fn is_workday(&self, date: NaiveDate) -> bool {
        if let Some(day) = self.holiday_day(date) {
            return !day.holiday;
        }
        date.weekday().num_days_from_monday() < 5
    }

    /// 当月实际排班天数（含调休补班并扣除法定休息日）
    pub fn actual_workdays_in_month(&self, year: i32, month: u32) -> u32 {
        let Some(mut date) = NaiveDate::from_ymd_opt(year, month, 1) else {
            return 0;
        };
        let mut count = 0;
        while date.month() == month {
            if self.is_workday(date) {
                count += 1;
            }
            date += ChronoDuration::days(1);
        }
        count
    }

    fn holiday_blocks(&self) -> Vec<HolidayBlock> {
        let mut entries: Vec<(NaiveDate, String)> = Vec::new();
        for year in self.years.values() {
            for (key, day) in &year.days {
                if !day.holiday {
                    continue;
                }
                if let Ok(date) = NaiveDate::parse_from_str(key, "%Y-%m-%d") {
                    entries.push((date, day.name.trim().to_string()));
                }
            }
        }
        entries.sort_by_key(|(date, _)| *date);
        entries.dedup_by(|a, b| a.0 == b.0);

        let mut blocks = Vec::new();
        let mut current: Option<(NaiveDate, NaiveDate, Vec<String>)> = None;
        for (date, name) in entries {
            match current.take() {
                Some((start, end, mut names)) if date == end + ChronoDuration::days(1) => {
                    names.push(name);
                    current = Some((start, date, names));
                }
                Some((start, end, names)) => {
                    blocks.push(HolidayBlock {
                        start,
                        end,
                        name: pick_holiday_name(&names),
                    });
                    current = Some((date, date, vec![name]));
                }
                None => current = Some((date, date, vec![name])),
            }
        }
        if let Some((start, end, names)) = current {
            blocks.push(HolidayBlock {
                start,
                end,
                name: pick_holiday_name(&names),
            });
        }
        blocks
    }
}

#[derive(Clone, Debug)]
struct HolidayBlock {
    start: NaiveDate,
    end: NaiveDate,
    name: String,
}

/// 连续假期优先取出现次数最多的名称，次数相同取最先出现者
fn pick_holiday_name(names: &[String]) -> String {
    let mut best = "";
    let mut best_count = 0usize;
    for name in names {
        if name.is_empty() {
            continue;
        }
        let count = names.iter().filter(|other| *other == name).count();
        if count > best_count {
            best = name.as_str();
            best_count = count;
        }
    }
    best.to_string()
}

/// 节假日缓存路径（与 config.toml 同级，独立 JSON）
pub fn holiday_cache_path() -> PathBuf {
    AppConfig::config_path()
        .parent()
        .map(|dir| dir.join("work-holidays.json"))
        .unwrap_or_else(|| PathBuf::from("work-holidays.json"))
}

pub fn load_calendar(path: &Path) -> WorkCalendar {
    fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str::<WorkCalendar>(&raw).ok())
        .unwrap_or_default()
}

fn save_calendar(path: &Path, calendar: &WorkCalendar) {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(raw) = serde_json::to_string_pretty(calendar) {
        let _ = fs::write(path, raw);
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct WorkSnapshot {
    pub countdown: WorkCountdown,
    pub text: String,
    pub progress_percent: f32,
    pub progress_ratio: f32,
}

fn snapshot(mode: WorkCountdown, text: String, ratio: f64) -> WorkSnapshot {
    let ratio = ratio.clamp(0.0, 1.0);
    WorkSnapshot {
        countdown: mode,
        text,
        progress_percent: (ratio * 100.0) as f32,
        progress_ratio: ratio as f32,
    }
}

fn status_snapshot(mode: WorkCountdown, text: String, ratio: f64) -> WorkSnapshot {
    snapshot(mode, text, ratio)
}

fn seconds_of_day(now: DateTime<Local>) -> i64 {
    now.hour() as i64 * 3600 + now.minute() as i64 * 60 + now.second() as i64
}

fn local_timestamp(date: NaiveDate, minute_of_day: u16) -> i64 {
    let Some(naive) = date.and_hms_opt(
        (minute_of_day / 60) as u32,
        (minute_of_day % 60) as u32,
        0,
    ) else {
        return date.and_hms_opt(0, 0, 0).map_or(0, |dt| dt.and_utc().timestamp());
    };
    match Local.from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt.timestamp(),
        LocalResult::Ambiguous(earliest, _) => earliest.timestamp(),
        LocalResult::None => naive.and_utc().timestamp(),
    }
}

fn format_duration_secs(secs: i64) -> String {
    let total_minutes = ((secs.max(0) + 59) / 60) as u64;
    if total_minutes == 0 {
        return crate::tr!("work.duration.zero").into_owned();
    }
    let days = total_minutes / 1440;
    let hours = (total_minutes % 1440) / 60;
    let minutes = total_minutes % 60;
    if days > 0 {
        if hours > 0 && minutes > 0 {
            crate::tr!(
                "work.duration.days_hours_minutes",
                days = days.to_string(),
                hours = hours.to_string(),
                minutes = minutes.to_string()
            )
            .into_owned()
        } else if hours > 0 {
            crate::tr!(
                "work.duration.days_hours",
                days = days.to_string(),
                hours = hours.to_string()
            )
            .into_owned()
        } else if minutes > 0 {
            crate::tr!(
                "work.duration.days_minutes",
                days = days.to_string(),
                minutes = minutes.to_string()
            )
            .into_owned()
        } else {
            crate::tr!("work.duration.days", days = days.to_string()).into_owned()
        }
    } else if hours > 0 {
        if minutes > 0 {
            crate::tr!(
                "work.duration.hours_minutes",
                hours = hours.to_string(),
                minutes = minutes.to_string()
            )
            .into_owned()
        } else {
            crate::tr!("work.duration.hours", hours = hours.to_string()).into_owned()
        }
    } else {
        crate::tr!("work.duration.minutes", minutes = minutes.to_string()).into_owned()
    }
}

/// 计算当前时刻的倒计时展示快照
pub fn compute_snapshot(
    cfg: &WorkConfig,
    calendar: &WorkCalendar,
    now: DateTime<Local>,
) -> WorkSnapshot {
    match cfg.countdown {
        WorkCountdown::OffWork => compute_off_work(cfg, calendar, now),
        WorkCountdown::Weekend => compute_weekend(cfg, calendar, now),
        WorkCountdown::Payday => compute_payday(cfg, now),
        WorkCountdown::Holiday => compute_holiday(calendar, now),
    }
}

fn compute_off_work(
    cfg: &WorkConfig,
    calendar: &WorkCalendar,
    now: DateTime<Local>,
) -> WorkSnapshot {
    let mode = WorkCountdown::OffWork;
    let date = now.date_naive();
    if !calendar.is_workday(date) {
        return status_snapshot(mode, crate::tr!("work.status.resting").into_owned(), 0.0);
    }
    let schedule = cfg.schedule();
    let total = schedule.effective_total();
    if total <= 0 {
        return status_snapshot(
            mode,
            crate::tr!("work.status.off_work_done").into_owned(),
            1.0,
        );
    }
    let now_sec = seconds_of_day(now);
    let elapsed = schedule.effective_elapsed(now_sec);
    let ratio = elapsed as f64 / total as f64;
    if now_sec >= schedule.end || elapsed >= total {
        return status_snapshot(
            mode,
            crate::tr!("work.status.off_work_done").into_owned(),
            1.0,
        );
    }
    let remaining = (total - elapsed).max(0);
    snapshot(mode, format_duration_secs(remaining), ratio)
}

fn compute_weekend(
    cfg: &WorkConfig,
    calendar: &WorkCalendar,
    now: DateTime<Local>,
) -> WorkSnapshot {
    let mode = WorkCountdown::Weekend;
    let date = now.date_naive();
    let week_start = date - ChronoDuration::days(date.weekday().num_days_from_monday() as i64);
    let mut last_workday = None;
    for offset in 0..7 {
        let day = week_start + ChronoDuration::days(offset);
        if calendar.is_workday(day) {
            last_workday = Some(day);
        }
    }
    let Some(last_workday) = last_workday else {
        return status_snapshot(mode, crate::tr!("work.status.resting").into_owned(), 0.0);
    };
    let target_ts = local_timestamp(last_workday, cfg.end_minutes());
    let now_ts = now.timestamp();
    if now_ts >= target_ts {
        return status_snapshot(
            mode,
            crate::tr!("work.status.weekend_done").into_owned(),
            1.0,
        );
    }
    let week_start_ts = local_timestamp(week_start, 0);
    let total = (target_ts - week_start_ts).max(1);
    let elapsed = (now_ts - week_start_ts).clamp(0, total);
    let remaining = (target_ts - now_ts).max(0);
    snapshot(
        mode,
        format_duration_secs(remaining),
        elapsed as f64 / total as f64,
    )
}

fn prev_month(year: i32, month: u32) -> (i32, u32) {
    if month <= 1 {
        (year - 1, 12)
    } else {
        (year, month - 1)
    }
}

fn next_month(year: i32, month: u32) -> (i32, u32) {
    if month >= 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = next_month(year, month);
    let Some(first_next) = NaiveDate::from_ymd_opt(next_year, next_month, 1) else {
        return 31;
    };
    let last = first_next - ChronoDuration::days(1);
    last.day()
}

fn payday_timestamp(year: i32, month: u32, payday: u8) -> i64 {
    let day = (payday.clamp(1, 31) as u32).min(days_in_month(year, month));
    let Some(date) = NaiveDate::from_ymd_opt(year, month, day) else {
        return 0;
    };
    local_timestamp(date, 0)
}

fn compute_payday(cfg: &WorkConfig, now: DateTime<Local>) -> WorkSnapshot {
    let mode = WorkCountdown::Payday;
    let payday = cfg.clamped_payday();
    let now_ts = now.timestamp();
    let (year, month) = (now.year(), now.month());
    let current_payday = payday_timestamp(year, month, payday);
    let (prev_ts, next_ts) = if current_payday <= now_ts {
        let (next_year, next_month) = next_month(year, month);
        (
            current_payday,
            payday_timestamp(next_year, next_month, payday),
        )
    } else {
        let (prev_year, prev_month) = prev_month(year, month);
        (
            payday_timestamp(prev_year, prev_month, payday),
            current_payday,
        )
    };
    let total = (next_ts - prev_ts).max(1);
    let elapsed = (now_ts - prev_ts).clamp(0, total);
    let remaining = (next_ts - now_ts).max(0);
    snapshot(
        mode,
        format_duration_secs(remaining),
        elapsed as f64 / total as f64,
    )
}

fn compute_holiday(calendar: &WorkCalendar, now: DateTime<Local>) -> WorkSnapshot {
    let mode = WorkCountdown::Holiday;
    let blocks = calendar.holiday_blocks();
    let now_ts = now.timestamp();
    let next_index = blocks
        .iter()
        .position(|block| local_timestamp(block.start, 0) > now_ts);
    let Some(index) = next_index else {
        return status_snapshot(
            mode,
            crate::tr!("work.holiday.no_data").into_owned(),
            0.0,
        );
    };
    let next = &blocks[index];
    let next_start = local_timestamp(next.start, 0);
    let previous_end = if index > 0 {
        let day_after = blocks[index - 1].end + ChronoDuration::days(1);
        local_timestamp(day_after, 0)
    } else {
        next_start
    };
    let total = (next_start - previous_end).max(1);
    let elapsed = (now_ts - previous_end).clamp(0, total);
    let remaining = (next_start - now_ts).max(0);
    let name = if next.name.trim().is_empty() {
        crate::tr!("work.holiday.default_name").into_owned()
    } else {
        next.name.clone()
    };
    let text = crate::tr!(
        "work.holiday.text",
        name = name,
        time = format_duration_secs(remaining)
    )
    .into_owned();
    snapshot(mode, text, elapsed as f64 / total as f64)
}

/// 今日已赚：月薪 / 当月计薪天数 * 当日有效已工作秒数 / 全天有效工时
pub fn compute_today_earned(
    cfg: &WorkConfig,
    calendar: &WorkCalendar,
    now: DateTime<Local>,
) -> Option<f64> {
    let salary = cfg.effective_salary()?;
    let date = now.date_naive();
    if !calendar.is_workday(date) {
        return Some(0.0);
    }
    let schedule = cfg.schedule();
    let total = schedule.effective_total();
    if total <= 0 {
        return Some(0.0);
    }
    let elapsed = schedule.effective_elapsed(seconds_of_day(now));
    let divisor = match cfg.divisor_mode {
        WorkDivisorMode::Calendar => {
            calendar.actual_workdays_in_month(date.year(), date.month()).max(1) as f64
        }
        WorkDivisorMode::Fixed => cfg.clamped_fixed_workdays(),
    };
    let amount = salary / divisor * (elapsed as f64 / total as f64);
    amount.is_finite().then_some(amount.max(0.0))
}

/// 解析 timor.tech 年度节假日响应，仅保留日期、是否节假日与名称
fn parse_holiday_year(year: i32, raw: &str) -> Result<CachedHolidayYear, String> {
    let root: serde_json::Value = serde_json::from_str(raw).map_err(|err| err.to_string())?;
    if let Some(code) = root.get("code").and_then(|value| value.as_i64())
        && code != 0
    {
        return Err(format!("holiday api code {code}"));
    }
    let map = root
        .get("holiday")
        .and_then(|value| value.as_object())
        .ok_or_else(|| "missing holiday map".to_string())?;
    let mut days = BTreeMap::new();
    for (key, value) in map {
        let Some(holiday) = value.get("holiday").and_then(|item| item.as_bool()) else {
            continue;
        };
        let name = value
            .get("name")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let from_field = value
            .get("date")
            .and_then(|item| item.as_str())
            .and_then(|text| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok());
        let date = from_field
            .or_else(|| NaiveDate::parse_from_str(key, "%Y-%m-%d").ok())
            .or_else(|| NaiveDate::parse_from_str(&format!("{year}-{key}"), "%Y-%m-%d").ok());
        let Some(date) = date else {
            continue;
        };
        if date.year() != year {
            continue;
        }
        days.insert(
            date.format("%Y-%m-%d").to_string(),
            HolidayDay { holiday, name },
        );
    }
    if days.is_empty() {
        return Err("empty holiday map".to_string());
    }
    Ok(CachedHolidayYear {
        fetched_at: Utc::now().timestamp(),
        days,
    })
}

async fn fetch_holiday_year(
    client: &reqwest::Client,
    year: i32,
) -> Result<CachedHolidayYear, String> {
    // 仅传入年份，不携带任何本地配置或薪资信息
    let url = format!("{HOLIDAY_API_BASE}{year}/");
    let response = client
        .get(&url)
        .timeout(Duration::from_secs(12))
        .send()
        .await
        .map_err(|err| err.to_string())?;
    let response = response.error_for_status().map_err(|err| err.to_string())?;
    let raw = response.text().await.map_err(|err| err.to_string())?;
    parse_holiday_year(year, &raw)
}

/// 后台节假日日历刷新：仅在打工人组件启用时拉取当年与次年，每周更新，失败保留有效缓存
pub async fn run(store: Arc<SnapshotStore>, mut rx: watch::Receiver<WorkConfig>) {
    let path = holiday_cache_path();
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .build()
        .ok();

    loop {
        let cfg = rx.borrow_and_update().clone();
        if !cfg.is_active() {
            if rx.changed().await.is_err() {
                break;
            }
            continue;
        }

        let now_ts = Utc::now().timestamp();
        let current_year = Local::now().year();
        let mut calendar = store.work_calendar_snapshot();
        let mut changed = false;
        for target_year in [current_year, current_year + 1] {
            let fresh = calendar
                .years
                .get(&target_year)
                .is_some_and(|year| !year.needs_refresh(now_ts));
            if fresh {
                continue;
            }
            if let Some(client) = &client
                && let Ok(year_data) = fetch_holiday_year(client, target_year).await
            {
                calendar.years.insert(target_year, year_data);
                changed = true;
            }
        }
        if changed {
            save_calendar(&path, &calendar);
            store.apply_work_calendar(calendar);
        }

        tokio::select! {
            result = rx.changed() => {
                if result.is_err() {
                    break;
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(3600)) => {}
        }
    }
}
