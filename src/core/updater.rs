use std::cmp::Ordering as CmpOrdering;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::core::logging;

/// 当前编译版本（来自 Cargo.toml）
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

const MANIFEST_TIMEOUT: Duration = Duration::from_secs(20);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const PROGRESS_REPORT_INTERVAL: Duration = Duration::from_millis(150);
#[cfg(not(debug_assertions))]
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(15);
#[cfg(not(debug_assertions))]
const CHECK_INTERVAL: Duration = Duration::from_secs(60 * 60);
const MAX_EXTRACTED_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// 更新状态机阶段
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePhase {
    Idle,
    Checking,
    UpToDate,
    Available,
    Downloading,
    Ready,
    Installing,
    Error,
}

/// 更新流程错误分类
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateErrorCode {
    RepoNotConfigured,
    Network,
    NoReleaseYet,
    ManifestInvalid,
    PlatformUnsupported,
    TransportUnsafe,
    HashMismatch,
    ExtractFailed,
    InstallFailed,
    Busy,
}

/// 待投递的“更新已就绪”系统通知载荷（由常驻 GPUI 通知宿主一次性消费）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateReadyNotification {
    pub version: String,
    pub tag: String,
}

/// 更新器状态快照（供设置页与托盘轮询渲染）
#[derive(Clone, Debug)]
pub struct UpdateStatus {
    pub revision: u64,
    pub phase: UpdatePhase,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub release_tag: Option<String>,
    pub release_url: Option<String>,
    pub notes: Option<String>,
    pub published_at: Option<String>,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub error_code: Option<UpdateErrorCode>,
    pub error_message: Option<String>,
    pub staged_path: Option<PathBuf>,
    pub can_download: bool,
}

/// 三段 SemVer（支持可选 v 前缀、预发布与构建元数据后缀）
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let trimmed = trimmed.strip_prefix(['v', 'V']).unwrap_or(trimmed);
        if trimmed.is_empty() {
            return None;
        }

        let (without_build, build) = match trimmed.split_once('+') {
            Some((left, right)) => (left, Some(right)),
            None => (trimmed, None),
        };
        if let Some(build) = build
            && (build.is_empty()
                || build.split('.').any(|id| {
                    id.is_empty()
                        || !id
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-')
                }))
        {
            return None;
        }

        let (core, pre) = match without_build.split_once('-') {
            Some((left, right)) => (left, Some(right)),
            None => (without_build, None),
        };
        if let Some(pre) = pre
            && (pre.is_empty() || pre.split('.').any(|id| !is_valid_prerelease_id(id)))
        {
            return None;
        }

        let mut parts = core.split('.');
        let major = parse_core_number(parts.next()?)?;
        let minor = parse_core_number(parts.next()?)?;
        let patch = parse_core_number(parts.next()?)?;
        if parts.next().is_some() {
            return None;
        }
        Some(Self {
            major,
            minor,
            patch,
            pre: pre.map(str::to_string),
        })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> CmpOrdering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| compare_prerelease(self.pre.as_deref(), other.pre.as_deref()))
    }
}

fn parse_core_number(raw: &str) -> Option<u64> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if raw.len() > 1 && raw.starts_with('0') {
        return None;
    }
    raw.parse().ok()
}

fn is_valid_prerelease_id(id: &str) -> bool {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return false;
    }
    if id.bytes().all(|b| b.is_ascii_digit()) && id.len() > 1 && id.starts_with('0') {
        return false;
    }
    true
}

fn compare_prerelease(left: Option<&str>, right: Option<&str>) -> CmpOrdering {
    match (left, right) {
        (None, None) => CmpOrdering::Equal,
        (None, Some(_)) => CmpOrdering::Greater,
        (Some(_), None) => CmpOrdering::Less,
        (Some(left), Some(right)) => {
            let mut left_parts = left.split('.');
            let mut right_parts = right.split('.');
            loop {
                match (left_parts.next(), right_parts.next()) {
                    (None, None) => return CmpOrdering::Equal,
                    (None, Some(_)) => return CmpOrdering::Less,
                    (Some(_), None) => return CmpOrdering::Greater,
                    (Some(a), Some(b)) => {
                        let a_numeric = a.bytes().all(|c| c.is_ascii_digit());
                        let b_numeric = b.bytes().all(|c| c.is_ascii_digit());
                        let ord = if a_numeric && b_numeric {
                            compare_numeric_ids(a, b)
                        } else if a_numeric {
                            CmpOrdering::Less
                        } else if b_numeric {
                            CmpOrdering::Greater
                        } else {
                            a.cmp(b)
                        };
                        if ord != CmpOrdering::Equal {
                            return ord;
                        }
                    }
                }
            }
        }
    }
}

fn compare_numeric_ids(left: &str, right: &str) -> CmpOrdering {
    let left = left.trim_start_matches('0');
    let right = right.trim_start_matches('0');
    left.len().cmp(&right.len()).then_with(|| left.cmp(right))
}

/// 判断 latest 是否严格高于 current
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (SemVer::parse(current), SemVer::parse(latest)) {
        (Some(current), Some(latest)) => latest > current,
        _ => false,
    }
}

#[derive(Clone, Debug)]
struct TransportConfig {
    manifest_url_template: String,
    download_prefix_template: String,
    allow_insecure_http: bool,
}

impl Default for TransportConfig {
    fn default() -> Self {
        Self {
            manifest_url_template:
                "https://github.com/{repo}/releases/latest/download/latest.json".to_string(),
            download_prefix_template: "https://github.com/{repo}/releases/download/".to_string(),
            allow_insecure_http: false,
        }
    }
}

impl TransportConfig {
    fn manifest_url(&self, repo: &str) -> String {
        self.manifest_url_template.replace("{repo}", repo)
    }

    fn download_prefix(&self, repo: &str) -> String {
        self.download_prefix_template.replace("{repo}", repo)
    }
}

#[derive(Clone, Debug, Deserialize)]
struct PlatformEntry {
    url: String,
    sha256: String,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct LatestManifest {
    version: String,
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    pub_date: Option<String>,
    #[serde(default)]
    platforms: HashMap<String, PlatformEntry>,
}

#[derive(Clone, Debug)]
struct ValidatedRelease {
    version_text: String,
    tag: String,
    notes: Option<String>,
    published_at: Option<String>,
    platform: PlatformEntry,
}

#[derive(Clone, Debug)]
struct PendingRelease {
    repo: String,
    version: String,
    tag: String,
    platform: PlatformEntry,
}

#[derive(Clone, Debug)]
struct StagedUpdate {
    version: String,
    tag: String,
    path: PathBuf,
}

struct UpdateData {
    status: UpdateStatus,
    pending: Option<PendingRelease>,
    staged: Option<StagedUpdate>,
    pending_ready_notification: Option<UpdateReadyNotification>,
    last_notified_version: Option<String>,
}

fn refresh_can_download(data: &mut UpdateData) {
    data.status.can_download = data.pending.is_some()
        && !matches!(
            data.status.phase,
            UpdatePhase::UpToDate | UpdatePhase::Installing
        );
}

/// 常驻更新管理器：统一负责清单检查、流式下载、校验解包与状态通知
pub struct UpdateManager {
    data: Mutex<UpdateData>,
    operation: tokio::sync::Mutex<()>,
    cache_root: PathBuf,
    transport: TransportConfig,
}

impl UpdateManager {
    pub fn new() -> Self {
        let cache_root = updates_root_dir();
        cleanup_old_updates(&cache_root, CURRENT_VERSION);
        Self::with_config(cache_root, TransportConfig::default())
    }

    fn with_config(cache_root: PathBuf, transport: TransportConfig) -> Self {
        Self {
            data: Mutex::new(UpdateData {
                status: UpdateStatus {
                    revision: 0,
                    phase: UpdatePhase::Idle,
                    current_version: CURRENT_VERSION.to_string(),
                    latest_version: None,
                    release_tag: None,
                    release_url: None,
                    notes: None,
                    published_at: None,
                    downloaded_bytes: 0,
                    total_bytes: None,
                    error_code: None,
                    error_message: None,
                    staged_path: None,
                    can_download: false,
                },
                pending: None,
                staged: None,
                pending_ready_notification: None,
                last_notified_version: None,
            }),
            operation: tokio::sync::Mutex::new(()),
            cache_root,
            transport,
        }
    }

