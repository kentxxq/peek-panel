use std::ffi::c_void;
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, S_OK, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, MOD_WIN, RegisterHotKey,
    UnregisterHotKey, VK_ADD, VK_DOWN, VK_LEFT, VK_OEM_4, VK_OEM_6, VK_OEM_COMMA, VK_OEM_MINUS,
    VK_OEM_PERIOD, VK_OEM_PLUS, VK_RIGHT, VK_SUBTRACT, VK_UP,
};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW, NOTIFYICONIDENTIFIER, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
    DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, HICON, KillTimer, MF_GRAYED,
    MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassExW, SM_CXSMICON,
    SM_CYSMICON, SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN,
    TPM_LEFTALIGN, TPM_RETURNCMD, TrackPopupMenuEx, TranslateMessage, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_ENDSESSION, WM_HOTKEY, WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_MOUSEMOVE, WM_QUERYENDSESSION,
    WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
use windows::core::{HRESULT, PCWSTR, w};

#[link(name = "shell32")]
unsafe extern "system" {
    // windows crate 将 S_FALSE 视为 Ok，这里保留原始 HRESULT 以区分图标隐藏时的 S_FALSE
    fn Shell_NotifyIconGetRect(
        identifier: *const NOTIFYICONIDENTIFIER,
        icon_location: *mut RECT,
    ) -> HRESULT;
}

use crate::core::app_identity;
use crate::core::model::{BoardDisplayState, DockEdge};
use crate::core::novel::{HotkeyKey, parse_hotkey};
use crate::core::scheduler::SnapshotStore;
use crate::core::updater::{UpdateManager, UpdatePhase, UpdateStatus};
use crate::platform::{HotkeyStatus, UiRuntimeState};
use crate::platform::windows::{autostart, desk};

const TRAY_UID: u32 = 1;
const TIMER_SINGLE_CLICK: usize = 1;
const SINGLE_CLICK_DELAY_MS: u32 = 240;

const WM_TRAY_CALLBACK: u32 = WM_APP + 10;
const WM_TRAY_UPDATE_ICON: u32 = WM_APP + 11;
const WM_TRAY_OPEN_MENU: u32 = WM_APP + 12;
const WM_TRAY_QUIT: u32 = WM_APP + 13;
const WM_TRAY_SYNC_HOTKEYS: u32 = WM_APP + 14;

const HOTKEY_ID_PREV_BASE: i32 = 0x100;
const HOTKEY_ID_NEXT_BASE: i32 = 0x200;
const HOTKEY_ID_BOSS_BASE: i32 = 0x300;

const CMD_REFRESH: u32 = 1001;
const CMD_TOGGLE_DOCK: u32 = 1002;
const CMD_TOGGLE_PASS: u32 = 1003;
const CMD_TOGGLE_TASKBAR: u32 = 1004;
const CMD_TOGGLE_AUTOSTART: u32 = 1005;
const CMD_OPEN_UPDATE: u32 = 1006;
const CMD_TOGGLE_OVERLAY: u32 = 1007;
const CMD_OPEN_SETTINGS: u32 = 1008;
const CMD_TOGGLE_HIDE_ALL: u32 = 1009;
const CMD_QUIT: u32 = 1099;

/// 托盘右键菜单条目的纯数据描述，便于单元测试覆盖分组、顺序与文案
#[derive(Clone, Debug, PartialEq, Eq)]
enum TrayMenuEntry {
    Separator,
    Item {
        cmd: u32,
        label: String,
        enabled: bool,
    },
}

struct TrayContext {
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    update_manager: Arc<UpdateManager>,
    registered_hotkey_ids: Mutex<Vec<i32>>,
}

static TRAY_CTX: OnceLock<TrayContext> = OnceLock::new();
static IGNORE_NEXT_LBUTTONUP: AtomicBool = AtomicBool::new(false);
/// Shell 仅当光标真正位于本托盘图标上时才向回调窗口投递 WM_MOUSEMOVE
static TRAY_HOVER_SEQ: AtomicU64 = AtomicU64::new(0);

/// 供观察线程读取托盘图标坐标与触发图标刷新
#[derive(Clone)]
pub struct TrayHandle {
    host_hwnd: Arc<AtomicIsize>,
}

