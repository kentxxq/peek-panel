//! 自定义 HTTP 源：配置模型、请求构造、JSONPath / 正则提取、测试请求与脱敏辅助。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::core::logging;
use crate::core::model::ProviderStatus;
use crate::core::scheduler::SnapshotStore;

pub const CUSTOM_TIMEOUT: Duration = Duration::from_secs(12);
pub const CUSTOM_MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
pub const CUSTOM_POLL_MIN_SECS: u64 = 15;
pub const CUSTOM_POLL_DEFAULT_SECS: u64 = 60;
pub const CUSTOM_PREVIEW_CHARS: usize = 300;

fn default_group() -> u32 {
    1
}

fn default_extractor() -> CustomExtractor {
    CustomExtractor::JsonPath {
        expression: "$".to_string(),
    }
}

/// 自定义源 HTTP 方法
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CustomMethod {
    #[default]
    #[serde(rename = "GET", alias = "get")]
    Get,
    #[serde(rename = "POST", alias = "post")]
    Post,
    #[serde(rename = "PUT", alias = "put")]
    Put,
    #[serde(rename = "PATCH", alias = "patch")]
    Patch,
    #[serde(rename = "DELETE", alias = "delete")]
    Delete,
}

impl CustomMethod {
    pub const ALL: [CustomMethod; 5] = [
        Self::Get,
        Self::Post,
        Self::Put,
        Self::Patch,
        Self::Delete,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    pub fn supports_body(self) -> bool {
        matches!(self, Self::Post | Self::Put | Self::Patch)
    }
}

/// 鉴权方式
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomAuth {
    #[default]
    None,
    Bearer {
        #[serde(default)]
        token: String,
    },
    ApiKey {
        #[serde(default)]
        header_name: String,
        #[serde(default)]
        value: String,
    },
}

/// 自定义请求头键值对（保持顺序便于设置页编辑）
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomHeader {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
}

/// 提取器：JSONPath 或正则捕获组
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomExtractor {
    JsonPath {
        #[serde(default)]
        expression: String,
    },
    Regex {
        #[serde(default)]
        pattern: String,
        #[serde(default = "default_group")]
        group: u32,
    },
}

impl Default for CustomExtractor {
    fn default() -> Self {
        default_extractor()
    }
}

/// 内置预设提取规则定义
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PresetExtractor {
    JsonPath(&'static str),
    Regex { pattern: &'static str, group: u32 },
}

impl PresetExtractor {
    pub fn to_extractor(self) -> CustomExtractor {
        match self {
            Self::JsonPath(expression) => CustomExtractor::JsonPath {
                expression: expression.to_string(),
            },
            Self::Regex { pattern, group } => CustomExtractor::Regex {
                pattern: pattern.to_string(),
                group,
            },
        }
    }
}

/// 内置预设的可选接口地址：每个地址自带默认提取规则，切换地址时自动匹配
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PresetEndpoint {
    pub id: &'static str,
    pub label_key: &'static str,
    pub url: &'static str,
    pub extractor: PresetExtractor,
}

impl PresetEndpoint {
    pub fn label(&self) -> String {
        match self.id {
            "uni_kentxxq" => crate::tr!("custom.preset.public_ip.endpoint.uni").into_owned(),
            "ipify" => "api.ipify.org".to_string(),
            "ip_sb" => "ip.sb".to_string(),
            "ifconfig_me" => "ifconfig.me".to_string(),
            other => other.to_string(),
        }
    }
}

/// 内置自定义源预设定义（集中注册，新增预设只需追加定义与文案）
#[derive(Clone, Copy, Debug)]
pub struct CustomPreset {
    pub id: &'static str,
    /// 默认写入 `sources[].id` 的稳定标识（与用户自定义源冲突时自动追加后缀）
    pub source_id: &'static str,
    pub name_key: &'static str,
    pub description_key: &'static str,
    pub poll_interval_secs: u64,
    pub endpoints: &'static [PresetEndpoint],
}

impl CustomPreset {
    pub fn display_name(&self) -> String {
        match self.id {
            PUBLIC_IP_PRESET_ID => crate::tr!("custom.preset.public_ip.name").into_owned(),
            _ => self.name_key.to_string(),
        }
    }

    pub fn description(&self) -> String {
        match self.id {
            PUBLIC_IP_PRESET_ID => crate::tr!("custom.preset.public_ip.description").into_owned(),
            _ => self.description_key.to_string(),
        }
    }

    pub fn default_endpoint(&self) -> Option<&'static PresetEndpoint> {
        self.endpoints.first()
    }

    pub fn endpoint(&self, endpoint_id: &str) -> Option<&'static PresetEndpoint> {
        self.endpoints
            .iter()
            .find(|endpoint| endpoint.id == endpoint_id)
    }
}

pub const PUBLIC_IP_PRESET_ID: &str = "public_ip";
pub const PUBLIC_IP_SOURCE_ID: &str = "preset-public-ip";

const PUBLIC_IP_ENDPOINTS: &[PresetEndpoint] = &[
    PresetEndpoint {
        id: "uni_kentxxq",
        label_key: "custom.preset.public_ip.endpoint.uni",
        url: "https://uni.kentxxq.com/tools/ip",
        // 默认接口以 text/plain 返回 JSON，JSONPath 直接解析响应体而不依赖 Content-Type
        extractor: PresetExtractor::JsonPath("$.ip"),
    },
    PresetEndpoint {
        id: "ipify",
        label_key: "custom.preset.public_ip.endpoint.ipify",
        url: "https://api.ipify.org?format=json",
        extractor: PresetExtractor::JsonPath("$.ip"),
    },
    PresetEndpoint {
        id: "ip_sb",
        label_key: "custom.preset.public_ip.endpoint.ip_sb",
        url: "https://ip.sb",
        extractor: PresetExtractor::Regex {
            pattern: r"([0-9A-Fa-f:.]+)",
            group: 1,
        },
    },
    PresetEndpoint {
        id: "ifconfig_me",
        label_key: "custom.preset.public_ip.endpoint.ifconfig_me",
        url: "https://ifconfig.me/ip",
        extractor: PresetExtractor::Regex {
            pattern: r"([0-9A-Fa-f:.]+)",
            group: 1,
        },
    },
];

pub const PUBLIC_IP_PRESET: CustomPreset = CustomPreset {
    id: PUBLIC_IP_PRESET_ID,
    source_id: PUBLIC_IP_SOURCE_ID,
    name_key: "custom.preset.public_ip.name",
    description_key: "custom.preset.public_ip.description",
    poll_interval_secs: CUSTOM_POLL_DEFAULT_SECS,
    endpoints: PUBLIC_IP_ENDPOINTS,
};

/// 全部内置预设注册表
pub const CUSTOM_PRESETS: &[CustomPreset] = &[PUBLIC_IP_PRESET];

pub fn preset_by_id(id: &str) -> Option<&'static CustomPreset> {
    CUSTOM_PRESETS.iter().find(|preset| preset.id == id)
}

