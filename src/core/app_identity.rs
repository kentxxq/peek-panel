//! 统一应用身份常量：通过 Debug/Release 构建配置隔离开发版（DEV）与正式版

/// 当前是否为开发版（Debug 构建）
pub const IS_DEV: bool = cfg!(debug_assertions);

/// 应用显示名称（托盘提示、标题栏等）
pub const APP_NAME: &str = if IS_DEV { "Peek Panel DEV" } else { "Peek Panel" };

/// 应用目录标识（配置目录与更新缓存目录隔离键）
pub const APP_SLUG: &str = if IS_DEV { "peek-panel-dev" } else { "peek-panel" };

/// 设置窗口标题
pub const SETTINGS_WINDOW_TITLE: &str = if IS_DEV {
    "Peek Panel DEV 设置"
} else {
    "Peek Panel 设置"
};

/// 托盘右键菜单「打开设置」文案
pub const TRAY_OPEN_SETTINGS_LABEL: &str = if IS_DEV {
    "打开 Peek Panel DEV 设置"
} else {
    "打开设置"
};

/// 托盘右键菜单「退出」文案
pub const TRAY_QUIT_LABEL: &str = if IS_DEV { "退出 Peek Panel DEV" } else { "退出" };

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
        assert_eq!(TRAY_OPEN_SETTINGS_LABEL, "打开 Peek Panel DEV 设置");
        assert_eq!(TRAY_QUIT_LABEL, "退出 Peek Panel DEV");
    }
}