    fn data(&self) -> std::sync::MutexGuard<'_, UpdateData> {
        self.data.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn status(&self) -> UpdateStatus {
        self.data().status.clone()
    }

    pub fn revision(&self) -> u64 {
        self.data().status.revision
    }

    pub fn is_busy(&self) -> bool {
        if self.operation.try_lock().is_err() {
            return true;
        }
        self.data().status.phase == UpdatePhase::Installing
    }

    /// 是否存在等待常驻 GPUI 通知宿主投递的“更新已就绪”通知
    pub fn has_pending_ready_notification(&self) -> bool {
        self.data().pending_ready_notification.is_some()
    }

    /// 取出并清除待投递的“更新已就绪”通知（一次性消费）
    pub fn take_ready_notification(&self) -> Option<UpdateReadyNotification> {
        self.data().pending_ready_notification.take()
    }

    /// 后台定时入口：检查更新，发现新版本时自动下载暂存并入队就绪通知
    pub async fn auto_check_and_download(&self, repo_input: &str) -> UpdateStatus {
        let checked = self.check(repo_input).await;
        match checked.phase {
            UpdatePhase::Available => {
                logging::info("自动检查发现新版本，开始后台下载更新包。");
                let downloaded = self.download_update().await;
                if downloaded.phase != UpdatePhase::Ready {
                    logging::warn(format!(
                        "自动下载更新失败 phase={:?} code={:?} message={:?}",
                        downloaded.phase, downloaded.error_code, downloaded.error_message
                    ));
                    return downloaded;
                }
                let Some(version) = downloaded.latest_version.clone() else {
                    return downloaded;
                };
                let tag = downloaded
                    .release_tag
                    .clone()
                    .unwrap_or_else(|| format!("v{version}"));
                let mut data = self.data();
                if data.last_notified_version.as_deref() == Some(version.as_str()) {
                    return downloaded;
                }
                data.pending_ready_notification = Some(UpdateReadyNotification {
                    version: version.clone(),
                    tag,
                });
                data.last_notified_version = Some(version.clone());
                data.status.revision += 1;
                let status = data.status.clone();
                drop(data);
                logging::info(format!(
                    "新版本 v{version} 已下载完成并暂存，已入队就绪通知。"
                ));
                status
            }
            UpdatePhase::Ready => checked,
            UpdatePhase::Error
                if matches!(
                    checked.error_code,
                    Some(UpdateErrorCode::Busy) | Some(UpdateErrorCode::NoReleaseYet)
                ) =>
            {
                checked
            }
            UpdatePhase::Error => {
                logging::warn(format!(
                    "自动检查更新失败 code={:?} message={:?}",
                    checked.error_code, checked.error_message
                ));
                checked
            }
            _ => checked,
        }
    }

    fn busy_status(&self) -> UpdateStatus {
        let mut status = self.status();
        status.phase = UpdatePhase::Error;
        status.error_code = Some(UpdateErrorCode::Busy);
        status.error_message = Some(crate::tr!("updater.busy").into_owned());
        status
    }

    fn fail(&self, code: UpdateErrorCode, message: impl Into<String>) -> UpdateStatus {
        let mut data = self.data();
        data.status.phase = UpdatePhase::Error;
        data.status.error_code = Some(code);
        data.status.error_message = Some(message.into());
        refresh_can_download(&mut data);
        data.status.revision += 1;
        data.status.clone()
    }

    fn fail_download(&self, code: UpdateErrorCode, message: impl Into<String>) -> UpdateStatus {
        let mut data = self.data();
        data.status.phase = UpdatePhase::Error;
        data.status.error_code = Some(code);
        data.status.error_message = Some(message.into());
        data.status.downloaded_bytes = 0;
        data.status.total_bytes = None;
        refresh_can_download(&mut data);
        data.status.revision += 1;
        data.status.clone()
    }

    fn build_http_client(&self) -> Result<reqwest::Client, String> {
        let allow_insecure_http = self.transport.allow_insecure_http;
        let policy = reqwest::redirect::Policy::custom(move |attempt| {
            if attempt.previous().len() >= 8 {
                return attempt.error("too many redirects");
            }
            if is_redirect_scheme_allowed(allow_insecure_http, attempt.url().scheme()) {
                attempt.follow()
            } else {
                attempt.error("insecure redirect blocked")
            }
        });
        reqwest::Client::builder()
            .redirect(policy)
            .connect_timeout(Duration::from_secs(20))
            .user_agent(format!("peek-panel/{CURRENT_VERSION}"))
            .build()
            .map_err(|_| crate::tr!("updater.client_init_failed").into_owned())
    }

    /// 检查最新版本清单；忙碌时返回携带 Busy 的瞬态错误，不破坏正在进行的操作状态
    pub async fn check(&self, repo_input: &str) -> UpdateStatus {
        let _operation = match self.operation.try_lock() {
            Ok(guard) => guard,
            Err(_) => return self.busy_status(),
        };

        if self.data().status.phase == UpdatePhase::Installing {
            return self.busy_status();
        }

        let repo = match normalize_repo(repo_input) {
            Some(repo) => repo,
            None => {
                return self.fail(
                    UpdateErrorCode::RepoNotConfigured,
                    crate::tr!("updater.repo_invalid").into_owned(),
                );
            }
        };

        let existing_staged = self
            .data()
            .staged
            .clone()
            .filter(|staged| staged.path.exists());

        if existing_staged.is_none() {
            let mut data = self.data();
            data.status.phase = UpdatePhase::Checking;
            data.status.error_code = None;
            data.status.error_message = None;
            refresh_can_download(&mut data);
            data.status.revision += 1;
        }

        let client = match self.build_http_client() {
            Ok(client) => client,
            Err(message) => {
                if existing_staged.is_some() {
                    return self.status();
                }
                return self.fail(UpdateErrorCode::Network, message);
            }
        };

        let manifest_url = self.transport.manifest_url(&repo);
        let response = match client
            .get(&manifest_url)
            .timeout(MANIFEST_TIMEOUT)
            .header("Accept", "application/json")
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                if existing_staged.is_some() {
                    return self.status();
                }
                let (code, message) = classify_request_error(&err, "check");
                return self.fail(code, message);
            }
        };

        let http_status = response.status();
        if http_status.as_u16() == 404 {
            if existing_staged.is_some() {
                return self.status();
            }
            return self.fail(
                UpdateErrorCode::NoReleaseYet,
                crate::tr!("updater.no_release").into_owned(),
            );
        }
        if !http_status.is_success() {
            if existing_staged.is_some() {
                return self.status();
            }
            return self.fail(
                UpdateErrorCode::Network,
                crate::tr!(
                    "updater.check_http_status",
                    status = http_status.as_u16().to_string()
                )
                .into_owned(),
            );
        }

        let body = match response.text().await {
            Ok(body) => body,
            Err(err) => {
                if existing_staged.is_some() {
                    return self.status();
                }
                let (code, message) = classify_request_error(&err, "check");
                return self.fail(code, message);
            }
        };

        let validated = match parse_and_validate_manifest(&body, &repo, &self.transport) {
            Ok(validated) => validated,
            Err((code, message)) => {
                if existing_staged.is_some() {
                    return self.status();
                }
                return self.fail(code, message);
            }
        };

        let is_newer = is_newer_version(CURRENT_VERSION, &validated.version_text);
        let release_url = format!(
            "https://github.com/{repo}/releases/tag/{}",
            validated.tag
        );

        if let Some(staged) = existing_staged {
            if is_newer && staged.version == validated.version_text {
                let mut data = self.data();
                let keep_install_failure = data.status.phase == UpdatePhase::Error
                    && data.status.error_code == Some(UpdateErrorCode::InstallFailed);
                if !keep_install_failure {
                    data.status.phase = UpdatePhase::Ready;
                    data.status.error_code = None;
                    data.status.error_message = None;
                }
                data.status.latest_version = Some(validated.version_text);
                data.status.release_tag = Some(validated.tag);
                data.status.release_url = Some(release_url);
                data.status.notes = validated.notes;
                data.status.published_at = validated.published_at;
                data.status.staged_path = Some(staged.path);
                if data.status.total_bytes.is_none() {
                    data.status.total_bytes = validated.platform.size;
                }
                refresh_can_download(&mut data);
                data.status.revision += 1;
                return data.status.clone();
            }
            remove_staged_dir(&self.cache_root, &staged);
        }