/// 基于预设定义构造默认源配置（`enabled` 由调用方按需设置，默认关闭由配置缺省保证）
pub fn build_preset_source(
    preset: &CustomPreset,
    endpoint: Option<&'static PresetEndpoint>,
) -> CustomSourceConfig {
    let endpoint = endpoint
        .or_else(|| preset.default_endpoint())
        .expect("preset requires at least one endpoint");
    CustomSourceConfig {
        id: preset.source_id.to_string(),
        name: preset.display_name(),
        enabled: true,
        taskbar: false,
        url: endpoint.url.to_string(),
        method: CustomMethod::Get,
        auth: CustomAuth::None,
        headers: Vec::new(),
        body: String::new(),
        extractor: endpoint.extractor.to_extractor(),
        prefix: String::new(),
        suffix: String::new(),
        poll_interval_secs: preset.poll_interval_secs.max(CUSTOM_POLL_MIN_SECS),
        preset: Some(preset.id.to_string()),
        preset_endpoint: Some(endpoint.id.to_string()),
    }
}

/// 单条自定义 HTTP 源配置
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomSourceConfig {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    /// 是否置顶到 Windows 任务栏（默认关闭；启用后默认均在桌面面板与悬停卡片展示）
    pub taskbar: bool,
    pub url: String,
    pub method: CustomMethod,
    pub auth: CustomAuth,
    pub headers: Vec<CustomHeader>,
    pub body: String,
    pub extractor: CustomExtractor,
    pub prefix: String,
    pub suffix: String,
    pub poll_interval_secs: u64,
    /// 内置预设来源 ID（用户自定义源为 None）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    /// 内置预设当前选择的接口地址 ID
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset_endpoint: Option<String>,
}

impl Default for CustomSourceConfig {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            enabled: true,
            taskbar: false,
            url: String::new(),
            method: CustomMethod::Get,
            auth: CustomAuth::None,
            headers: Vec::new(),
            body: String::new(),
            extractor: CustomExtractor::default(),
            prefix: String::new(),
            suffix: String::new(),
            poll_interval_secs: CUSTOM_POLL_DEFAULT_SECS,
            preset: None,
            preset_endpoint: None,
        }
    }
}

impl CustomSourceConfig {
    pub fn clamped_poll_interval_secs(&self) -> u64 {
        self.poll_interval_secs.max(CUSTOM_POLL_MIN_SECS)
    }

    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if name.is_empty() {
            let id = self.id.trim();
            if id.is_empty() {
                "Custom".to_string()
            } else {
                id.to_string()
            }
        } else {
            name.to_string()
        }
    }

    pub fn display_text(&self, raw_value: &str) -> String {
        format!("{}{}{}", self.prefix, raw_value, self.suffix)
    }
}

