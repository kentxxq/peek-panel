//! 统一应用身份常量（通过 Debug/Release 构建期区分开发版 DEV 与正式版）。

/// 当前是否为开发版（Debug 构建）
pub const IS_DEV: bool = cfg!(debug_assertions);

/// 应用目录标识（配置目录、更新缓存目录等）
pub const APP_SLUG: &str = if IS_DEV { "peek-panel-dev" } else { "peek-panel" };

/// 系统通知使用的应用标识（Windows AUMID / 跨平台身份常量，DEV 与正式版隔离）
pub const APP_USER_MODEL_ID: &str = if IS_DEV {
    "com.kentxxq.peek-panel-dev"
} else {
    "com.kentxxq.peek-panel"
};

/// 设置窗口标题（中文基准常量，保留供兼容测试与中文分支使用）
#[allow(dead_code)]
pub const SETTINGS_WINDOW_TITLE: &str = if IS_DEV {
    "桌贴 DEV 设置"
} else {
    "桌贴 设置"
};

/// 托盘右键菜单退出项（中文基准常量）
#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub const TRAY_QUIT_LABEL: &str = if IS_DEV { "退出 桌贴 DEV" } else { "退出" };

/// 按当前语言与构建类型返回应用显示名称（中文“桌贴”/英文“Peek Panel”，DEV 构建带 DEV 后缀）。
/// 仅用于无独立 `DEV` 徽标的纯文本位置（窗口标题、托盘 tooltip、系统通知来源、日志等）；
/// 界面中已渲染独立 `DEV` 徽标的位置应使用 [`app_name_base`] 避免重复出现两次 DEV。
pub fn app_name() -> String {
    if IS_DEV {
        crate::tr!("app.name_dev").into_owned()
    } else {
        crate::tr!("app.name").into_owned()
    }
}

/// 按当前语言返回不含 DEV 后缀的基础应用名（中文“桌贴”/英文“Peek Panel”），
/// 供旁边有独立 `DEV` 徽标的 GPUI 顶栏（主展板、托盘悬停卡片）使用。
pub fn app_name_base() -> String {
    crate::tr!("app.name").into_owned()
}

/// 按当前语言返回设置窗口标题
pub fn settings_window_title() -> String {
    let app = app_name();
    crate::tr!("app.settings_window_title", app = app.as_str()).into_owned()
}

/// 按当前语言返回托盘右键菜单退出项
#[cfg(target_os = "windows")]
pub fn tray_quit_label() -> String {
    if IS_DEV {
        crate::tr!("app.tray_quit_dev").into_owned()
    } else {
        crate::tr!("app.tray_quit").into_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(debug_assertions)]
    #[test]
    #[allow(clippy::assertions_on_constants)]
    fn dev_build_identity_constants() {
        assert!(IS_DEV);
        assert_eq!(app_name(), "桌贴 DEV");
        // 有独立 DEV 徽标的界面顶栏使用基础名，避免出现「桌贴 DEV [DEV]」重复展示
        assert_eq!(app_name_base(), "桌贴");
        assert!(!app_name_base().contains("DEV"));
        assert_eq!(APP_SLUG, "peek-panel-dev");
        assert_eq!(SETTINGS_WINDOW_TITLE, "桌贴 DEV 设置");
        assert_eq!(settings_window_title(), "桌贴 DEV 设置");
        #[cfg(target_os = "windows")]
        assert_eq!(TRAY_QUIT_LABEL, "退出 桌贴 DEV");
        #[cfg(target_os = "windows")]
        assert_eq!(tray_quit_label(), "退出 桌贴 DEV");
    }

    #[test]
    fn base_app_name_never_carries_dev_suffix() {
        let base = app_name_base();
        assert_eq!(base, "桌贴");
        assert!(!base.contains("DEV"));
        // 纯文本身份仍由 app_name 区分 DEV 与正式版，不受基础名改动影响
        if IS_DEV {
            assert_ne!(app_name(), base);
            assert!(app_name().ends_with("DEV"));
        } else {
            assert_eq!(app_name(), base);
        }
    }
}