        let mut data = self.data();
        data.staged = None;
        data.status.staged_path = None;
        data.status.release_tag = Some(validated.tag.clone());
        data.status.release_url = Some(release_url);
        data.status.latest_version = Some(validated.version_text.clone());
        data.status.notes = validated.notes.clone();
        data.status.published_at = validated.published_at.clone();
        data.status.downloaded_bytes = 0;
        data.status.error_code = None;
        data.status.error_message = None;
        if is_newer {
            let pending = PendingRelease {
                repo,
                version: validated.version_text,
                tag: validated.tag,
                platform: validated.platform.clone(),
            };
            data.status.phase = UpdatePhase::Available;
            data.status.total_bytes = validated.platform.size;
            data.pending = Some(pending);
        } else {
            data.status.phase = UpdatePhase::UpToDate;
            data.status.total_bytes = None;
            data.pending = None;
        }
        refresh_can_download(&mut data);
        data.status.revision += 1;
        data.status.clone()
    }

    /// 下载并校验最新清单对应的更新包，成功后暂存到缓存目录进入 Ready
    pub async fn download_update(&self) -> UpdateStatus {
        let _operation = match self.operation.try_lock() {
            Ok(guard) => guard,
            Err(_) => return self.busy_status(),
        };

        if self.data().status.phase == UpdatePhase::Installing {
            return self.busy_status();
        }

        enum Precheck {
            Ready(UpdateStatus),
            Pending(PendingRelease),
            Missing,
        }

        let precheck = {
            let data = self.data();
            if let Some(staged) = data.staged.as_ref().filter(|staged| staged.path.exists()) {
                let mut status = data.status.clone();
                let keep_install_failure = status.phase == UpdatePhase::Error
                    && status.error_code == Some(UpdateErrorCode::InstallFailed);
                if !keep_install_failure {
                    status.phase = UpdatePhase::Ready;
                }
                status.staged_path = Some(staged.path.clone());
                Precheck::Ready(status)
            } else if let Some(pending) = data.pending.clone() {
                Precheck::Pending(pending)
            } else {
                Precheck::Missing
            }
        };

        let pending = match precheck {
            Precheck::Ready(status) => return status,
            Precheck::Missing => {
                return self.fail(
                    UpdateErrorCode::ManifestInvalid,
                    crate::tr!("updater.download_missing_pending").into_owned(),
                );
            }
            Precheck::Pending(pending) => pending,
        };

        let prefix = self.transport.download_prefix(&pending.repo);
        let url = pending.platform.url.as_str();
        if url.len() <= prefix.len()
            || !url.starts_with(&prefix)
            || url
                .chars()
                .any(|c| c.is_whitespace() || c.is_control())
        {
            return self.fail(
                UpdateErrorCode::TransportUnsafe,
                crate::tr!("updater.transport_unsafe").into_owned(),
            );
        }

        let tag_dir = self.cache_root.join(&pending.tag);
        if fs::create_dir_all(&tag_dir).is_err() {
            return self.fail_download(
                UpdateErrorCode::ExtractFailed,
                crate::tr!("updater.cache_dir_failed").into_owned(),
            );
        }
        let tmp_path = tag_dir.join("download.tmp");
        let _ = fs::remove_file(&tmp_path);

        {
            let mut data = self.data();
            data.status.phase = UpdatePhase::Downloading;
            data.status.error_code = None;
            data.status.error_message = None;
            data.status.latest_version = Some(pending.version.clone());
            data.status.release_tag = Some(pending.tag.clone());
            data.status.downloaded_bytes = 0;
            data.status.total_bytes = pending.platform.size;
            data.status.staged_path = None;
            refresh_can_download(&mut data);
            data.status.revision += 1;
        }

        let client = match self.build_http_client() {
            Ok(client) => client,
            Err(message) => return self.fail_download(UpdateErrorCode::Network, message),
        };

        let mut response = match client
            .get(url)
            .timeout(DOWNLOAD_TIMEOUT)
            .send()
            .await
        {
            Ok(response) => response,
            Err(err) => {
                let _ = fs::remove_file(&tmp_path);
                let (code, message) = classify_request_error(&err, "download");
                return self.fail_download(code, message);
            }
        };

        if !response.status().is_success() {
            let status_code = response.status().as_u16();
            let _ = fs::remove_file(&tmp_path);
            return self.fail_download(
                UpdateErrorCode::Network,
                crate::tr!(
                    "updater.download_http_status",
                    status = status_code.to_string()
                )
                .into_owned(),
            );
        }

        let total_bytes = pending.platform.size.or_else(|| response.content_length());
        if pending.platform.size.is_none() {
            let mut data = self.data();
            data.status.total_bytes = total_bytes;
            data.status.revision += 1;
        }

        let mut file = match File::create(&tmp_path) {
            Ok(file) => file,
            Err(_) => {
                return self.fail_download(
                    UpdateErrorCode::ExtractFailed,
                    crate::tr!("updater.temp_create_failed").into_owned(),
                );
            }
        };

        let mut hasher = Sha256::new();
        let mut downloaded: u64 = 0;
        let mut last_report = Instant::now();

        loop {
            match response.chunk().await {
                Ok(Some(chunk)) => {
                    if file.write_all(&chunk).is_err() {
                        drop(file);
                        let _ = fs::remove_file(&tmp_path);
                        return self.fail_download(
                            UpdateErrorCode::ExtractFailed,
                            crate::tr!("updater.temp_write_failed").into_owned(),
                        );
                    }
                    hasher.update(&chunk);
                    downloaded = downloaded.saturating_add(chunk.len() as u64);
                    if last_report.elapsed() >= PROGRESS_REPORT_INTERVAL {
                        last_report = Instant::now();
                        let mut data = self.data();
                        data.status.downloaded_bytes = downloaded;
                        data.status.total_bytes = total_bytes;
                        data.status.revision += 1;
                    }
                }
                Ok(None) => break,
                Err(err) => {
                    drop(file);
                    let _ = fs::remove_file(&tmp_path);
                    let (code, message) = classify_request_error(&err, "download");
                    return self.fail_download(code, message);
                }
            }
        }

        if file.flush().is_err() {
            drop(file);
            let _ = fs::remove_file(&tmp_path);
            return self.fail_download(
                UpdateErrorCode::ExtractFailed,
                crate::tr!("updater.temp_write_failed").into_owned(),
            );
        }
        drop(file);

        {
            let mut data = self.data();
            data.status.downloaded_bytes = downloaded;
            data.status.total_bytes = total_bytes.or(data.status.total_bytes);
            data.status.revision += 1;
        }

        if let Some(expected_size) = pending.platform.size
            && downloaded != expected_size
        {
            let _ = fs::remove_file(&tmp_path);
            return self.fail_download(
                UpdateErrorCode::HashMismatch,
                crate::tr!(
                    "updater.size_mismatch",
                    expected = expected_size.to_string(),
                    actual = downloaded.to_string()
                )
                .into_owned(),
            );
        }

        let digest = hasher.finalize();
        let actual_sha256 = hex_encode(&digest);
        if !actual_sha256.eq_ignore_ascii_case(&pending.platform.sha256) {
            let _ = fs::remove_file(&tmp_path);
            return self.fail_download(
                UpdateErrorCode::HashMismatch,
                crate::tr!("updater.hash_mismatch").into_owned(),
            );
        }

        let staged_dir = tag_dir.join("staged");
        if staged_dir.exists() {
            let _ = fs::remove_dir_all(&staged_dir);
        }
        let staged_path = stage_downloaded_update(&tmp_path, &staged_dir);
        let _ = fs::remove_file(&tmp_path);
        let staged_path = match staged_path {
            Ok(path) => path,
            Err(message) => {
                let _ = fs::remove_dir_all(&staged_dir);
                return self.fail_download(UpdateErrorCode::ExtractFailed, message);
            }
        };

        let mut data = self.data();
        data.status.phase = UpdatePhase::Ready;
        data.status.error_code = None;
        data.status.error_message = None;
        data.status.downloaded_bytes = downloaded;
        data.status.total_bytes = Some(downloaded);
        data.status.staged_path = Some(staged_path.clone());
        refresh_can_download(&mut data);
        data.status.revision += 1;
        data.staged = Some(StagedUpdate {
            version: pending.version,
            tag: pending.tag,
            path: staged_path,
        });
        data.status.clone()
    }

    /// 标记进入安装阶段；失败返回当前错误状态快照
    #[allow(clippy::result_large_err)]
    pub fn begin_install(&self) -> Result<(), UpdateStatus> {
        let _operation = match self.operation.try_lock() {
            Ok(guard) => guard,
            Err(_) => return Err(self.busy_status()),
        };

        let installing = self.data().status.phase == UpdatePhase::Installing;
        if installing {
            return Err(self.busy_status());
        }

        let mut data = self.data();
        let has_staged = data
            .staged
            .as_ref()
            .is_some_and(|staged| staged.path.exists());
        if !has_staged {
            data.status.phase = UpdatePhase::Error;
            data.status.error_code = Some(UpdateErrorCode::InstallFailed);
            data.status.error_message = Some(crate::tr!("updater.staged_missing").into_owned());
            data.status.staged_path = None;
            refresh_can_download(&mut data);
            data.status.revision += 1;
            return Err(data.status.clone());
        }
        data.status.phase = UpdatePhase::Installing;
        data.status.error_code = None;
        data.status.error_message = None;
        refresh_can_download(&mut data);
        data.status.revision += 1;
        Ok(())
    }

    /// 安装失败时恢复错误提示并保留已下载包以支持重试
    pub fn report_install_failed(&self, message: &str) {
        let mut data = self.data();
        data.status.phase = UpdatePhase::Error;
        data.status.error_code = Some(UpdateErrorCode::InstallFailed);
        data.status.error_message = Some(message.to_string());
        data.status.staged_path = data.staged.as_ref().map(|staged| staged.path.clone());
        refresh_can_download(&mut data);
        data.status.revision += 1;
    }
}