/// 顶层自定义源配置（`[custom]`）
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomConfig {
    pub enabled: bool,
    pub sources: Vec<CustomSourceConfig>,
}

impl CustomConfig {
    pub fn preset_source(&self, preset_id: &str) -> Option<&CustomSourceConfig> {
        self.sources
            .iter()
            .find(|source| source.preset.as_deref() == Some(preset_id))
    }

    pub fn preset_source_mut(&mut self, preset_id: &str) -> Option<&mut CustomSourceConfig> {
        self.sources
            .iter_mut()
            .find(|source| source.preset.as_deref() == Some(preset_id))
    }

    /// 预设是否生效（总开关开启且预设源启用）；缺省配置下内置预设默认关闭
    pub fn is_preset_enabled(&self, preset_id: &str) -> bool {
        self.enabled
            && self
                .preset_source(preset_id)
                .is_some_and(|source| source.enabled)
    }

    pub fn preset_endpoint_id(&self, preset_id: &str) -> Option<String> {
        let preset = preset_by_id(preset_id)?;
        let source = self.preset_source(preset_id)?;
        if let Some(id) = source.preset_endpoint.as_deref()
            && preset.endpoint(id).is_some()
        {
            return Some(id.to_string());
        }
        preset
            .endpoints
            .iter()
            .find(|endpoint| endpoint.url == source.url)
            .map(|endpoint| endpoint.id.to_string())
            .or_else(|| preset.default_endpoint().map(|endpoint| endpoint.id.to_string()))
    }

    /// 开启/关闭内置预设；首次开启自动补全预设源并打开自定义源总开关，关闭仅停用源不删配置
    pub fn set_preset_enabled(&mut self, preset_id: &str, enabled: bool) -> bool {
        let Some(preset) = preset_by_id(preset_id) else {
            return false;
        };
        if enabled {
            self.enabled = true;
            if let Some(source) = self.preset_source_mut(preset_id) {
                source.enabled = true;
                if source.preset_endpoint.is_none() {
                    let endpoint = preset
                        .endpoints
                        .iter()
                        .find(|endpoint| endpoint.url == source.url)
                        .or_else(|| preset.default_endpoint());
                    if let Some(endpoint) = endpoint {
                        source.url = endpoint.url.to_string();
                        source.extractor = endpoint.extractor.to_extractor();
                        source.preset_endpoint = Some(endpoint.id.to_string());
                    }
                }
            } else {
                let mut source = build_preset_source(&preset, None);
                let base_id = source.id.clone();
                let mut index = 2;
                while self.sources.iter().any(|existing| existing.id == source.id) {
                    source.id = format!("{base_id}-{index}");
                    index += 1;
                }
                self.sources.push(source);
            }
        } else if let Some(source) = self.preset_source_mut(preset_id) {
            source.enabled = false;
        }
        true
    }

    /// 切换预设接口地址，同时更新 URL 与提取规则（JSONPath/正则自动匹配）
    pub fn set_preset_endpoint(&mut self, preset_id: &str, endpoint_id: &str) -> bool {
        let Some(preset) = preset_by_id(preset_id) else {
            return false;
        };
        let Some(endpoint) = preset.endpoint(endpoint_id) else {
            return false;
        };
        if let Some(source) = self.preset_source_mut(preset_id) {
            source.preset_endpoint = Some(endpoint.id.to_string());
            source.url = endpoint.url.to_string();
            source.extractor = endpoint.extractor.to_extractor();
            return true;
        }
        // 尚未启用时也允许预选接口地址：创建默认关闭的预设源并更新地址/提取规则
        let mut source = build_preset_source(&preset, Some(endpoint));
        source.enabled = false;
        let base_id = source.id.clone();
        let mut index = 2;
        while self.sources.iter().any(|existing| existing.id == source.id) {
            source.id = format!("{base_id}-{index}");
            index += 1;
        }
        self.sources.push(source);
        true
    }

    pub fn set_preset_taskbar(&mut self, preset_id: &str, taskbar: bool) -> bool {
        if let Some(source) = self.preset_source_mut(preset_id) {
            source.taskbar = taskbar;
            return true;
        }
        false
    }
}

/// 自定义源运行快照（按源 id 独立保留旧值）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CustomSnapshot {
    pub source_id: String,
    pub display_name: String,
    pub status: ProviderStatus,
    /// 已提取并拼接 prefix/suffix 的展示文本
    pub value: Option<String>,
    pub updated_at: i64,
}

