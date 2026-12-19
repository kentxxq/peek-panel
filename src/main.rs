#![cfg_attr(all(target_os = "windows", not(test)), windows_subsystem = "windows")]
// rust-i18n 宏展开生成的多语言查找代码会触发该 lint 且 span 无效，统一在 crate 级忽略
#![allow(clippy::unnecessary_to_owned)]

extern crate gpui_kit as gpui;

rust_i18n::i18n!("locales", fallback = "en");

#[macro_use]
mod i18n;
mod core;
mod platform;
mod providers;
mod ui;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::time::Duration;

use gpui::{
    App, AsyncApp, Bounds, Entity, Point, TitlebarOptions, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use gpui_kit::base::Root;
use gpui_kit::component::{Theme, ThemeMode};

use crate::core::config::AppConfig;
use crate::core::logging;
use crate::core::scheduler::{SnapshotStore, start_scheduler};
use crate::core::updater::{self, UpdateManager};
use crate::platform::UiRuntimeState;
use crate::ui::board::BoardView;
use crate::ui::notifications::{self, NotificationHostView};
use crate::ui::settings::SettingsView;
use crate::ui::tray_card::TrayCardView;

fn main() {
    let config = AppConfig::load_or_create();
    let resolved_language = i18n::resolve(config.language);
    i18n::set_active(resolved_language);

    logging::init();
    logging::info(format!(
        "startup app={} version={} os={} arch={} log_file={}",
        crate::core::app_identity::app_name(),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        logging::current_log_path().display()
    ));
    let initial_light = match config.theme {
        crate::core::config::AppTheme::Auto => platform::is_system_light_theme(),
        crate::core::config::AppTheme::Light => true,
        crate::core::config::AppTheme::Dark => false,
    };

    // 命令行诊断模式：单次拉取全部已启用数据源并输出标准化 JSON 后退出
    if std::env::args().any(|a| a == "--probe-providers") {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");
        rt.block_on(async move {
            let list = if config.tokens.enabled {
                providers::build_providers(&config.providers)
            } else {
                Vec::new()
            };
            let mut results = Vec::with_capacity(list.len());
            for p in list {
                results.push(p.fetch().await);
            }
            if let Ok(json) = serde_json::to_string_pretty(&results) {
                println!("{json}");
            }
        });
        return;
    }

    let ui_state = UiRuntimeState::new(config.clone());
    let market_ui = ui_state.clone();
    let novel_ui = ui_state.clone();
    let custom_ui = ui_state.clone();
    let boss_ui = ui_state.clone();
    let work_ui = ui_state.clone();
    let store = start_scheduler(
        config.clone(),
        move |market| {
            let _ = market_ui.update_market(market, false);
        },
        move |novel| {
            let _ = novel_ui.update_novel_config(novel, false);
        },
        move |custom| {
            let _ = custom_ui.update_custom_config(custom, false);
        },
        move |boss_key| {
            boss_ui.sync_boss_key_config(boss_key);
        },
        move |work| {
            let _ = work_ui.update_work_config(work, false);
        },
    );
    let update_manager = Arc::new(UpdateManager::new());
    {
        let background_manager = Arc::clone(&update_manager);
        let background_ui = Arc::clone(&ui_state);
        updater::start_background_checker(background_manager, move || {
            background_ui.config_snapshot().update.github_repo
        });
    }

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx: &mut App| {
        let app_name = crate::core::app_identity::app_name();
        cx.set_app_identity(crate::core::app_identity::APP_USER_MODEL_ID, &app_name);
        gpui_kit::init(cx);
        gpui_kit::component::set_locale(resolved_language.locale_code());
        Theme::change(
            if initial_light {
                ThemeMode::Light
            } else {
                ThemeMode::Dark
            },
            None,
            cx,
        );
        let store_all = Arc::clone(&store);
        let ui_all = Arc::clone(&ui_state);
        let update_all = Arc::clone(&update_manager);
        let cfg = config.clone();

        cx.spawn(async move |cx: &mut AsyncApp| {
            let init_w = cfg.overlay.expanded_width as f32;
            let init_h = cfg.overlay.expanded_height as f32;
            let board_bounds = Bounds::new(
                Point::new(px(cfg.overlay.x as f32), px(cfg.overlay.y as f32)),
                size(px(init_w), px(init_h)),
            );
            let board_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(board_bounds)),
                titlebar: None,
                focus: false,
                show: cfg.overlay.enabled,
                kind: WindowKind::PopUp,
                is_movable: false,
                // 主展板始终为 WS_EX_NOACTIVATE 非激活浮窗，关闭 30fps 节流以跑满显示器原生刷新率
                inactive_frame_interval: None,
                low_power_frame_interval: None,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };

            let board_hwnd = Arc::new(AtomicIsize::new(0));
            let board_hwnd_out = Arc::clone(&board_hwnd);
            let store_board = Arc::clone(&store_all);
            let ui_board = Arc::clone(&ui_all);

            let board_task = cx.open_window(board_options, move |window, cx| {
                #[cfg(target_os = "windows")]
                if let Some(h) =
                    platform::windows::attach_board_window(window, Arc::clone(&ui_board))
                {
                    board_hwnd_out.store(h, Ordering::Release);
                }
                #[cfg(target_os = "macos")]
                if let Some(h) =
                    platform::macos::attach_board_window(window, Arc::clone(&ui_board))
                {
                    board_hwnd_out.store(h, Ordering::Release);
                }
                let view = cx.new(|cx| BoardView::new(store_board, ui_board, cx));
                // 透明浮窗显式覆盖 Root 默认主题背景，避免固定透明画布被整块底色填充
                cx.new(|cx| Root::new(view, window, cx).bg(gpui::transparent_black()))
            });
            if let Err(err) = board_task.await {
                eprintln!("open board window failed: {err:?}");
                return;
            }

            let card_bounds = Bounds::new(
                Point::new(px(0.0), px(0.0)),
                size(
                    px(cfg.tray.hover_card_width as f32),
                    px(cfg.tray.hover_card_height as f32),
                ),
            );
            let card_bg = {
                #[cfg(target_os = "macos")]
                {
                    WindowBackgroundAppearance::Blurred
                }
                #[cfg(not(target_os = "macos"))]
                {
                    WindowBackgroundAppearance::Transparent
                }
            };
            let card_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(card_bounds)),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                inactive_frame_interval: None,
                low_power_frame_interval: None,
                window_background: card_bg,
                ..Default::default()
            };

            let card_hwnd = Arc::new(AtomicIsize::new(0));
            let card_hwnd_out = Arc::clone(&card_hwnd);
            let store_card = Arc::clone(&store_all);
            let ui_card = Arc::clone(&ui_all);

            let card_task = cx.open_window(card_options, move |window, cx| {
                #[cfg(target_os = "windows")]
                if let Some(h) = platform::windows::attach_tray_card_window(window) {
                    card_hwnd_out.store(h, Ordering::Release);
                }
                #[cfg(target_os = "macos")]
                if let Some(h) = platform::macos::attach_tray_card_window(window) {
                    card_hwnd_out.store(h, Ordering::Release);
                }
                let view = cx.new(|cx| TrayCardView::new(store_card, ui_card, cx));
                cx.new(|cx| Root::new(view, window, cx).bg(gpui::transparent_black()))
            });
            if let Err(err) = card_task.await {
                eprintln!("open tray card window failed: {err:?}");
                return;
            }

            // 常驻通知宿主：独立隐藏 Root 窗口承载系统通知，不依赖设置窗口且不激活隐藏展板
            let host_bounds = Bounds::new(
                Point::new(px(-10000.0), px(-10000.0)),
                size(px(1.0), px(1.0)),
            );
            let host_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(host_bounds)),
                titlebar: None,
                focus: false,
                show: false,
                kind: WindowKind::PopUp,
                is_movable: false,
                inactive_frame_interval: None,
                low_power_frame_interval: None,
                window_background: WindowBackgroundAppearance::Transparent,
                ..Default::default()
            };
            let host_task = cx.open_window(host_options, move |window, cx| {
                let view = cx.new(|_| NotificationHostView);
                cx.new(|cx| Root::new(view, window, cx).bg(gpui::transparent_black()))
            });
            match host_task.await {
                Ok(host_handle) => {
                    spawn_update_notification_watcher(
                        host_handle,
                        Arc::clone(&update_all),
                        Arc::clone(&ui_all),
                        Arc::clone(&store_all),
                        cx,
                    );
                }
                Err(err) => {
                    eprintln!("open notification host window failed: {err:?}");
                }
            }

            #[cfg(target_os = "windows")]
            {
                let b = board_hwnd.load(Ordering::Acquire);
                let c = card_hwnd.load(Ordering::Acquire);
                if b != 0 && c != 0 {
                    platform::windows::start_windows_host(
                        b,
                        c,
                        Arc::clone(&ui_all),
                        Arc::clone(&store_all),
                        Arc::clone(&update_all),
                    );
                }
            }

            #[cfg(target_os = "macos")]
            {
                let b = board_hwnd.load(Ordering::Acquire);
                let c = card_hwnd.load(Ordering::Acquire);
                if b != 0 && c != 0 {
                    platform::macos::start_macos_host(
                        b,
                        c,
                        Arc::clone(&ui_all),
                        Arc::clone(&store_all),
                        cx,
                    );
                }
            }

            // 监听托盘双击 / 右键「打开设置」请求，维护单例设置主窗口
            spawn_settings_window_watcher(store_all, ui_all, update_all, cx);
        })
        .detach();
        });
}

