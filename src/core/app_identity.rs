//! 统一应用身份常量（通过 Debug/Release 构建期区分开发版 DEV 与正式版）。

/// 当前是否为开发版（Debug 构建）
pub const IS_DEV: bool = cfg!(debug_assertions);

/// 应用显示名称（任务栏提示、设置页标题等）
pub const APP_NAME: &str = if IS_DEV { "Peek Panel DEV" } else { "Peek Panel" };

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
    "Peek Panel DEV 设置"
} else {
    "Peek Panel 设置"
};

/// 托盘右键菜单退出项（中文基准常量）
#[cfg(target_os = "windows")]
#[allow(dead_code)]
pub const TRAY_QUIT_LABEL: &str = if IS_DEV { "退出 Peek Panel DEV" } else { "退出" };

/// 按当前语言返回设置窗口标题
pub fn settings_window_title() -> String {
    crate::tr!("app.settings_window_title", app = APP_NAME).into_owned()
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
        assert_eq!(APP_NAME, "Peek Panel DEV");
        assert_eq!(APP_SLUG, "peek-panel-dev");
        assert_eq!(SETTINGS_WINDOW_TITLE, "Peek Panel DEV 设置");
        #[cfg(target_os = "windows")]
        assert_eq!(TRAY_QUIT_LABEL, "退出 Peek Panel DEV");
    }
}