impl CustomSnapshot {
    pub fn has_stale_warning(&self) -> bool {
        !matches!(self.status, ProviderStatus::Ok) && self.value.is_some()
    }
}

/// 自定义源测试请求结果（供设置页「测试请求」即时展示）
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomTestResult {
    pub status_code: Option<u16>,
    pub elapsed_ms: u64,
    pub extracted: Option<String>,
    pub error: Option<String>,
    pub preview: String,
    pub auth_missing: bool,
}

/// 校验自定义源 URL：仅允许 http:// 与 https:// 且包含有效主机名
pub fn validate_url(url: &str) -> Result<reqwest::Url, String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Err(crate::tr!("custom.error.invalid_url").into_owned());
    }
    let parsed =
        reqwest::Url::parse(trimmed).map_err(|_| crate::tr!("custom.error.invalid_url").into_owned())?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none_or(str::is_empty) {
        return Err(crate::tr!("custom.error.invalid_url").into_owned());
    }
    Ok(parsed)
}

/// 拼装最终请求头：鉴权头 + 自定义头（同名后写覆盖） + 自动 JSON Content-Type
pub fn build_request_headers(source: &CustomSourceConfig) -> Vec<(String, String)> {
    let mut headers: Vec<(String, String)> = Vec::new();
    let mut set_or_replace = |key: String, value: String| {
        if key.trim().is_empty() {
            return;
        }
        let key = key.trim().to_string();
        if let Some(existing) = headers
            .iter_mut()
            .find(|(k, _)| k.eq_ignore_ascii_case(&key))
        {
            existing.1 = value;
        } else {
            headers.push((key, value));
        }
    };
    match &source.auth {
        CustomAuth::None => {}
        CustomAuth::Bearer { token } => {
            if !token.is_empty() {
                set_or_replace("Authorization".to_string(), format!("Bearer {token}"));
            }
        }
        CustomAuth::ApiKey {
            header_name,
            value,
        } => {
            if !header_name.trim().is_empty() {
                set_or_replace(header_name.clone(), value.clone());
            }
        }
    }
    for header in &source.headers {
        if header.key.trim().is_empty() {
            continue;
        }
        set_or_replace(header.key.clone(), header.value.clone());
    }
    let needs_json_content_type = source.method.supports_body()
        && !source.body.trim().is_empty()
        && (source.body.trim_start().starts_with('{') || source.body.trim_start().starts_with('['))
        && !headers
            .iter()
            .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
    if needs_json_content_type {
        headers.push(("Content-Type".to_string(), "application/json".to_string()));
    }
    headers
}

/// 提取器执行：JSONPath 取首个匹配值；正则优先指定捕获组，不存在时回退完整匹配组 0
pub fn extract_value(extractor: &CustomExtractor, body: &str) -> Result<String, String> {
    match extractor {
        CustomExtractor::JsonPath { expression } => {
            let json: serde_json::Value = serde_json::from_str(body)
                .map_err(|_| crate::tr!("custom.error.invalid_json").into_owned())?;
            let path = serde_json_path::JsonPath::parse(expression).map_err(|err| {
                crate::tr!(
                    "custom.error.invalid_jsonpath",
                    error = err.to_string()
                )
                .into_owned()
            })?;
            let node = path
                .query(&json)
                .first()
                .ok_or_else(|| crate::tr!("custom.error.not_matched").into_owned())?;
            Ok(match node {
                serde_json::Value::String(text) => text.clone(),
                serde_json::Value::Null => "null".to_string(),
                other => other.to_string(),
            })
        }
        CustomExtractor::Regex { pattern, group } => {
            let regex = regex::Regex::new(pattern).map_err(|err| {
                crate::tr!("custom.error.invalid_regex", error = err.to_string()).into_owned()
            })?;
            let captures = regex
                .captures(body)
                .ok_or_else(|| crate::tr!("custom.error.not_matched").into_owned())?;
            let matched = captures
                .get(*group as usize)
                .or_else(|| captures.get(0))
                .ok_or_else(|| crate::tr!("custom.error.not_matched").into_owned())?;
            Ok(matched.as_str().to_string())
        }
    }
}

/// 日志脱敏后的 URL（移除 query、fragment 与用户密码信息）
#[allow(dead_code)]
pub fn sanitized_url_for_log(url: &str) -> String {
    let Ok(mut parsed) = reqwest::Url::parse(url) else {
        return "[REDACTED_URL]".to_string();
    };
    let _ = parsed.set_password(None);
    let _ = parsed.set_username("");
    parsed.set_query(None);
    parsed.set_fragment(None);
    parsed.to_string()
}