impl TrayHandle {
    /// 获取托盘图标在屏幕上的物理矩形；仅接受 S_OK 且有效的矩形。
    /// 注意 Windows 11 在图标隐藏且溢出浮层未打开时也可能返回 S_OK 但指向 ^ 按钮，
    /// 调用方仍需结合 `hover_seq` 确认光标确实在本图标上。
    pub fn icon_rect(&self) -> Option<RECT> {
        let raw = self.host_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return None;
        }
        let ident = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: HWND(raw as *mut c_void),
            uID: TRAY_UID,
            ..Default::default()
        };
        let mut rect = RECT::default();
        let hr = unsafe { Shell_NotifyIconGetRect(&ident, &mut rect) };
        accept_icon_rect(hr, rect)
    }

    /// Shell 投递到本托盘图标的悬停鼠标移动事件累计序号
    pub fn hover_seq(&self) -> u64 {
        TRAY_HOVER_SEQ.load(Ordering::Acquire)
    }

    /// 通知托盘线程按最新额度重绘图标（None 表示无有效 Token 百分比数据）
    pub fn request_icon_refresh(&self, peak_percent: Option<u8>) {
        let raw = self.host_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        let encoded = peak_percent.map(|pct| pct as usize).unwrap_or(255);
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_TRAY_UPDATE_ICON,
                WPARAM(encoded),
                LPARAM(0),
            );
        }
    }

    /// 通知托盘线程按最新配置同步小说全局快捷键注册/注销
    pub fn request_hotkey_sync(&self) {
        let raw = self.host_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_TRAY_SYNC_HOTKEYS,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    /// 供任务栏状态条右键复用托盘菜单
    pub fn request_open_menu(&self) {
        let raw = self.host_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_TRAY_OPEN_MENU,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }

    /// 优雅关闭托盘消息循环并移除托盘图标
    pub fn request_quit(&self) {
        let raw = self.host_hwnd.load(Ordering::Acquire);
        if raw == 0 {
            return;
        }
        unsafe {
            let _ = PostMessageW(
                Some(HWND(raw as *mut c_void)),
                WM_TRAY_QUIT,
                WPARAM(0),
                LPARAM(0),
            );
        }
    }
}

/// 启动独立 Win32 系统托盘消息线程
pub fn start_tray_thread(
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    update_manager: Arc<UpdateManager>,
) -> TrayHandle {
    let _ = TRAY_CTX.set(TrayContext {
        ui_state,
        store,
        update_manager,
        registered_hotkey_ids: Mutex::new(Vec::new()),
    });
    let host_hwnd = Arc::new(AtomicIsize::new(0));
    let host_hwnd_bg = Arc::clone(&host_hwnd);

    std::thread::Builder::new()
        .name("peek-panel-tray".to_string())
        .spawn(move || unsafe {
            run_tray_loop(host_hwnd_bg);
        })
        .ok();

    TrayHandle { host_hwnd }
}

unsafe fn run_tray_loop(host_hwnd_slot: Arc<AtomicIsize>) {
    let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
        return;
    };
    let (class_name, window_title) = if app_identity::IS_DEV {
        (w!("PeekPanelDevTrayHost"), w!("PeekPanelDevTray"))
    } else {
        (w!("PeekPanelTrayHost"), w!("PeekPanelTray"))
    };
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(tray_wnd_proc),
        hInstance: hinstance.into(),
        lpszClassName: class_name,
        ..Default::default()
    };
    unsafe {
        let _ = RegisterClassExW(&wc);
    }

    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            class_name,
            window_title,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinstance.into()),
            None,
        )
    }) else {
        return;
    };

    host_hwnd_slot.store(hwnd.0 as isize, Ordering::Release);

    let sm_w = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16);
    let sm_h = unsafe { GetSystemMetrics(SM_CYSMICON) }.max(16);
    if let Some(icon) = desk::load_embedded_app_icon(sm_w, sm_h) {
        let nid = build_nid(hwnd, icon, &app_identity::app_name());
        unsafe {
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        }
    }

    sync_hotkeys(hwnd);

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            let _ = DispatchMessageW(&msg);
        }
    }

    unregister_all_hotkeys(hwnd);
    let nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        ..Default::default()
    };
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn hotkey_key_vk(key: &HotkeyKey) -> u32 {
    match key {
        HotkeyKey::OemMinus => VK_OEM_MINUS.0 as u32,
        HotkeyKey::NumpadSubtract => VK_SUBTRACT.0 as u32,
        HotkeyKey::OemPlus => VK_OEM_PLUS.0 as u32,
        HotkeyKey::NumpadAdd => VK_ADD.0 as u32,
        HotkeyKey::BracketLeft => VK_OEM_4.0 as u32,
        HotkeyKey::BracketRight => VK_OEM_6.0 as u32,
        HotkeyKey::Comma => VK_OEM_COMMA.0 as u32,
        HotkeyKey::Period => VK_OEM_PERIOD.0 as u32,
        HotkeyKey::ArrowLeft => VK_LEFT.0 as u32,
        HotkeyKey::ArrowRight => VK_RIGHT.0 as u32,
        HotkeyKey::ArrowUp => VK_UP.0 as u32,
        HotkeyKey::ArrowDown => VK_DOWN.0 as u32,
        HotkeyKey::Char(ch) => (*ch as u32) & 0xFF,
    }
}