/// 监听后台自动下载校验完成后的更新就绪通知，通过常驻 GPUI Root 投递系统通知
fn spawn_update_notification_watcher(
    host: WindowHandle<Root>,
    update_manager: Arc<UpdateManager>,
    ui_state: Arc<UiRuntimeState>,
    store: Arc<SnapshotStore>,
    cx: &mut AsyncApp,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(200))
                .await;

            if ui_state.is_quit_requested() {
                break;
            }

            // 后台告警引擎产生的主动提醒事件 -> 跨平台系统通知
            for event in store.take_alert_events() {
                if ui_state.is_quit_requested() {
                    break;
                }
                let (title, body) = event.format();
                let click_ui = Arc::clone(&ui_state);
                let delivered = host.update(cx, |_root, window, cx| {
                    notifications::push_system_alert(
                        window,
                        cx,
                        title,
                        body,
                        move |_, _, _| {
                            click_ui.request_open_settings();
                        },
                    );
                });
                if delivered.is_err() {
                    break;
                }
            }

            if !update_manager.has_pending_ready_notification() {
                continue;
            }
            let Some(notif) = update_manager.take_ready_notification() else {
                continue;
            };
            let title = crate::tr!(
                "tray.notify_title",
                app = crate::core::app_identity::app_name()
            )
            .into_owned();
            let body = crate::tr!("tray.notify_body", version = notif.version.clone()).into_owned();
            let click_ui = Arc::clone(&ui_state);
            let delivered = host.update(cx, |_root, window, cx| {
                notifications::push_system_update_ready(
                    window,
                    cx,
                    title,
                    body,
                    move |_, _, _| {
                        click_ui.request_open_settings_about();
                    },
                );
            });
            if delivered.is_err() {
                break;
            }
            logging::info(format!(
                "已投递更新就绪系统通知 version={} tag={}",
                notif.version, notif.tag
            ));
        }
    })
    .detach();
}