/// 日志文本基础脱敏：Bearer、敏感键值、sk- 凭据与 URL 查询参数
pub fn redact_sensitive_text(text: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut redact_next = false;
    for token in text.split_whitespace() {
        if redact_next {
            out.push("[REDACTED]".to_string());
            redact_next = false;
            continue;
        }
        let lower_token = token.to_ascii_lowercase();
        if lower_token == "bearer" || lower_token.ends_with("=bearer") || lower_token.ends_with(":bearer")
        {
            out.push(token.to_string());
            redact_next = true;
            continue;
        }
        if token.contains("://") {
            if let Ok(mut parsed) = reqwest::Url::parse(token) {
                let _ = parsed.set_password(None);
                let _ = parsed.set_username("");
                if parsed.query().is_some() {
                    parsed.set_query(Some("[REDACTED]"));
                }
                out.push(parsed.to_string());
            } else {
                out.push("[REDACTED_URL]".to_string());
            }
            continue;
        }
        if let Some((key, _value)) = token.split_once('=') {
            let lower_key = key.to_ascii_lowercase();
            if lower_key.contains("token")
                || lower_key.contains("secret")
                || lower_key.contains("password")
                || lower_key.contains("authorization")
                || lower_key.contains("api_key")
                || lower_key.contains("apikey")
                || lower_key.ends_with("key")
            {
                out.push(format!("{key}=[REDACTED]"));
                continue;
            }
        }
        if token.to_ascii_lowercase().starts_with("sk-") && token.len() > 10 {
            out.push("[REDACTED]".to_string());
            continue;
        }
        out.push(token.to_string());
    }
    out.join(" ")
}

fn method_to_reqwest(method: CustomMethod) -> reqwest::Method {
    match method {
        CustomMethod::Get => reqwest::Method::GET,
        CustomMethod::Post => reqwest::Method::POST,
        CustomMethod::Put => reqwest::Method::PUT,
        CustomMethod::Patch => reqwest::Method::PATCH,
        CustomMethod::Delete => reqwest::Method::DELETE,
    }
}

/// 发送一次真实请求并采集测试结果（超时 12 秒、响应体上限 2MB）
pub async fn execute_source(source: &CustomSourceConfig) -> CustomTestResult {
    let started = Instant::now();
    let url = match validate_url(&source.url) {
        Ok(url) => url,
        Err(err) => {
            return CustomTestResult {
                error: Some(err),
                ..Default::default()
            };
        }
    };
    let client = match reqwest::Client::builder().timeout(CUSTOM_TIMEOUT).build() {
        Ok(client) => client,
        Err(err) => {
            return CustomTestResult {
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: Some(
                    crate::tr!("custom.error.client_init", error = err.to_string()).into_owned(),
                ),
                ..Default::default()
            };
        }
    };
    let mut request = client.request(method_to_reqwest(source.method), url);
    for (key, value) in build_request_headers(source) {
        request = request.header(&key, &value);
    }
    if source.method.supports_body() && !source.body.is_empty() {
        request = request.body(source.body.clone());
    }
    let mut response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            return CustomTestResult {
                elapsed_ms: started.elapsed().as_millis() as u64,
                error: Some(
                    crate::tr!(
                        "custom.error.request_failed",
                        error = crate::providers::format_error_chain(&err)
                    )
                    .into_owned(),
                ),
                ..Default::default()
            };
        }
    };
    let status_code = response.status().as_u16();
    let mut bytes: Vec<u8> = Vec::new();
    let mut too_large = false;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                if bytes.len() + chunk.len() > CUSTOM_MAX_BODY_BYTES {
                    let remaining = CUSTOM_MAX_BODY_BYTES.saturating_sub(bytes.len());
                    bytes.extend_from_slice(&chunk[..remaining.min(chunk.len())]);
                    too_large = true;
                    break;
                }
                bytes.extend_from_slice(&chunk);
            }
            Ok(None) => break,
            Err(err) => {
                return CustomTestResult {
                    status_code: Some(status_code),
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    error: Some(
                        crate::tr!(
                            "custom.error.read_failed",
                            error = crate::providers::format_error_chain(&err)
                        )
                        .into_owned(),
                    ),
                    preview: String::new(),
                    auth_missing: false,
                    ..Default::default()
                };
            }
        }
    }
    let elapsed_ms = started.elapsed().as_millis() as u64;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    let preview: String = body.chars().take(CUSTOM_PREVIEW_CHARS).collect();
    if too_large {
        return CustomTestResult {
            status_code: Some(status_code),
            elapsed_ms,
            extracted: None,
            error: Some(crate::tr!("custom.error.body_too_large").into_owned()),
            preview,
            auth_missing: false,
        };
    }
    let auth_missing = matches!(status_code, 401 | 403);
    if !response.status().is_success() {
        let error = if auth_missing {
            crate::tr!("custom.error.auth_status", status = status_code.to_string()).into_owned()
        } else {
            crate::tr!("custom.error.http_status", status = status_code.to_string()).into_owned()
        };
        return CustomTestResult {
            status_code: Some(status_code),
            elapsed_ms,
            extracted: None,
            error: Some(error),
            preview,
            auth_missing,
        };
    }
    match extract_value(&source.extractor, &body) {
        Ok(value) => CustomTestResult {
            status_code: Some(status_code),
            elapsed_ms,
            extracted: Some(value),
            error: None,
            preview,
            auth_missing: false,
        },
        Err(err) => CustomTestResult {
            status_code: Some(status_code),
            elapsed_ms,
            extracted: None,
            error: Some(err),
            preview,
            auth_missing: false,
        },
    }
}