fn normalize_repo(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_matches('/');
    if trimmed.is_empty()
        || trimmed
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return None;
    }
    let mut parts = trimmed.split('/');
    let owner = parts.next()?;
    let name = parts.next()?;
    if owner.is_empty() || name.is_empty() || parts.next().is_some() {
        return None;
    }
    let valid_char = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.');
    if !owner.chars().all(valid_char) || !name.chars().all(valid_char) {
        return None;
    }
    Some(format!("{owner}/{name}"))
}

fn is_valid_sha256(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn sanitize_tag(raw: Option<&str>, version: &str) -> String {
    if let Some(tag) = raw.map(str::trim)
        && !tag.is_empty()
        && tag.len() <= 64
        && !tag.contains("..")
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return tag.to_string();
    }
    format!("v{version}")
}

fn parse_and_validate_manifest(
    body: &str,
    repo: &str,
    transport: &TransportConfig,
) -> Result<ValidatedRelease, (UpdateErrorCode, String)> {
    let manifest: LatestManifest = serde_json::from_str(body).map_err(|_| {
        (
            UpdateErrorCode::ManifestInvalid,
            crate::tr!("updater.manifest_invalid").into_owned(),
        )
    })?;

    let raw_version = manifest.version.trim();
    if SemVer::parse(raw_version).is_none() {
        return Err((
            UpdateErrorCode::ManifestInvalid,
            crate::tr!("updater.manifest_version_invalid").into_owned(),
        ));
    }
    let version_text = raw_version.trim_start_matches(['v', 'V']).to_string();
    let tag = sanitize_tag(manifest.tag.as_deref(), &version_text);

    let Some(entry) = manifest.platforms.get(target_key()).cloned() else {
        return Err((
            UpdateErrorCode::PlatformUnsupported,
            crate::tr!("updater.platform_unsupported", platform = target_key()).into_owned(),
        ));
    };

    if !is_valid_sha256(&entry.sha256) {
        return Err((
            UpdateErrorCode::ManifestInvalid,
            crate::tr!("updater.manifest_sha_invalid").into_owned(),
        ));
    }

    let prefix = transport.download_prefix(repo);
    if entry.url.len() <= prefix.len()
        || !entry.url.starts_with(&prefix)
        || entry
            .url
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Err((
            UpdateErrorCode::TransportUnsafe,
            crate::tr!("updater.transport_unsafe").into_owned(),
        ));
    }

    let notes = manifest
        .notes
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let published_at = manifest
        .pub_date
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    Ok(ValidatedRelease {
        version_text,
        tag,
        notes,
        published_at,
        platform: PlatformEntry {
            url: entry.url,
            sha256: entry.sha256.to_ascii_lowercase(),
            size: entry.size,
        },
    })
}

fn target_key() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "windows-x86_64"
    }
    #[cfg(target_os = "macos")]
    {
        "darwin-aarch64"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "unsupported"
    }
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        output.push(HEX[(byte >> 4) as usize] as char);
        output.push(HEX[(byte & 0x0f) as usize] as char);
    }
    output
}

fn is_redirect_scheme_allowed(allow_insecure_http: bool, scheme: &str) -> bool {
    if allow_insecure_http {
        scheme == "http" || scheme == "https"
    } else {
        scheme == "https"
    }
}

fn is_insecure_redirect_error(err: &reqwest::Error) -> bool {
    let mut current: Option<&(dyn std::error::Error + 'static)> = Some(err);
    while let Some(error) = current {
        let text = error.to_string();
        if text.contains("insecure redirect blocked") || text.contains("non-https") {
            return true;
        }
        current = error.source();
    }
    false
}

fn classify_request_error(err: &reqwest::Error, action: &str) -> (UpdateErrorCode, String) {
    let action_label = || {
        if action == "download" {
            crate::tr!("updater.action_download").into_owned()
        } else {
            crate::tr!("updater.action_check").into_owned()
        }
    };
    if is_insecure_redirect_error(err) {
        (
            UpdateErrorCode::TransportUnsafe,
            crate::tr!("updater.redirect_blocked", action = action_label()).into_owned(),
        )
    } else if err.is_timeout() {
        (
            UpdateErrorCode::Network,
            crate::tr!("updater.timeout", action = action_label()).into_owned(),
        )
    } else {
        (
            UpdateErrorCode::Network,
            crate::tr!("updater.network_failed", action = action_label()).into_owned(),
        )
    }
}

fn remove_staged_dir(cache_root: &Path, staged: &StagedUpdate) {
    let _ = fs::remove_dir_all(cache_root.join(&staged.tag));
}

/// 默认更新缓存根目录（`%LOCALAPPDATA%/peek-panel/cache/updates` 或临时目录回退；DEV 版隔离至 peek-panel-dev）
pub fn updates_root_dir() -> PathBuf {
    let slug = crate::core::app_identity::APP_SLUG;
    match directories::ProjectDirs::from("", "", slug) {
        Some(dirs) => dirs.cache_dir().join("updates"),
        None => std::env::temp_dir().join(slug).join("updates"),
    }
}

fn cleanup_old_updates(cache_root: &Path, current_version: &str) {
    let Some(current) = SemVer::parse(current_version) else {
        return;
    };
    let Ok(entries) = fs::read_dir(cache_root) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let trimmed = name
            .strip_prefix('v')
            .or_else(|| name.strip_prefix('V'))
            .unwrap_or(name.as_str());
        let Some(version) = SemVer::parse(trimmed) else {
            continue;
        };
        if version < current {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(any(target_os = "macos", test))]
fn validate_archive_entry_path(name: &str) -> Result<PathBuf, String> {
    if name.is_empty() || name.contains('\0') {
        return Err(crate::tr!("updater.archive_illegal_path").into_owned());
    }
    let normalized = name.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(crate::tr!("updater.archive_absolute_path").into_owned());
    }
    let mut output = PathBuf::new();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return Err(crate::tr!("updater.archive_traversal").into_owned());
        }
        if part.contains(':') {
            return Err(crate::tr!("updater.archive_drive_path").into_owned());
        }
        output.push(part);
    }
    if output.as_os_str().is_empty() {
        return Err(crate::tr!("updater.archive_empty_entry").into_owned());
    }
    Ok(output)
}