/// 监听设置主窗口唤起请求（已打开则激活置顶，关闭仅关闭窗口不退出程序）
fn spawn_settings_window_watcher(
    store: Arc<SnapshotStore>,
    ui_state: Arc<UiRuntimeState>,
    update_manager: Arc<UpdateManager>,
    cx: &mut AsyncApp,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let mut settings_handle: Option<WindowHandle<Root>> = None;
        let mut settings_view: Option<Entity<SettingsView>> = None;
        let settings_hwnd = Arc::new(AtomicIsize::new(0));

        loop {
            cx.background_executor()
                .timer(Duration::from_millis(60))
                .await;

            if ui_state.is_quit_requested() {
                break;
            }

            if !ui_state.take_open_settings_request() {
                continue;
            }
            let open_about = ui_state.take_open_settings_about_request();

            // 若设置主窗口已存在，直接激活并恢复置顶
            if let Some(handle) = settings_handle {
                let view = settings_view.clone();
                let alive = handle
                    .update(cx, |_root, window, _cx| {
                        if open_about && let Some(view) = &view {
                            view.update(_cx, |view, cx| view.show_about_section(cx));
                        }
                        window.activate_window();
                    })
                    .is_ok();
                if alive {
                    #[cfg(target_os = "windows")]
                    platform::windows::bring_window_to_front(settings_hwnd.load(Ordering::Acquire));
                    continue;
                }
                settings_handle = None;
                settings_view = None;
                settings_hwnd.store(0, Ordering::Release);
            }

            let window_size = size(px(960.0), px(640.0));
            let centered = cx.update(|app| Bounds::centered(None, window_size, app));

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(centered)),
                titlebar: Some(TitlebarOptions {
                    title: Some(crate::core::app_identity::settings_window_title().into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                focus: true,
                show: true,
                kind: WindowKind::Normal,
                is_movable: true,
                is_resizable: true,
                is_minimizable: true,
                window_background: WindowBackgroundAppearance::Opaque,
                window_min_size: Some(size(px(720.0), px(480.0))),
                ..Default::default()
            };

            let store_win = Arc::clone(&store);
            let ui_win = Arc::clone(&ui_state);
            let update_win = Arc::clone(&update_manager);
            let hwnd_out = Arc::clone(&settings_hwnd);
            let view_out: Rc<RefCell<Option<Entity<SettingsView>>>> = Rc::new(RefCell::new(None));
            let view_slot = Rc::clone(&view_out);
            hwnd_out.store(0, Ordering::Release);

            let open_task = cx.open_window(options, move |window, cx| {
                #[cfg(target_os = "windows")]
                if let Some(h) =
                    platform::windows::attach_settings_window(window, ui_win.is_app_light_theme())
                {
                    hwnd_out.store(h, Ordering::Release);
                }
                let view = cx.new(|cx| {
                    SettingsView::new(store_win, ui_win, update_win, open_about, window, cx)
                });
                *view_slot.borrow_mut() = Some(view.clone());
                cx.new(|cx| Root::new(view, window, cx))
            });

            match open_task.await {
                Ok(handle) => {
                    settings_handle = Some(handle);
                    settings_view = view_out.borrow_mut().take();
                    #[cfg(target_os = "windows")]
                    platform::windows::bring_window_to_front(settings_hwnd.load(Ordering::Acquire));
                }
                Err(err) => {
                    eprintln!("open settings window failed: {err:?}");
                }
            }
        }
    })
    .detach();
}