fn hotkey_modifiers(def: &crate::core::novel::HotkeyDefinition) -> HOT_KEY_MODIFIERS {
    let mut bits = MOD_NOREPEAT.0;
    if def.alt {
        bits |= MOD_ALT.0;
    }
    if def.ctrl {
        bits |= MOD_CONTROL.0;
    }
    if def.shift {
        bits |= MOD_SHIFT.0;
    }
    if def.win {
        bits |= MOD_WIN.0;
    }
    HOT_KEY_MODIFIERS(bits)
}

fn unregister_all_hotkeys(hwnd: HWND) {
    let Some(ctx) = TRAY_CTX.get() else {
        return;
    };
    let ids = {
        let mut guard = ctx
            .registered_hotkey_ids
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        std::mem::take(&mut *guard)
    };
    for id in ids {
        unsafe {
            let _ = UnregisterHotKey(Some(hwnd), id);
        }
    }
}

fn sync_hotkeys(hwnd: HWND) {
    let Some(ctx) = TRAY_CTX.get() else {
        return;
    };
    unregister_all_hotkeys(hwnd);
    let cfg = ctx.ui_state.config_snapshot();
    let novel = cfg.novel;
    let boss = cfg.boss_key;
    let mut novel_warnings: Vec<String> = Vec::new();
    let mut boss_warnings: Vec<String> = Vec::new();
    let mut novel_registered_any = false;
    let register_binding = |spec: &str, base_id: i32, warnings: &mut Vec<String>, conflict_key: &str| -> bool {
        match parse_hotkey(spec) {
            Ok(def) => {
                let modifiers = hotkey_modifiers(&def);
                let mut ok_all = true;
                for (index, key) in def.keys.iter().enumerate() {
                    let id = base_id + index as i32;
                    let vk = hotkey_key_vk(key);
                    match unsafe { RegisterHotKey(Some(hwnd), id, modifiers, vk) } {
                        Ok(()) => {
                            ctx.registered_hotkey_ids
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .push(id);
                        }
                        Err(_) => {
                            ok_all = false;
                            let message = if conflict_key == "boss" {
                                crate::tr!(
                                    "settings.boss_key.hotkey_conflict",
                                    hotkey = spec.to_string()
                                )
                                .into_owned()
                            } else {
                                crate::tr!(
                                    "settings.novel.hotkey_conflict",
                                    hotkey = spec.to_string()
                                )
                                .into_owned()
                            };
                            if !warnings.contains(&message) {
                                warnings.push(message);
                            }
                        }
                    }
                }
                ok_all
            }
            Err(message) => {
                if !warnings.contains(&message) {
                    warnings.push(message);
                }
                false
            }
        }
    };
    if novel.enabled {
        let prev_ok = register_binding(
            &novel.prev_hotkey,
            HOTKEY_ID_PREV_BASE,
            &mut novel_warnings,
            "novel",
        );
        let next_ok = register_binding(
            &novel.next_hotkey,
            HOTKEY_ID_NEXT_BASE,
            &mut novel_warnings,
            "novel",
        );
        novel_registered_any = prev_ok || next_ok;
    }
    if boss.enabled {
        register_binding(
            &boss.hotkey,
            HOTKEY_ID_BOSS_BASE,
            &mut boss_warnings,
            "boss",
        );
    }
    ctx.ui_state.set_hotkey_status(HotkeyStatus {
        registered: novel_registered_any,
        warnings: novel_warnings,
        boss_warnings,
    });
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_TRAY_CALLBACK => {
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_MOUSEMOVE => {
                    TRAY_HOVER_SEQ.fetch_add(1, Ordering::AcqRel);
                }
                WM_LBUTTONUP => {
                    // 双击后会紧跟第二次 WM_LBUTTONUP，直接忽略避免误触发单击
                    if !IGNORE_NEXT_LBUTTONUP.swap(false, Ordering::AcqRel) {
                        unsafe {
                            let _ = SetTimer(
                                Some(hwnd),
                                TIMER_SINGLE_CLICK,
                                SINGLE_CLICK_DELAY_MS,
                                None,
                            );
                        }
                    }
                }
                WM_LBUTTONDBLCLK => {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_SINGLE_CLICK);
                    }
                    IGNORE_NEXT_LBUTTONUP.store(true, Ordering::Release);
                    if let Some(ctx) = TRAY_CTX.get() {
                        ctx.ui_state.request_open_settings();
                    }
                }
                WM_RBUTTONUP => {
                    show_context_menu(hwnd);
                }
                _ => {}
            }
            return LRESULT(0);
        }
        WM_TIMER => {
            if wparam.0 == TIMER_SINGLE_CLICK {
                unsafe {
                    let _ = KillTimer(Some(hwnd), TIMER_SINGLE_CLICK);
                }
                if let Some(ctx) = TRAY_CTX.get()
                    && ctx.ui_state.is_overlay_effectively_enabled()
                    && ctx.ui_state.dock_edge() != DockEdge::None
                {
                    // 仅在贴边态左键单击切换 贴边收起 / 展开
                    let next = match ctx.ui_state.display_state() {
                        BoardDisplayState::DockedEdge => BoardDisplayState::Expanded,
                        BoardDisplayState::Expanded => BoardDisplayState::DockedEdge,
                    };
                    ctx.ui_state.set_display_state(next);
                }
            }
            return LRESULT(0);
        }
        WM_TRAY_UPDATE_ICON => {
            let pct = if wparam.0 >= 101 {
                None
            } else {
                Some(wparam.0.min(100) as u8)
            };
            let tip = match TRAY_CTX.get() {
                Some(ctx) => format_tray_tooltip(
                    &app_identity::app_name(),
                    pct,
                    &ctx.update_manager.status(),
                ),
                None => match pct {
                    Some(pct) => format!("{} ({pct}%)", app_identity::app_name()),
                    None => app_identity::app_name(),
                },
            };
            let nid = build_tip_nid(hwnd, &tip);
            unsafe {
                let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
            }
            return LRESULT(0);
        }
        WM_TRAY_OPEN_MENU => {
            show_context_menu(hwnd);
            return LRESULT(0);
        }
        WM_TRAY_SYNC_HOTKEYS => {
            sync_hotkeys(hwnd);
            return LRESULT(0);
        }
        WM_HOTKEY => {
            if let Some(ctx) = TRAY_CTX.get() {
                let id = wparam.0 as i32;
                if (HOTKEY_ID_PREV_BASE..HOTKEY_ID_PREV_BASE + 16).contains(&id) {
                    let _ = ctx.store.novel_prev_page();
                } else if (HOTKEY_ID_NEXT_BASE..HOTKEY_ID_NEXT_BASE + 16).contains(&id) {
                    let _ = ctx.store.novel_next_page();
                } else if (HOTKEY_ID_BOSS_BASE..HOTKEY_ID_BOSS_BASE + 16).contains(&id) {
                    ctx.ui_state.toggle_all_hidden();
                }
            }
            return LRESULT(0);
        }
        WM_TRAY_QUIT => {
            unregister_all_hotkeys(hwnd);
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            return LRESULT(0);
        }
        WM_CLOSE => {
            if let Some(ctx) = TRAY_CTX.get() {
                ctx.ui_state.request_quit();
            }
            return LRESULT(0);
        }
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION => {
            if wparam.0 != 0
                && let Some(ctx) = TRAY_CTX.get()
            {
                ctx.ui_state.request_quit();
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            unsafe {
                PostQuitMessage(0);
            }
            return LRESULT(0);
        }
        _ => {}
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn update_version_text(status: &UpdateStatus) -> Option<String> {
    let raw = status
        .latest_version
        .as_deref()
        .or(status.release_tag.as_deref())?
        .trim();
    let trimmed = raw.strip_prefix(['v', 'V']).unwrap_or(raw);
    (!trimmed.is_empty()).then(|| trimmed.to_string())
}

fn format_update_menu_label(status: &UpdateStatus) -> String {
    let version = update_version_text(status);
    match status.phase {
        UpdatePhase::Ready => match version {
            Some(ver) => crate::tr!("tray.update.install_version", version = ver).into_owned(),
            None => crate::tr!("tray.update.install").into_owned(),
        },
        UpdatePhase::Available => match version {
            Some(ver) => {
                crate::tr!("tray.update.available_version", version = ver).into_owned()
            }
            None => crate::tr!("tray.update.available").into_owned(),
        },
        UpdatePhase::Downloading => match version {
            Some(ver) => {
                crate::tr!("tray.update.downloading_version", version = ver).into_owned()
            }
            None => crate::tr!("tray.update.downloading").into_owned(),
        },
        UpdatePhase::Checking => crate::tr!("tray.update.checking").into_owned(),
        UpdatePhase::Installing => crate::tr!("tray.update.installing").into_owned(),
        UpdatePhase::Idle | UpdatePhase::UpToDate | UpdatePhase::Error => {
            crate::tr!("tray.update.check").into_owned()
        }
    }
}

fn format_tray_tooltip(
    app_name: &str,
    pct: Option<u8>,
    update_status: &UpdateStatus,
) -> String {
    let mut tip = match pct {
        Some(pct) => format!("{app_name} ({pct}%)"),
        None => app_name.to_string(),
    };
    if update_status.phase == UpdatePhase::Ready
        && let Some(version) = update_version_text(update_status)
    {
        tip.push_str(
            &crate::tr!("tray.tooltip_ready", version = version).into_owned(),
        );
    }
    tip
}

#[allow(clippy::too_many_arguments)]
fn build_tray_menu_entries(
    overlay_enabled: bool,
    dock_enabled: bool,
    click_through: bool,
    taskbar_enabled: bool,
    hide_all_panels: bool,
    autostart_available: bool,
    autostart_enabled: bool,
    update_status: &UpdateStatus,
) -> Vec<TrayMenuEntry> {
    let item = |cmd: u32, label: String, enabled: bool| TrayMenuEntry::Item {
        cmd,
        label,
        enabled,
    };
    let overlay_label = if overlay_enabled {
        crate::tr!("tray.hide_overlay").into_owned()
    } else {
        crate::tr!("tray.show_overlay").into_owned()
    };
    let dock_label = if dock_enabled {
        crate::tr!("tray.dock_enabled").into_owned()
    } else {
        crate::tr!("tray.dock_disabled").into_owned()
    };
    let pass_label = if click_through {
        crate::tr!("tray.click_through_off").into_owned()
    } else {
        crate::tr!("tray.click_through_on").into_owned()
    };
    let taskbar_label = if taskbar_enabled {
        crate::tr!("tray.hide_taskbar").into_owned()
    } else {
        crate::tr!("tray.show_taskbar").into_owned()
    };
    let autostart_label = if autostart_available && autostart_enabled {
        crate::tr!("tray.autostart_on").into_owned()
    } else {
        crate::tr!("tray.autostart").into_owned()
    };
    let hide_all_label = if hide_all_panels {
        crate::tr!("tray.restore_all_panels").into_owned()
    } else {
        crate::tr!("tray.hide_all_panels").into_owned()
    };

    vec![
        // 快捷操作组
        item(CMD_REFRESH, crate::tr!("tray.refresh").into_owned(), true),
        TrayMenuEntry::Separator,
        // UI 设置组
        item(CMD_TOGGLE_OVERLAY, overlay_label, true),
        item(CMD_TOGGLE_DOCK, dock_label, true),
        item(CMD_TOGGLE_PASS, pass_label, true),
        item(CMD_TOGGLE_TASKBAR, taskbar_label, true),
        item(CMD_TOGGLE_HIDE_ALL, hide_all_label, true),
        TrayMenuEntry::Separator,
        // 功能设置组
        item(
            CMD_TOGGLE_AUTOSTART,
            autostart_label,
            autostart_available,
        ),
        item(
            CMD_OPEN_SETTINGS,
            crate::tr!("tray.open_settings").into_owned(),
            true,
        ),
        item(
            CMD_OPEN_UPDATE,
            format_update_menu_label(update_status),
            true,
        ),
        TrayMenuEntry::Separator,
        // 退出组
        item(CMD_QUIT, app_identity::tray_quit_label(), true),
    ]
}

fn show_context_menu(hwnd: HWND) {
    let Some(ctx) = TRAY_CTX.get() else {
        return;
    };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let update_status = ctx.update_manager.status();
        let entries = build_tray_menu_entries(
            ctx.ui_state.is_overlay_enabled(),
            ctx.ui_state.is_dock_enabled(),
            ctx.ui_state.is_click_through(),
            ctx.ui_state.is_taskbar_enabled(),
            ctx.ui_state.is_all_hidden(),
            crate::platform::is_autostart_available(),
            autostart::is_autostart_enabled(),
            &update_status,
        );
        for entry in entries {
            match entry {
                TrayMenuEntry::Separator => {
                    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
                }
                TrayMenuEntry::Item {
                    cmd,
                    label,
                    enabled,
                } => {
                    let label_wide: Vec<u16> =
                        label.encode_utf16().chain(std::iter::once(0)).collect();
                    let flags = if enabled {
                        MF_STRING
                    } else {
                        MF_STRING | MF_GRAYED
                    };
                    let _ = AppendMenuW(menu, flags, cmd as usize, PCWSTR(label_wide.as_ptr()));
                }
            }
        }

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd = TrackPopupMenuEx(
            menu,
            (TPM_LEFTALIGN | TPM_BOTTOMALIGN | TPM_RETURNCMD).0,
            pt.x,
            pt.y,
            hwnd,
            None,
        )
        .0 as u32;
        let _ = DestroyMenu(menu);

        match cmd {
            CMD_OPEN_SETTINGS => ctx.ui_state.request_open_settings(),
            CMD_OPEN_UPDATE => {
                ctx.ui_state.request_open_settings_about();
                let current_phase = ctx.update_manager.status().phase;
                if matches!(
                    current_phase,
                    UpdatePhase::Idle | UpdatePhase::UpToDate | UpdatePhase::Error
                ) && !ctx.update_manager.is_busy()
                {
                    let repo = ctx.ui_state.config_snapshot().update.github_repo;
                    crate::core::updater::spawn_check(
                        Arc::clone(&ctx.update_manager),
                        repo,
                    );
                }
            }
            CMD_REFRESH => {
                ctx.store.trigger_reload();
                ctx.store.trigger_refresh();
            }
            CMD_TOGGLE_DOCK => {
                let next = !ctx.ui_state.is_dock_enabled();
                let _ = ctx.ui_state.set_dock_enabled(next);
            }
            CMD_TOGGLE_PASS => {
                let next = !ctx.ui_state.is_click_through();
                let _ = ctx.ui_state.set_click_through(next);
            }
            CMD_TOGGLE_OVERLAY => {
                let next = !ctx.ui_state.is_overlay_enabled();
                let _ = ctx.ui_state.set_overlay_enabled(next);
            }
            CMD_TOGGLE_TASKBAR => {
                let next = !ctx.ui_state.is_taskbar_enabled();
                let _ = ctx.ui_state.set_taskbar_enabled(next);
            }
            CMD_TOGGLE_HIDE_ALL => {
                ctx.ui_state.toggle_all_hidden();
            }
            CMD_TOGGLE_AUTOSTART => {
                if crate::platform::is_autostart_available() {
                    let next = !autostart::is_autostart_enabled();
                    let _ = autostart::set_autostart_enabled(next);
                }
            }
            CMD_QUIT => ctx.ui_state.request_quit(),
            _ => {}
        }
    }
}

