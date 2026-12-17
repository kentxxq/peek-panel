pub mod autostart;
pub mod desk;
pub mod dock;
pub mod observer;
pub mod taskbar;
mod taskbar_avoid;
pub mod tray;
pub mod updater;

use std::sync::Arc;

use gpui::Window;
use windows::Win32::Foundation::HWND;

use crate::core::scheduler::SnapshotStore;
use crate::core::updater::UpdateManager;
use crate::platform::UiRuntimeState;

/// 绑定主展板窗口（返回原始 HWND 整数以便跨线程传递）
pub fn attach_board_window(window: &Window, ui_state: Arc<UiRuntimeState>) -> Option<isize> {
    let hwnd = desk::hwnd_from_window(window)?;
    desk::install_board_window(hwnd, ui_state);
    Some(hwnd.0 as isize)
}

/// 绑定托盘悬停卡片窗口（初始隐藏，不占任务栏，不抢焦点）
pub fn attach_tray_card_window(window: &Window) -> Option<isize> {
    let hwnd = desk::hwnd_from_window(window)?;
    desk::install_tray_card_window(hwnd);
    Some(hwnd.0 as isize)
}

/// 绑定设置主窗口（按应用主题启用标题栏并应用系统圆角）
pub fn attach_settings_window(window: &Window, light: bool) -> Option<isize> {
    let hwnd = desk::hwnd_from_window(window)?;
    desk::install_settings_window(hwnd, light);
    Some(hwnd.0 as isize)
}

/// 同步设置主窗口原生标题栏明暗模式与底色
pub fn sync_settings_window_theme(window: &Window, light: bool, caption_rgb: Option<u32>) {
    if let Some(hwnd) = desk::hwnd_from_window(window) {
        desk::apply_settings_window_theme(hwnd, light, caption_rgb);
    }
}

/// 将已打开的设置主窗口恢复并置顶聚焦
pub fn bring_window_to_front(hwnd_raw: isize) {
    desk::bring_window_to_front(hwnd_raw);
}

/// 启动托盘图标、任务栏内联状态条与统一鼠标/修饰键观察线程
pub fn start_windows_host(
    board_hwnd: isize,
    tray_card_hwnd: isize,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    update_manager: Arc<UpdateManager>,
) {
    let tray_handle = tray::start_tray_thread(
        Arc::clone(&ui_state),
        Arc::clone(&store),
        Arc::clone(&update_manager),
    );
    let taskbar_handle = taskbar::start_taskbar_thread(
        Arc::clone(&ui_state),
        Arc::clone(&store),
        tray_handle.clone(),
    );
    observer::start_observer_thread(
        HWND(board_hwnd as *mut core::ffi::c_void),
        HWND(tray_card_hwnd as *mut core::ffi::c_void),
        ui_state,
        store,
        update_manager,
        tray_handle,
        taskbar_handle,
    );
}