#[cfg(target_os = "windows")]
fn stage_downloaded_update(
    download_path: &Path,
    staged_dir: &Path,
) -> Result<PathBuf, String> {
    let size = fs::metadata(download_path)
        .map(|metadata| metadata.len())
        .map_err(|_| crate::tr!("updater.metadata_failed").into_owned())?;
    if size == 0 || size > MAX_EXTRACTED_FILE_BYTES {
        return Err(crate::tr!("updater.exe_empty_or_size").into_owned());
    }
    fs::create_dir_all(staged_dir)
        .map_err(|_| crate::tr!("updater.stage_dir_failed").into_owned())?;

    let destination = staged_dir.join("peek-panel.exe");
    if fs::rename(download_path, &destination).is_err() {
        fs::copy(download_path, &destination)
            .map_err(|_| crate::tr!("updater.stage_exe_failed").into_owned())?;
    }
    let length = fs::metadata(&destination)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if length == 0 {
        return Err(crate::tr!("updater.exe_empty").into_owned());
    }
    Ok(destination)
}

#[cfg(target_os = "macos")]
fn stage_downloaded_update(
    archive_path: &Path,
    staged_dir: &Path,
) -> Result<PathBuf, String> {
    use std::io::{self, Read};

    let file = File::open(archive_path)
        .map_err(|_| crate::tr!("updater.archive_open_failed").into_owned())?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(decoder);
    fs::create_dir_all(staged_dir)
        .map_err(|_| crate::tr!("updater.stage_dir_failed").into_owned())?;

    let mut found_binary = false;
    let entries = archive
        .entries()
        .map_err(|_| crate::tr!("updater.archive_format_invalid").into_owned())?;
    for entry_result in entries {
        let mut entry = entry_result
            .map_err(|_| crate::tr!("updater.archive_read_failed").into_owned())?;
        let path = entry
            .path()
            .map_err(|_| crate::tr!("updater.archive_entry_path_invalid").into_owned())?;
        let name = path
            .to_str()
            .ok_or_else(|| crate::tr!("updater.archive_path_utf8").into_owned())?;
        let relative = validate_archive_entry_path(name)?;
        let mut components = relative.components();
        let Some(std::path::Component::Normal(first)) = components.next() else {
            return Err(crate::tr!("updater.archive_top_entry").into_owned());
        };
        if first.to_string_lossy() != "Peek Panel.app" {
            return Err(crate::tr!("updater.archive_not_app").into_owned());
        }

        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            return Err(crate::tr!("updater.archive_links").into_owned());
        }
        if !(entry_type.is_file() || entry_type.is_dir()) {
            return Err(crate::tr!("updater.archive_entry_type").into_owned());
        }

        let destination = staged_dir.join(&relative);
        if entry_type.is_dir() {
            fs::create_dir_all(&destination)
                .map_err(|_| crate::tr!("updater.create_app_dir_failed").into_owned())?;
            continue;
        }

        let size = entry.size();
        if size > MAX_EXTRACTED_FILE_BYTES {
            return Err(crate::tr!("updater.package_file_size").into_owned());
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)
                .map_err(|_| crate::tr!("updater.create_app_dir_failed").into_owned())?;
        }
        let mut output = File::create(&destination)
            .map_err(|_| crate::tr!("updater.write_app_file_failed").into_owned())?;
        let mut limited = (&mut entry).take(MAX_EXTRACTED_FILE_BYTES + 1);
        let written = io::copy(&mut limited, &mut output)
            .map_err(|_| crate::tr!("updater.unpack_app_file_failed").into_owned())?;
        if written > MAX_EXTRACTED_FILE_BYTES {
            return Err(crate::tr!("updater.package_file_size").into_owned());
        }
        output
            .flush()
            .map_err(|_| crate::tr!("updater.write_app_file_failed").into_owned())?;
        if let Ok(mode) = entry.header().mode() {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(
                &destination,
                fs::Permissions::from_mode(mode & 0o777),
            );
        }
        if relative
            .to_string_lossy()
            .ends_with("Peek Panel.app/Contents/MacOS/peek-panel")
            && written > 0
        {
            found_binary = true;
        }
    }

    let app_path = staged_dir.join("Peek Panel.app");
    let binary_path = app_path
        .join("Contents")
        .join("MacOS")
        .join("peek-panel");
    let length = fs::metadata(&binary_path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    if !found_binary || length == 0 {
        return Err(crate::tr!("updater.app_binary_missing").into_owned());
    }
    Ok(app_path)
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn stage_downloaded_update(
    _archive_path: &Path,
    _staged_dir: &Path,
) -> Result<PathBuf, String> {
    Err(crate::tr!("updater.platform_auto_unsupported").into_owned())
}

/// 在后台线程中执行一次手动检查，完成后回调最终状态（设置页 Toast 用；托盘等调用方仍保持静默）
pub fn spawn_check_with_completion<F>(manager: Arc<UpdateManager>, repo: String, on_done: F)
where
    F: FnOnce(UpdateStatus) + Send + 'static,
{
    let callback = Arc::new(Mutex::new(Some(on_done)));
    let callback_thread = Arc::clone(&callback);
    let thread_manager = Arc::clone(&manager);
    let spawned = std::thread::Builder::new()
        .name("peek-panel-update-op".to_string())
        .spawn(move || {
            let status = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(async move { thread_manager.check(&repo).await }),
                Err(_) => thread_manager.fail(
                    UpdateErrorCode::Network,
                    crate::tr!("updater.client_init_failed").into_owned(),
                ),
            };
            let callback = callback_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(callback) = callback {
                callback(status);
            }
        });
    if spawned.is_err() {
        let status = manager.fail(
            UpdateErrorCode::Network,
            crate::tr!("updater.client_init_failed").into_owned(),
        );
        let callback = callback.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(callback) = callback {
            callback(status);
        }
    }
}

/// 在后台线程中执行一次手动检查（静默调用入口）
#[cfg(target_os = "windows")]
pub fn spawn_check(manager: Arc<UpdateManager>, repo: String) {
    spawn_check_with_completion(manager, repo, |_| {});
}

/// 在后台线程中执行一次下载与解包，完成后回调最终状态（设置页 Toast 用；托盘等调用方仍保持静默）
pub fn spawn_download_with_completion<F>(manager: Arc<UpdateManager>, on_done: F)
where
    F: FnOnce(UpdateStatus) + Send + 'static,
{
    let callback = Arc::new(Mutex::new(Some(on_done)));
    let callback_thread = Arc::clone(&callback);
    let thread_manager = Arc::clone(&manager);
    let spawned = std::thread::Builder::new()
        .name("peek-panel-update-op".to_string())
        .spawn(move || {
            let status = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt.block_on(async move { thread_manager.download_update().await }),
                Err(_) => thread_manager.fail(
                    UpdateErrorCode::Network,
                    crate::tr!("updater.client_init_failed").into_owned(),
                ),
            };
            let callback = callback_thread
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
            if let Some(callback) = callback {
                callback(status);
            }
        });
    if spawned.is_err() {
        let status = manager.fail(
            UpdateErrorCode::Network,
            crate::tr!("updater.client_init_failed").into_owned(),
        );
        let callback = callback.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(callback) = callback {
            callback(status);
        }
    }
}