fn outcome_to_snapshot(source: &CustomSourceConfig, result: &CustomTestResult) -> CustomSnapshot {
    let updated_at = chrono::Utc::now().timestamp();
    let display_name = source.display_name();
    if let Some(error) = &result.error {
        let status = if result.auth_missing {
            ProviderStatus::AuthMissing
        } else {
            ProviderStatus::Error(error.clone())
        };
        return CustomSnapshot {
            source_id: source.id.clone(),
            display_name,
            status,
            value: None,
            updated_at,
        };
    }
    CustomSnapshot {
        source_id: source.id.clone(),
        display_name,
        status: ProviderStatus::Ok,
        value: Some(result.extracted.clone().unwrap_or_default()),
        updated_at,
    }
}

async fn run_custom_source(store: std::sync::Arc<SnapshotStore>, source: CustomSourceConfig) {
    let interval = Duration::from_secs(source.clamped_poll_interval_secs());
    loop {
        let started = Instant::now();
        let result = execute_source(&source).await;
        let elapsed_ms = started.elapsed().as_millis();
        let snapshot = outcome_to_snapshot(&source, &result);
        let status_label = match &snapshot.status {
            ProviderStatus::Ok => "ok",
            ProviderStatus::AuthMissing => "auth_missing",
            ProviderStatus::RateLimited => "rate_limited",
            ProviderStatus::Error(_) => "error",
        };
        let source_id = crate::core::custom::redact_sensitive_text(&source.id);
        if matches!(snapshot.status, ProviderStatus::Ok) {
            logging::info(format!(
                "poll custom source={source_id} status={status_label} elapsed_ms={elapsed_ms}"
            ));
        } else {
            let reason = match &snapshot.status {
                ProviderStatus::Error(reason) => redact_sensitive_text(reason),
                _ => String::new(),
            };
            logging::warn(format!(
                "poll custom source={source_id} status={status_label} elapsed_ms={elapsed_ms} error={reason}"
            ));
        }
        store.update_custom(snapshot);
        tokio::time::sleep(interval).await;
    }
}

