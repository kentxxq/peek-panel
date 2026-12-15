//! 轻量线程安全文件日志：按本地日期滚动落盘，写盘失败时静默降级

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use chrono::{Duration, Local, NaiveDate};

use crate::core::app_identity;

const LOG_FILE_PREFIX: &str = "peek-panel-";
const LOG_FILE_SUFFIX: &str = ".log";
const LOG_RETENTION_DAYS: i64 = 7;

struct LogState {
    date: NaiveDate,
    file: File,
}

static LOG_STATE: Mutex<Option<LogState>> = Mutex::new(None);

/// 运行日志目录（`data_local_dir()/logs`，目录不可用时回退临时目录；尽力确保目录存在）
pub fn logs_dir() -> PathBuf {
    let slug = app_identity::APP_SLUG;
    let dir = directories::ProjectDirs::from("", "", slug)
        .map(|dirs| dirs.data_local_dir().join("logs"))
        .unwrap_or_else(|| std::env::temp_dir().join(slug).join("logs"));
    let _ = fs::create_dir_all(&dir);
    dir
}

fn log_file_name(date: NaiveDate) -> String {
    format!(
        "{LOG_FILE_PREFIX}{}{LOG_FILE_SUFFIX}",
        date.format("%Y-%m-%d")
    )
}

fn log_file_path(date: NaiveDate) -> PathBuf {
    logs_dir().join(log_file_name(date))
}

/// 当前本地日期对应的日志文件路径
pub fn current_log_path() -> PathBuf {
    log_file_path(Local::now().date_naive())
}

fn open_log_file(date: NaiveDate) -> Option<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(log_file_path(date))
        .ok()
}

/// 清理早于保留窗口（7 天前）的历史日志文件
fn cleanup_old_logs(today: NaiveDate) {
    let cutoff = today - Duration::days(LOG_RETENTION_DAYS);
    let Ok(entries) = fs::read_dir(logs_dir()) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let Some(date_part) = name
            .strip_prefix(LOG_FILE_PREFIX)
            .and_then(|rest| rest.strip_suffix(LOG_FILE_SUFFIX))
        else {
            continue;
        };
        let Ok(date) = NaiveDate::parse_from_str(date_part, "%Y-%m-%d") else {
            continue;
        };
        if date < cutoff {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// 初始化日志（启动早期调用）：准备当日文件并清理过期日志
pub fn init() {
    let today = Local::now().date_naive();
    if let Ok(mut guard) = LOG_STATE.lock() {
        *guard = open_log_file(today).map(|file| LogState { date: today, file });
    }
    cleanup_old_logs(today);
}

fn write_line(level: &str, message: &str) {
    let now = Local::now();
    let today = now.date_naive();
    let single_line = message.replace(['\r', '\n'], " ");
    let line = format!(
        "{} {level} {single_line}\n",
        now.format("%Y-%m-%dT%H:%M:%S%.3f%:z")
    );

    let Ok(mut guard) = LOG_STATE.lock() else {
        return;
    };
    let need_roll = match guard.as_ref() {
        Some(state) => state.date != today,
        None => true,
    };
    if need_roll {
        *guard = open_log_file(today).map(|file| LogState { date: today, file });
        // cleanup_old_logs 不访问 LOG_STATE，可在持锁状态下安全调用
        cleanup_old_logs(today);
    }
    if let Some(state) = guard.as_mut() {
        let _ = state.file.write_all(line.as_bytes());
        let _ = state.file.flush();
    }
}

pub fn info(message: impl AsRef<str>) {
    write_line("INFO", message.as_ref());
}

pub fn warn(message: impl AsRef<str>) {
    write_line("WARN", message.as_ref());
}

pub fn error(message: impl AsRef<str>) {
    write_line("ERROR", message.as_ref());
}