/// 启动发布版后台静默检查线程（Debug 构建不自动联网检查）
pub fn start_background_checker<F>(manager: Arc<UpdateManager>, repo_provider: F)
where
    F: Fn() -> String + Send + Sync + 'static,
{
    #[cfg(debug_assertions)]
    {
        let _ = (manager, repo_provider);
        // 仅保留引用避免 Debug 构建下未使用告警，不实际启动后台检查线程或联网
        let _ = UpdateManager::auto_check_and_download;
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = std::thread::Builder::new()
            .name("peek-panel-updater".to_string())
            .spawn(move || {
                let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    return;
                };
                rt.block_on(async move {
                    tokio::time::sleep(FIRST_CHECK_DELAY).await;
                    loop {
                        let repo = repo_provider();
                        let _ = manager.auto_check_and_download(&repo).await;
                        tokio::time::sleep(CHECK_INTERVAL).await;
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(0);
            let id = COUNTER.fetch_add(1, AtomicOrdering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|duration| duration.as_nanos())
                .unwrap_or(0);
            let path = std::env::temp_dir().join(format!(
                "tmpfile-AI-peek-updater-{label}-{}-{nanos}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    #[derive(Clone)]
    struct MockRoute {
        status: u16,
        body: Vec<u8>,
        chunk_size: usize,
        delay: Duration,
    }

    struct MockServer {
        base_url: String,
        routes: Arc<std::sync::Mutex<HashMap<String, MockRoute>>>,
        task: tokio::task::JoinHandle<()>,
    }

    impl MockServer {
        fn set_route(&self, path: &str, route: MockRoute) {
            self.routes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .insert(path.to_string(), route);
        }

        fn remove_route(&self, path: &str) {
            self.routes
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(path);
        }
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.task.abort();
        }
    }

    fn spawn_mock(listener: TcpListener, routes: HashMap<String, MockRoute>) -> MockServer {
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        let routes = Arc::new(std::sync::Mutex::new(routes));
        let routes_for_task = Arc::clone(&routes);
        let task = tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let routes = Arc::clone(&routes_for_task);
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 4096];
                    let Ok(read) = socket.read(&mut buffer).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    let request = String::from_utf8_lossy(&buffer[..read]);
                    let path = request
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("/");
                    let route = routes
                        .lock()
                        .unwrap_or_else(|error| error.into_inner())
                        .get(path)
                        .cloned();
                    let Some(route) = route else {
                        let _ = socket
                            .write_all(
                                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                            )
                            .await;
                        let _ = socket.shutdown().await;
                        return;
                    };
                    let reason = if route.status == 200 { "OK" } else { "Error" };
                    let header = format!(
                        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n",
                        route.status,
                        reason,
                        route.body.len()
                    );
                    if socket.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    let chunk_size = route.chunk_size.max(1);
                    for chunk in route.body.chunks(chunk_size) {
                        if socket.write_all(chunk).await.is_err() {
                            return;
                        }
                        let _ = socket.flush().await;
                        if !route.delay.is_zero() {
                            tokio::time::sleep(route.delay).await;
                        }
                    }
                    let _ = socket.shutdown().await;
                });
            }
        });
        MockServer {
            base_url,
            routes,
            task,
        }
    }

    fn platform_asset() -> &'static str {
        #[cfg(target_os = "windows")]
        {
            "peek-panel-windows-x64.exe"
        }
        #[cfg(target_os = "macos")]
        {
            "peek-panel-macos-arm64.tar.gz"
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            "peek-panel-unsupported.bin"
        }
    }

    fn sample_manifest(base: &str, version: &str, archive: &[u8]) -> String {
        let digest = Sha256::digest(archive);
        let sha256 = hex_encode(&digest);
        let asset = platform_asset();
        let mut platforms = serde_json::Map::new();
        platforms.insert(
            target_key().to_string(),
            serde_json::json!({
                "asset": asset,
                "url": format!("{base}/releases/download/v{version}/{asset}"),
                "sha256": sha256,
                "size": archive.len(),
            }),
        );
        serde_json::json!({
            "version": version,
            "tag": format!("v{version}"),
            "notes": "### 更新说明\n\n- 测试更新内容",
            "pub_date": "2026-12-15T00:00:00Z",
            "platforms": platforms,
        })
        .to_string()
    }

    fn test_manager(cache_root: &Path, base: &str) -> Arc<UpdateManager> {
        let transport = TransportConfig {
            manifest_url_template: format!("{base}/releases/latest/download/latest.json"),
            download_prefix_template: format!("{base}/releases/download/"),
            allow_insecure_http: true,
        };
        Arc::new(UpdateManager::with_config(
            cache_root.to_path_buf(),
            transport,
        ))
    }

    fn pseudo_random_bytes(length: usize) -> Vec<u8> {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut output = Vec::with_capacity(length);
        for _ in 0..length {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            output.push((state >> 33) as u8);
        }
        output
    }

    #[cfg(target_os = "windows")]
    fn build_archive(payload: &[u8]) -> Vec<u8> {
        payload.to_vec()
    }

    #[cfg(target_os = "macos")]
    fn build_archive(payload: &[u8]) -> Vec<u8> {
        let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(
                &mut header,
                "Peek Panel.app/Contents/MacOS/peek-panel",
                payload,
            )
            .unwrap();
        let encoder = builder.into_inner().unwrap();
        encoder.finish().unwrap()
    }

    #[cfg(target_os = "windows")]
    fn read_staged_binary(path: &Path) -> Vec<u8> {
        fs::read(path).unwrap()
    }

    #[cfg(target_os = "macos")]
    fn read_staged_binary(path: &Path) -> Vec<u8> {
        fs::read(path.join("Contents").join("MacOS").join("peek-panel")).unwrap()
    }

    #[test]
    fn semver_compare_handles_boundaries() {
        assert!(is_newer_version("0.1.0", "0.1.1"));
        assert!(is_newer_version("0.9.9", "0.10.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0"));
        assert!(!is_newer_version("0.1.1", "0.1.0"));
        assert!(is_newer_version("v0.1.0", "v0.2.0"));
        assert!(is_newer_version("0.1.0-beta.1", "0.1.0"));
        assert!(!is_newer_version("0.1.0", "0.1.0-beta.1"));
        assert!(is_newer_version("0.1.0-alpha", "0.1.0-beta"));
        assert!(is_newer_version("0.1.0-alpha.1", "0.1.0-alpha.beta"));
        assert!(is_newer_version("0.1.0", "1.0.0+build.7"));
        assert!(!is_newer_version("0.1.0", "not-a-version"));
        assert!(SemVer::parse("1.2").is_none());
        assert!(SemVer::parse("01.2.3").is_none());
        assert!(SemVer::parse("1.2.3-").is_none());
        assert!(SemVer::parse("1.2.3+").is_none());
    }

    #[test]
    fn manifest_validation_rejects_invalid_manifest() {
        let transport = TransportConfig::default();
        let repo = "owner/repo";
        let url = "https://github.com/owner/repo/releases/download/v9.9.9/peek-panel-windows-x64.exe";
        let sha = "A".repeat(64);

        let mut platforms = serde_json::Map::new();
        platforms.insert(
            target_key().to_string(),
            serde_json::json!({"asset": "x", "url": url, "sha256": sha, "size": 10}),
        );
        let valid = serde_json::json!({
            "version": "9.9.9",
            "tag": "v9.9.9",
            "notes": "notes",
            "pub_date": "2026-12-15T00:00:00Z",
            "platforms": platforms,
        })
        .to_string();
        let parsed = parse_and_validate_manifest(&valid, repo, &transport).unwrap();
        assert_eq!(parsed.version_text, "9.9.9");
        assert_eq!(parsed.platform.sha256, "a".repeat(64));

        let platforms_with = |entry_url: &str, entry_sha: &str| {
            let mut map = serde_json::Map::new();
            map.insert(
                target_key().to_string(),
                serde_json::json!({"url": entry_url, "sha256": entry_sha}),
            );
            map
        };

        let invalid_version = serde_json::json!({
            "version": "9.9",
            "platforms": platforms_with(url, &sha),
        })
        .to_string();
        assert_eq!(
            parse_and_validate_manifest(&invalid_version, repo, &transport)
                .unwrap_err()
                .0,
            UpdateErrorCode::ManifestInvalid
        );

        let mut other_platforms = serde_json::Map::new();
        other_platforms.insert(
            format!("other-{}", target_key()),
            serde_json::json!({"url": url, "sha256": sha}),
        );
        let missing_platform = serde_json::json!({
            "version": "9.9.9",
            "platforms": other_platforms,
        })
        .to_string();
        assert_eq!(
            parse_and_validate_manifest(&missing_platform, repo, &transport)
                .unwrap_err()
                .0,
            UpdateErrorCode::PlatformUnsupported
        );

        for bad_sha in ["1234", &"g".repeat(64), &"a".repeat(63)] {
            let manifest = serde_json::json!({
                "version": "9.9.9",
                "platforms": platforms_with(url, bad_sha),
            })
            .to_string();
            assert_eq!(
                parse_and_validate_manifest(&manifest, repo, &transport)
                    .unwrap_err()
                    .0,
                UpdateErrorCode::ManifestInvalid
            );
        }

        for bad_url in [
            "http://github.com/owner/repo/releases/download/v9.9.9/x.exe",
            "https://evil.example/owner/repo/releases/download/v9.9.9/x.exe",
            "https://github.com/other/repo/releases/download/v9.9.9/x.exe",
        ] {
            let manifest = serde_json::json!({
                "version": "9.9.9",
                "platforms": platforms_with(bad_url, &sha),
            })
            .to_string();
            assert_eq!(
                parse_and_validate_manifest(&manifest, repo, &transport)
                    .unwrap_err()
                    .0,
                UpdateErrorCode::TransportUnsafe
            );
        }

        assert_eq!(
            parse_and_validate_manifest("{not-json", repo, &transport)
                .unwrap_err()
                .0,
            UpdateErrorCode::ManifestInvalid
        );
    }

    #[test]
    fn redirect_policy_rejects_non_https_in_production() {
        assert!(!is_redirect_scheme_allowed(false, "http"));
        assert!(is_redirect_scheme_allowed(false, "https"));
        assert!(!is_redirect_scheme_allowed(false, "ftp"));
        assert!(is_redirect_scheme_allowed(true, "http"));
    }

    #[tokio::test]
    async fn mock_404_maps_to_no_release_yet() {
        let temp = TempDir::new("no-release");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = spawn_mock(listener, HashMap::new());
        let manager = test_manager(temp.path(), &server.base_url);
        let result = manager.check("owner/repo").await;
        assert_eq!(result.phase, UpdatePhase::Error);
        assert_eq!(result.error_code, Some(UpdateErrorCode::NoReleaseYet));
    }

    #[test]
    fn archive_entry_path_validation_blocks_traversal() {
        assert!(validate_archive_entry_path("../evil.txt").is_err());
        assert!(validate_archive_entry_path("a/../../evil.txt").is_err());
        assert!(validate_archive_entry_path("/etc/passwd").is_err());
        assert!(validate_archive_entry_path("C:\\Windows\\evil.txt").is_err());
        assert!(validate_archive_entry_path("").is_err());
        let ok = validate_archive_entry_path("./Peek Panel.app/Contents/MacOS/peek-panel").unwrap();
        assert_eq!(
            ok,
            PathBuf::from("Peek Panel.app")
                .join("Contents")
                .join("MacOS")
                .join("peek-panel")
        );
    }

    #[test]
    fn cleanup_removes_old_version_directories() {
        let temp = TempDir::new("cleanup");
        for name in ["v0.0.1", "v0.1.0", "v9.9.9", "unrelated"] {
            fs::create_dir_all(temp.path().join(name)).unwrap();
        }
        cleanup_old_updates(temp.path(), "0.1.0");
        assert!(!temp.path().join("v0.0.1").exists());
        assert!(temp.path().join("v0.1.0").exists());
        assert!(temp.path().join("v9.9.9").exists());
        assert!(temp.path().join("unrelated").exists());
    }

    #[tokio::test]
    async fn busy_operation_returns_busy_without_clobbering_status() {
        let temp = TempDir::new("busy");
        let manager = test_manager(temp.path(), "http://127.0.0.1:1");
        let guard = manager.operation.try_lock().unwrap();
        let result = manager.check("owner/repo").await;
        assert_eq!(result.phase, UpdatePhase::Error);
        assert_eq!(result.error_code, Some(UpdateErrorCode::Busy));
        assert_eq!(manager.status().phase, UpdatePhase::Idle);
        drop(guard);
    }

    #[tokio::test]
    async fn repo_not_configured_is_reported() {
        let temp = TempDir::new("repo");
        let manager = test_manager(temp.path(), "http://127.0.0.1:1");
        let result = manager.check("").await;
        assert_eq!(result.phase, UpdatePhase::Error);
        assert_eq!(result.error_code, Some(UpdateErrorCode::RepoNotConfigured));
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mock_download_streams_verifies_and_stages() {
        let temp = TempDir::new("stream");
        let payload = pseudo_random_bytes(96 * 1024);
        let archive = build_archive(&payload);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = sample_manifest(&base, "9.9.9", &archive);
        let asset_path = format!("/releases/download/v9.9.9/{}", platform_asset());
        let mut routes = HashMap::new();
        routes.insert(
            "/releases/latest/download/latest.json".to_string(),
            MockRoute {
                status: 200,
                body: manifest.into_bytes(),
                chunk_size: 4096,
                delay: Duration::ZERO,
            },
        );
        routes.insert(
            asset_path,
            MockRoute {
                status: 200,
                body: archive.clone(),
                chunk_size: 16 * 1024,
                delay: Duration::from_millis(90),
            },
        );
        let server = spawn_mock(listener, routes);
        let manager = test_manager(temp.path(), &server.base_url);

        let checked = manager.check("owner/repo").await;
        assert_eq!(checked.phase, UpdatePhase::Available);
        assert_eq!(checked.latest_version.as_deref(), Some("9.9.9"));
        assert_eq!(checked.release_tag.as_deref(), Some("v9.9.9"));
        assert_eq!(
            checked.notes.as_deref(),
            Some("### 更新说明\n\n- 测试更新内容")
        );
        assert_eq!(checked.total_bytes, Some(archive.len() as u64));

        let manager_task = Arc::clone(&manager);
        let download = tokio::spawn(async move { manager_task.download_update().await });
        let mut saw_partial = false;
        let deadline = Instant::now() + Duration::from_secs(15);
        while !download.is_finished() {
            let status = manager.status();
            if status.phase == UpdatePhase::Downloading
                && status.downloaded_bytes > 0
                && status.downloaded_bytes < archive.len() as u64
            {
                saw_partial = true;
            }
            assert!(Instant::now() < deadline, "等待下载完成超时");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let result = download.await.unwrap();
        assert_eq!(result.phase, UpdatePhase::Ready, "unexpected status: {result:?}");
        assert_eq!(result.error_code, None);
        assert_eq!(result.downloaded_bytes, archive.len() as u64);
        assert_eq!(result.total_bytes, Some(archive.len() as u64));
        assert!(saw_partial, "应观察到流式下载进度累加");
        let staged_path = result.staged_path.clone().expect("staged_path");
        assert!(staged_path.exists());
        assert_eq!(read_staged_binary(&staged_path), payload);
        let tag_dir = temp.path().join("v9.9.9");
        assert!(!tag_dir.join("download.tmp").exists());

        // Ready 缓存保护：再次检查同版本清单不覆盖已下载包
        let recheck = manager.check("owner/repo").await;
        assert_eq!(recheck.phase, UpdatePhase::Ready);
        assert_eq!(recheck.staged_path.as_deref(), Some(staged_path.as_path()));
        assert_eq!(recheck.downloaded_bytes, archive.len() as u64);
        assert!(staged_path.exists());

        // 安装失败保留缓存以支持重试
        assert!(manager.begin_install().is_ok());
        assert_eq!(manager.status().phase, UpdatePhase::Installing);
        manager.report_install_failed("模拟安装失败");
        let failed = manager.status();
        assert_eq!(failed.phase, UpdatePhase::Error);
        assert_eq!(failed.error_code, Some(UpdateErrorCode::InstallFailed));
        assert_eq!(failed.staged_path.as_deref(), Some(staged_path.as_path()));
        assert!(staged_path.exists());
        assert!(manager.begin_install().is_ok());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mock_download_rejects_tampered_and_truncated_archive() {
        let payload = pseudo_random_bytes(48 * 1024);
        let archive = build_archive(&payload);
        let mut tampered = archive.clone();
        let middle = tampered.len() / 2;
        tampered[middle] ^= 0xff;
        let truncated = archive[..archive.len() / 2].to_vec();

        for (label, served) in [("tampered", tampered), ("truncated", truncated)] {
            let temp = TempDir::new(label);
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let manifest = sample_manifest(&base, "9.9.9", &archive);
            let asset_path = format!("/releases/download/v9.9.9/{}", platform_asset());
            let mut routes = HashMap::new();
            routes.insert(
                "/releases/latest/download/latest.json".to_string(),
                MockRoute {
                    status: 200,
                    body: manifest.into_bytes(),
                    chunk_size: 4096,
                    delay: Duration::ZERO,
                },
            );
            routes.insert(
                asset_path,
                MockRoute {
                    status: 200,
                    body: served,
                    chunk_size: 8192,
                    delay: Duration::ZERO,
                },
            );
            let server = spawn_mock(listener, routes);
            let manager = test_manager(temp.path(), &server.base_url);
            assert_eq!(manager.check("owner/repo").await.phase, UpdatePhase::Available);
            let result = manager.download_update().await;
            assert_eq!(result.phase, UpdatePhase::Error);
            assert_eq!(result.error_code, Some(UpdateErrorCode::HashMismatch));
            assert_eq!(result.staged_path, None);
            assert!(!temp.path().join("v9.9.9").join("download.tmp").exists());
            assert!(!temp.path().join("v9.9.9").join("staged").exists());
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn hash_mismatch_failure_allows_direct_download_retry() {
        let temp = TempDir::new("retry");
        let payload = pseudo_random_bytes(32 * 1024);
        let archive = build_archive(&payload);
        let mut tampered = archive.clone();
        let middle = tampered.len() / 2;
        tampered[middle] ^= 0xff;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = sample_manifest(&base, "9.9.9", &archive);
        let asset_path = format!("/releases/download/v9.9.9/{}", platform_asset());
        let mut routes = HashMap::new();
        routes.insert(
            "/releases/latest/download/latest.json".to_string(),
            MockRoute {
                status: 200,
                body: manifest.into_bytes(),
                chunk_size: 4096,
                delay: Duration::ZERO,
            },
        );
        routes.insert(
            asset_path.clone(),
            MockRoute {
                status: 200,
                body: tampered,
                chunk_size: 8192,
                delay: Duration::ZERO,
            },
        );
        let server = spawn_mock(listener, routes);
        let manager = test_manager(temp.path(), &server.base_url);

        let checked = manager.check("owner/repo").await;
        assert_eq!(checked.phase, UpdatePhase::Available);
        assert!(checked.can_download);

        let failed = manager.download_update().await;
        assert_eq!(failed.phase, UpdatePhase::Error);
        assert_eq!(failed.error_code, Some(UpdateErrorCode::HashMismatch));
        assert!(failed.can_download);
        assert!(manager.status().can_download);
        assert!(manager.data().pending.is_some());
        assert!(!temp.path().join("v9.9.9").join("download.tmp").exists());

        // 失败后无需重新检查清单，直接重试下载即可成功
        server.set_route(
            &asset_path,
            MockRoute {
                status: 200,
                body: archive.clone(),
                chunk_size: 8192,
                delay: Duration::ZERO,
            },
        );
        let ready = manager.download_update().await;
        assert_eq!(ready.phase, UpdatePhase::Ready, "unexpected status: {ready:?}");
        assert_eq!(ready.error_code, None);
        let staged_path = ready.staged_path.expect("staged_path");
        assert_eq!(read_staged_binary(&staged_path), payload);
        assert!(!temp.path().join("v9.9.9").join("download.tmp").exists());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn manifest_route(body: String) -> MockRoute {
        MockRoute {
            status: 200,
            body: body.into_bytes(),
            chunk_size: 4096,
            delay: Duration::ZERO,
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    fn asset_route(body: Vec<u8>) -> MockRoute {
        MockRoute {
            status: 200,
            body,
            chunk_size: 16 * 1024,
            delay: Duration::ZERO,
        }
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    async fn spawn_release_mock(version: &str, archive: &[u8]) -> (MockServer, String) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let manifest = sample_manifest(&base, version, archive);
        let asset_path = format!("/releases/download/v{version}/{}", platform_asset());
        let mut routes = HashMap::new();
        routes.insert(
            "/releases/latest/download/latest.json".to_string(),
            manifest_route(manifest),
        );
        routes.insert(asset_path.clone(), asset_route(archive.to_vec()));
        let server = spawn_mock(listener, routes);
        (server, asset_path)
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_check_and_download_stages_and_enqueues_notification() {
        let temp = TempDir::new("auto-notify");
        let payload = pseudo_random_bytes(16 * 1024);
        let archive = build_archive(&payload);
        let (server, _asset_path) = spawn_release_mock("9.9.9", &archive).await;
        let manager = test_manager(temp.path(), &server.base_url);

        assert!(!manager.has_pending_ready_notification());
        let result = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(result.phase, UpdatePhase::Ready, "unexpected status: {result:?}");
        assert!(manager.has_pending_ready_notification());
        let notif = manager.take_ready_notification().expect("应入队就绪通知");
        assert_eq!(notif.version, "9.9.9");
        assert_eq!(notif.tag, "v9.9.9");
        assert!(!manager.has_pending_ready_notification());
        assert!(manager.take_ready_notification().is_none());
        let staged_path = result.staged_path.expect("staged_path");
        assert_eq!(read_staged_binary(&staged_path), payload);
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_check_same_version_does_not_redownload_or_renotify() {
        let temp = TempDir::new("auto-same");
        let payload = pseudo_random_bytes(16 * 1024);
        let archive = build_archive(&payload);
        let (server, asset_path) = spawn_release_mock("9.9.9", &archive).await;
        let manager = test_manager(temp.path(), &server.base_url);

        let first = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(first.phase, UpdatePhase::Ready);
        assert!(manager.take_ready_notification().is_some());

        // 移除下载路由：若发生重复下载会转为错误而非 Ready
        server.remove_route(&asset_path);
        let second = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(second.phase, UpdatePhase::Ready, "unexpected status: {second:?}");
        assert!(!manager.has_pending_ready_notification());
        assert!(manager.take_ready_notification().is_none());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_check_new_release_downloads_and_notifies_again() {
        let temp = TempDir::new("auto-newer");
        let payload = pseudo_random_bytes(12 * 1024);
        let archive = build_archive(&payload);
        let (server, _asset_path) = spawn_release_mock("9.9.9", &archive).await;
        let manager = test_manager(temp.path(), &server.base_url);

        let first = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(first.phase, UpdatePhase::Ready);
        let first_notif = manager.take_ready_notification().expect("首次通知");
        assert_eq!(first_notif.version, "9.9.9");

        let newer_payload = pseudo_random_bytes(24 * 1024);
        let newer_archive = build_archive(&newer_payload);
        let manifest = sample_manifest(&server.base_url, "9.10.0", &newer_archive);
        server.set_route(
            "/releases/latest/download/latest.json",
            manifest_route(manifest),
        );
        let newer_asset_path =
            format!("/releases/download/v9.10.0/{}", platform_asset());
        server.set_route(
            &newer_asset_path,
            asset_route(newer_archive),
        );

        let second = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(second.phase, UpdatePhase::Ready, "unexpected status: {second:?}");
        assert_eq!(second.latest_version.as_deref(), Some("9.10.0"));
        let second_notif = manager.take_ready_notification().expect("新版本通知");
        assert_eq!(second_notif.version, "9.10.0");
        assert_eq!(second_notif.tag, "v9.10.0");
        let staged_path = second.staged_path.expect("staged_path");
        assert_eq!(read_staged_binary(&staged_path), newer_payload);
        assert!(!temp.path().join("v9.9.9").exists());
    }

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn auto_check_download_failure_skips_notification_and_recovers() {
        let temp = TempDir::new("auto-recover");
        let payload = pseudo_random_bytes(20 * 1024);
        let archive = build_archive(&payload);
        let (server, asset_path) = spawn_release_mock("9.9.9", &archive).await;
        let manager = test_manager(temp.path(), &server.base_url);

        server.set_route(
            &asset_path,
            MockRoute {
                status: 500,
                body: Vec::new(),
                chunk_size: 8192,
                delay: Duration::ZERO,
            },
        );
        let failed = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(failed.phase, UpdatePhase::Error);
        assert_eq!(failed.error_code, Some(UpdateErrorCode::Network));
        assert!(!manager.has_pending_ready_notification());
        assert!(manager.take_ready_notification().is_none());

        // 恢复资产后下一轮自动检查应重新下载成功并通知
        server.set_route(&asset_path, asset_route(archive));
        let ready = manager.auto_check_and_download("owner/repo").await;
        assert_eq!(ready.phase, UpdatePhase::Ready, "unexpected status: {ready:?}");
        let notif = manager.take_ready_notification().expect("恢复后通知");
        assert_eq!(notif.version, "9.9.9");
        assert_eq!(notif.tag, "v9.9.9");
        let staged_path = ready.staged_path.expect("staged_path");
        assert_eq!(read_staged_binary(&staged_path), payload);
    }

    #[cfg(debug_assertions)]
    #[test]
    fn dev_updates_root_dir_uses_isolated_slug() {
        let dir = updates_root_dir();
        assert!(dir.to_string_lossy().contains("peek-panel-dev"));
    }
}