/// 自定义源后台轮询驱动：配置变化时中止旧任务并重建启用源任务
pub async fn run(store: std::sync::Arc<SnapshotStore>, mut config: watch::Receiver<CustomConfig>) {
    loop {
        let cfg = config.borrow_and_update().clone();
        store.reconcile_custom(&cfg);
        let mut tasks = tokio::task::JoinSet::new();
        if cfg.enabled {
            for source in cfg.sources.iter().filter(|source| source.enabled).cloned() {
                tasks.spawn(run_custom_source(store.clone(), source));
            }
        }
        if tasks.is_empty() {
            let _ = config.changed().await;
        } else {
            tokio::select! {
                _ = config.changed() => {
                    tasks.abort_all();
                }
                _ = tasks.join_next() => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_only_allows_http_and_https() {
        assert!(validate_url("https://example.com/path?x=1").is_ok());
        assert!(validate_url("http://127.0.0.1:8080/test").is_ok());
        assert!(validate_url("file:///etc/passwd").is_err());
        assert!(validate_url("ftp://example.com").is_err());
        assert!(validate_url("javascript:alert(1)").is_err());
        assert!(validate_url("example.com").is_err());
        assert!(validate_url("https://").is_err());
        assert!(validate_url("").is_err());
    }

    #[test]
    fn headers_assembly_applies_bearer_api_key_and_auto_json_content_type() {
        let mut source = CustomSourceConfig {
            method: CustomMethod::Post,
            body: "{\"query\":1}".to_string(),
            auth: CustomAuth::Bearer {
                token: "fake_key".to_string(),
            },
            headers: vec![CustomHeader {
                key: "X-Test".to_string(),
                value: "yes".to_string(),
            }],
            ..Default::default()
        };
        let headers = build_request_headers(&source);
        assert!(headers.contains(&(
            "Authorization".to_string(),
            "Bearer fake_key".to_string()
        )));
        assert!(headers.contains(&("X-Test".to_string(), "yes".to_string())));
        assert!(headers.contains(&("Content-Type".to_string(), "application/json".to_string())));

        source.method = CustomMethod::Get;
        let headers = build_request_headers(&source);
        assert!(!headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")));

        source.method = CustomMethod::Put;
        source.headers.push(CustomHeader {
            key: "content-type".to_string(),
            value: "application/vnd.custom+json".to_string(),
        });
        source.auth = CustomAuth::ApiKey {
            header_name: "X-Api-Key".to_string(),
            value: "fake_secret".to_string(),
        };
        let headers = build_request_headers(&source);
        assert!(headers.contains(&(
            "X-Api-Key".to_string(),
            "fake_secret".to_string()
        )));
        assert!(headers.contains(&(
            "content-type".to_string(),
            "application/vnd.custom+json".to_string()
        )));
        assert_eq!(
            headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                .count(),
            1
        );
    }

    #[test]
    fn language_log_redaction_hides_tokens_headers_and_url_query() {
        let raw = "authorization=Bearer fake_secret token=fake_key url=https://example.com/api?token=fake_key&a=1 sk-abcdefghijk";
        let redacted = redact_sensitive_text(raw);
        assert!(!redacted.contains("fake_secret"));
        assert!(!redacted.contains("fake_key"));
        assert!(!redacted.contains("sk-abcdefghijk"));
        let url = sanitized_url_for_log("https://user:fake_password@example.com/path?secret=fake_key#frag");
        assert!(!url.contains("fake_password"));
        assert!(!url.contains("fake_key"));
        assert!(url.contains("https://example.com/path"));
    }

    #[test]
    fn jsonpath_and_regex_extraction_work_with_group_fallback() {
        let json = r#"{"data":{"usage":{"remaining":42.5,"label":"demo"}}}"#;
        assert_eq!(
            extract_value(
                &CustomExtractor::JsonPath {
                    expression: "$.data.usage.remaining".to_string()
                },
                json
            )
            .unwrap(),
            "42.5"
        );
        assert_eq!(
            extract_value(
                &CustomExtractor::JsonPath {
                    expression: "$.data.usage.label".to_string()
                },
                json
            )
            .unwrap(),
            "demo"
        );
        assert!(extract_value(
            &CustomExtractor::JsonPath {
                expression: "$.missing".to_string()
            },
            json
        )
        .is_err());

        assert_eq!(
            extract_value(
                &CustomExtractor::Regex {
                    pattern: "remaining\"\\s*:\\s*([0-9.]+)".to_string(),
                    group: 1,
                },
                json
            )
            .unwrap(),
            "42.5"
        );
        // 无对应捕获组时回退完整匹配组 0
        assert_eq!(
            extract_value(
                &CustomExtractor::Regex {
                    pattern: "remaining".to_string(),
                    group: 1,
                },
                json
            )
            .unwrap(),
            "remaining"
        );
    }

    #[test]
    fn public_ip_preset_registry_defaults_off_and_enables_with_default_endpoint() {
        let preset = preset_by_id(PUBLIC_IP_PRESET_ID).unwrap();
        assert_eq!(preset.source_id, PUBLIC_IP_SOURCE_ID);
        assert!(preset.endpoints.len() >= 3 && preset.endpoints.len() <= 5);
        assert_eq!(
            preset.default_endpoint().unwrap().url,
            "https://uni.kentxxq.com/tools/ip"
        );
        // 旧配置/缺省配置不包含启用的预设源，预设默认关闭
        let mut cfg = CustomConfig::default();
        assert!(!cfg.enabled);
        assert!(cfg.preset_source(PUBLIC_IP_PRESET_ID).is_none());
        assert!(!cfg.is_preset_enabled(PUBLIC_IP_PRESET_ID));
        // 开启预设自动补全源并打开自定义源总开关
        assert!(cfg.set_preset_enabled(PUBLIC_IP_PRESET_ID, true));
        assert!(cfg.enabled);
        assert!(cfg.is_preset_enabled(PUBLIC_IP_PRESET_ID));
        let source = cfg.preset_source(PUBLIC_IP_PRESET_ID).unwrap();
        assert_eq!(source.url, "https://uni.kentxxq.com/tools/ip");
        assert_eq!(source.extractor, CustomExtractor::JsonPath { expression: "$.ip".to_string() });
        assert_eq!(source.preset_endpoint.as_deref(), Some("uni_kentxxq"));
        assert_eq!(source.name, preset.display_name());
        // 关闭预设仅停用源，不删除配置
        assert!(cfg.set_preset_enabled(PUBLIC_IP_PRESET_ID, false));
        assert!(!cfg.is_preset_enabled(PUBLIC_IP_PRESET_ID));
        assert!(cfg.preset_source(PUBLIC_IP_PRESET_ID).is_some());
    }

    #[test]
    fn public_ip_preset_switches_endpoint_and_extractor_auto_matches() {
        // 尚未启用时预选接口地址：仅创建关闭态预设源，不打开总开关
        let mut fresh = CustomConfig::default();
        assert!(fresh.set_preset_endpoint(PUBLIC_IP_PRESET_ID, "ip_sb"));
        assert!(!fresh.enabled);
        assert!(!fresh.is_preset_enabled(PUBLIC_IP_PRESET_ID));
        let source = fresh.preset_source(PUBLIC_IP_PRESET_ID).unwrap();
        assert!(!source.enabled);
        assert_eq!(source.url, "https://ip.sb");
        assert!(matches!(source.extractor, CustomExtractor::Regex { .. }));

        let mut cfg = CustomConfig::default();
        assert!(cfg.set_preset_enabled(PUBLIC_IP_PRESET_ID, true));
        let preset = preset_by_id(PUBLIC_IP_PRESET_ID).unwrap();
        for endpoint in preset.endpoints {
            assert!(cfg.set_preset_endpoint(PUBLIC_IP_PRESET_ID, endpoint.id));
            let source = cfg.preset_source(PUBLIC_IP_PRESET_ID).unwrap();
            assert_eq!(source.url, endpoint.url);
            assert_eq!(source.extractor, endpoint.extractor.to_extractor());
            assert_eq!(source.preset_endpoint.as_deref(), Some(endpoint.id));
        }
        assert!(cfg.set_preset_taskbar(PUBLIC_IP_PRESET_ID, true));
        assert!(cfg.preset_source(PUBLIC_IP_PRESET_ID).unwrap().taskbar);
        assert!(!cfg.set_preset_endpoint(PUBLIC_IP_PRESET_ID, "missing"));
    }

    #[test]
    fn public_ip_preset_endpoint_extractors_parse_json_text_plain_and_plain_text() {
        let preset = preset_by_id(PUBLIC_IP_PRESET_ID).unwrap();
        // 默认接口响应头虽是 text/plain，但 body 为 JSON，直接按 JSON 解析 JSONPath
        let uni_body = r#"{"status":0,"ip":"175.0.136.33","country":"中国","regionName":"湖南","city":"长沙","isp":"Chinanet"}"#;
        assert_eq!(
            extract_value(&preset.endpoint("uni_kentxxq").unwrap().extractor.to_extractor(), uni_body).unwrap(),
            "175.0.136.33"
        );
        let ipify_body = r#"{"ip":"188.253.127.229"}"#;
        assert_eq!(
            extract_value(&preset.endpoint("ipify").unwrap().extractor.to_extractor(), ipify_body).unwrap(),
            "188.253.127.229"
        );
        for id in ["ip_sb", "ifconfig_me"] {
            let extractor = preset.endpoint(id).unwrap().extractor.to_extractor();
            assert_eq!(extract_value(&extractor, "188.253.127.229\n").unwrap(), "188.253.127.229");
            assert_eq!(extract_value(&extractor, "2001:da8:1::1\n").unwrap(), "2001:da8:1::1");
        }
    }

    #[test]
    fn custom_source_config_serialization_supports_preset_fields_and_legacy_configs() {
        let legacy = r#"
id = "mine"
name = "Mine"
url = "https://example.com"
"#;
        let parsed: CustomSourceConfig = toml::from_str(legacy).unwrap();
        assert!(parsed.preset.is_none());
        assert!(parsed.preset_endpoint.is_none());

        let mut cfg = CustomConfig::default();
        cfg.set_preset_enabled(PUBLIC_IP_PRESET_ID, true);
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let decoded: CustomConfig = toml::from_str(&raw).unwrap();
        assert_eq!(decoded, cfg);
        assert_eq!(
            decoded.preset_source(PUBLIC_IP_PRESET_ID).unwrap().preset.as_deref(),
            Some(PUBLIC_IP_PRESET_ID)
        );
    }

    /// 集成测试：逐个真实请求公网 IP 预设地址，验证地址可达且各自提取规则可解析出合法 IP
    #[test]
    #[ignore = "requires network: public IP preset endpoints"]
    fn live_public_ip_preset_endpoints_extract_valid_ip() {
        let preset = preset_by_id(PUBLIC_IP_PRESET_ID).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for endpoint in preset.endpoints {
                let source = build_preset_source(preset, Some(endpoint));
                let result = execute_source(&source).await;
                assert!(
                    result.error.is_none(),
                    "endpoint {} failed: {:?}",
                    endpoint.url,
                    result.error
                );
                let extracted = result.extracted.expect("extracted value missing");
                assert!(
                    extracted.parse::<std::net::IpAddr>().is_ok(),
                    "endpoint {} returned invalid ip: {extracted}",
                    endpoint.url
                );
            }
        });
    }
}