/// 仅将 S_OK 且宽高有效的矩形视为可用图标矩形；S_FALSE（Windows 10 隐藏）
/// 与错误状态一律丢弃，避免把返回的 ^ 按钮区域当作本图标命中区域。
fn accept_icon_rect(hr: HRESULT, rect: RECT) -> Option<RECT> {
    if hr == S_OK && rect.right > rect.left && rect.bottom > rect.top {
        Some(rect)
    } else {
        None
    }
}

fn build_nid(hwnd: HWND, icon: HICON, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: icon,
        ..Default::default()
    };
    for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *dst = ch;
    }
    nid
}

fn build_tip_nid(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_UID,
        uFlags: NIF_TIP,
        ..Default::default()
    };
    for (dst, ch) in nid.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
        *dst = ch;
    }
    nid
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{E_FAIL, S_FALSE};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    fn update_status(phase: UpdatePhase, version: Option<&str>) -> UpdateStatus {
        UpdateStatus {
            revision: 1,
            phase,
            current_version: "0.3.0".to_string(),
            latest_version: version.map(str::to_string),
            release_tag: version.map(|v| format!("v{v}")),
            release_url: None,
            notes: None,
            published_at: None,
            downloaded_bytes: 0,
            total_bytes: None,
            error_code: None,
            error_message: None,
            staged_path: None,
            can_download: false,
        }
    }

    fn item_labels(entries: &[TrayMenuEntry]) -> Vec<&str> {
        entries
            .iter()
            .filter_map(|entry| match entry {
                TrayMenuEntry::Item { label, .. } => Some(label.as_str()),
                TrayMenuEntry::Separator => None,
            })
            .collect()
    }

    #[test]
    fn accept_icon_rect_requires_s_ok_and_non_empty_rect() {
        let valid = rect(1823, 1392, 1855, 1440);
        assert_eq!(accept_icon_rect(S_OK, valid), Some(valid));
        assert_eq!(accept_icon_rect(S_FALSE, valid), None);
        assert_eq!(accept_icon_rect(E_FAIL, valid), None);
        assert_eq!(accept_icon_rect(S_OK, rect(10, 10, 10, 20)), None);
        assert_eq!(accept_icon_rect(S_OK, rect(10, 10, 20, 10)), None);
    }

    #[test]
    fn tray_menu_entries_keep_four_groups_order_and_open_settings_before_update() {
        let status = update_status(UpdatePhase::Idle, None);
        let entries = build_tray_menu_entries(
            true,
            true,
            false,
            true,
            false,
            false,
            false,
            &status,
        );

        assert_eq!(
            entries,
            vec![
                TrayMenuEntry::Item {
                    cmd: CMD_REFRESH,
                    label: "立即刷新额度".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_OVERLAY,
                    label: "隐藏桌面展板".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_DOCK,
                    label: "靠边自动隐藏 ✓".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_PASS,
                    label: "开启点击穿透".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_TASKBAR,
                    label: "隐藏任务栏状态条".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_HIDE_ALL,
                    label: "隐藏全部面板".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    cmd: CMD_TOGGLE_AUTOSTART,
                    label: "开机自启".to_string(),
                    enabled: false,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_OPEN_SETTINGS,
                    label: "打开设置".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Item {
                    cmd: CMD_OPEN_UPDATE,
                    label: "检查更新".to_string(),
                    enabled: true,
                },
                TrayMenuEntry::Separator,
                TrayMenuEntry::Item {
                    cmd: CMD_QUIT,
                    label: app_identity::TRAY_QUIT_LABEL.to_string(),
                    enabled: true,
                },
            ]
        );
        assert_eq!(
            entries
                .iter()
                .filter(|entry| matches!(entry, TrayMenuEntry::Separator))
                .count(),
            3
        );
        let labels = item_labels(&entries);
        let open_idx = labels.iter().position(|label| *label == "打开设置").unwrap();
        assert_eq!(labels[open_idx + 1], "检查更新");

        let toggled = build_tray_menu_entries(
            false,
            false,
            true,
            false,
            true,
            true,
            true,
            &status,
        );
        assert_eq!(
            item_labels(&toggled),
            vec![
                "立即刷新额度",
                "显示桌面展板",
                "靠边自动隐藏",
                "临时关闭点击穿透",
                "显示任务栏状态条",
                "恢复全部面板",
                "开机自启 ✓",
                "打开设置",
                "检查更新",
                app_identity::TRAY_QUIT_LABEL,
            ]
        );
        assert!(matches!(
            &toggled[8],
            TrayMenuEntry::Item {
                cmd: CMD_TOGGLE_AUTOSTART,
                enabled: true,
                ..
            }
        ));
    }

    #[test]
    fn tray_menu_update_labels_cover_all_phases() {
        let cases = [
            (UpdatePhase::Idle, None, "检查更新"),
            (UpdatePhase::UpToDate, None, "检查更新"),
            (UpdatePhase::Error, Some("9.9.9"), "检查更新"),
            (UpdatePhase::Checking, None, "正在检查更新..."),
            (UpdatePhase::Installing, None, "正在安装更新..."),
            (UpdatePhase::Downloading, None, "正在下载更新..."),
            (
                UpdatePhase::Downloading,
                Some("9.9.9"),
                "正在下载更新 v9.9.9...",
            ),
            (UpdatePhase::Available, Some("9.9.9"), "发现新版本 v9.9.9"),
            (UpdatePhase::Ready, Some("9.9.9"), "安装新版本 v9.9.9"),
        ];
        for (phase, version, expected) in cases {
            let status = update_status(phase, version);
            assert_eq!(format_update_menu_label(&status), expected);
        }
        // 避免 release_tag 已带 v 前缀时出现重复 vv
        let mut tag_only = update_status(UpdatePhase::Ready, None);
        tag_only.release_tag = Some("v1.2.3".to_string());
        assert_eq!(format_update_menu_label(&tag_only), "安装新版本 v1.2.3");
    }

    #[test]
    fn tray_tooltip_appends_ready_version_only_when_ready() {
        assert_eq!(
            format_tray_tooltip(
                "Peek Panel",
                Some(42),
                &update_status(UpdatePhase::Idle, None)
            ),
            "Peek Panel (42%)"
        );
        assert_eq!(
            format_tray_tooltip(
                "Peek Panel",
                Some(42),
                &update_status(UpdatePhase::Available, Some("9.9.9"))
            ),
            "Peek Panel (42%)"
        );
        assert_eq!(
            format_tray_tooltip(
                "Peek Panel",
                Some(42),
                &update_status(UpdatePhase::Ready, Some("9.9.9"))
            ),
            "Peek Panel (42%) · 新版本 v9.9.9 已就绪"
        );
        let mut tag_only = update_status(UpdatePhase::Ready, None);
        tag_only.release_tag = Some("v1.2.3".to_string());
        assert_eq!(
            format_tray_tooltip("Peek Panel", Some(100), &tag_only),
            "Peek Panel (100%) · 新版本 v1.2.3 已就绪"
        );
        // 无有效 Token 百分比或总开关关闭时只显示应用名称
        assert_eq!(
            format_tray_tooltip(
                "Peek Panel",
                None,
                &update_status(UpdatePhase::Idle, None)
            ),
            "Peek Panel"
        );
        assert_eq!(
            format_tray_tooltip(
                "Peek Panel",
                None,
                &update_status(UpdatePhase::Ready, Some("2.0.0"))
            ),
            "Peek Panel · 新版本 v2.0.0 已就绪"
        );
    }

    #[test]
    fn default_alt_minus_and_plus_register_main_and_numpad_keys() {
        let prev = parse_hotkey("Alt+-").unwrap();
        let next = parse_hotkey("Alt++").unwrap();
        let prev_vks: Vec<u32> = prev.keys.iter().map(hotkey_key_vk).collect();
        let next_vks: Vec<u32> = next.keys.iter().map(hotkey_key_vk).collect();
        assert_eq!(prev_vks, vec![VK_OEM_MINUS.0 as u32, VK_SUBTRACT.0 as u32]);
        assert_eq!(next_vks, vec![VK_OEM_PLUS.0 as u32, VK_ADD.0 as u32]);
        assert_eq!(hotkey_modifiers(&prev).0, MOD_ALT.0 | MOD_NOREPEAT.0);
        assert_eq!(hotkey_modifiers(&next).0, MOD_ALT.0 | MOD_NOREPEAT.0);
    }
}
