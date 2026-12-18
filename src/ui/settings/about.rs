use super::*;
use gpui_kit::component::alert::{Alert, AlertVariant};

impl SettingsView {
    fn start_update_check(&mut self, cx: &mut Context<Self>) {
        let repo = self.ui_state.config_snapshot().update.github_repo;
        let outcomes = Arc::clone(&self.manual_update_outcomes);
        updater::spawn_check_with_completion(
            Arc::clone(&self.update_manager),
            repo,
            move |status| {
                outcomes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(ManualUpdateOutcome::Check(status));
            },
        );
        cx.notify();
    }

    fn start_update_download(&mut self, cx: &mut Context<Self>) {
        let outcomes = Arc::clone(&self.manual_update_outcomes);
        updater::spawn_download_with_completion(
            Arc::clone(&self.update_manager),
            move |status| {
                outcomes
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(ManualUpdateOutcome::Download(status));
            },
        );
        cx.notify();
    }

    fn install_staged_update(&mut self, cx: &mut Context<Self>) {
        if let Err(message) = platform::check_self_update_writable() {
            self.update_manager.report_install_failed(&message);
            self.toast_operation_error(message);
            cx.notify();
            return;
        }
        let Some(staged_path) = self.update_manager.status().staged_path else {
            let message = crate::tr!("settings.about.missing_staged").into_owned();
            self.update_manager.report_install_failed(&message);
            self.toast_operation_error(message);
            cx.notify();
            return;
        };
        if let Err(status) = self.update_manager.begin_install() {
            let message = status
                .error_message
                .filter(|message| !message.trim().is_empty())
                .unwrap_or_else(|| crate::tr!("settings.about.err_incomplete").into_owned());
            self.toast_operation_error(message);
            cx.notify();
            return;
        }
        match platform::launch_staged_update_installer(&staged_path) {
            Ok(()) => {
                self.ui_state.request_quit();
            }
            Err(message) => {
                let message =
                    crate::tr!("settings.about.helper_failed", message = message).into_owned();
                self.update_manager.report_install_failed(&message);
                self.toast_operation_error(message);
            }
        }
        cx.notify();
    }

    pub(super) fn about_page(&self, cx: &mut Context<Self>) -> SettingPage {
        let about_ready = self.update_manager.status().phase == UpdatePhase::Ready;
        let repo = self.ui_state.config_snapshot().update.github_repo;
        let repo_display = if repo.trim().is_empty() {
            crate::tr!("common.unconfigured").into_owned()
        } else {
            repo.trim().to_string()
        };
        let current_version = self.update_manager.status().current_version;

        let version_item = SettingItem::new(
            crate::tr!("settings.about.current_version").into_owned(),
            SettingField::render(move |_, _, _| {
                let mut row = h_flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(div().text_sm().child(format!("v{current_version}")));
                if app_identity::IS_DEV {
                    row = row.child(
                        Tag::warning()
                            .xsmall()
                            .rounded_full()
                            .child("DEV"),
                    );
                }
                row.into_any_element()
            }),
        );

        let repo_item = SettingItem::new(
            crate::tr!("settings.about.repo").into_owned(),
            SettingField::render({
                let repo_display = repo_display.clone();
                move |_, _, _| {
                    div()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .text_sm()
                        .child(repo_display.clone())
                        .into_any_element()
                }
            }),
        );

        let logs_item = SettingItem::new(
            crate::tr!("settings.about.logs").into_owned(),
            SettingField::render(move |_, _, _| {
                Button::new("btn-open-logs-dir")
                    .small()
                    .outline()
                    .label(crate::tr!("settings.about.open_logs").into_owned())
                    .on_click(|_, window, cx| {
                        let dir = logging::logs_dir();
                        if let Err(err) = platform::open_directory(&dir) {
                            logging::error(format!("打开日志目录失败: {err}"));
                            notifications::push_toast(
                                window,
                                cx,
                                ToastMessage::error(
                                    crate::tr!("notify.operation_failed").into_owned(),
                                    crate::tr!(
                                        "notify.settings.open_logs_failed",
                                        error = err
                                    )
                                    .into_owned(),
                                ),
                            );
                        }
                    })
                    .into_any_element()
            }),
        );

        // 短页面使用无标题分组保持侧栏一级直达
        let info_group = SettingGroup::new().items([version_item, repo_item, logs_item]);

        let update_title = crate::tr!("settings.about.update").into_owned();
        let update_manager = Arc::clone(&self.update_manager);
        let notes_scroll = self.notes_scroll.clone();
        let weak = cx.weak_entity();
        let update_item = SettingItem::render(move |_, _, cx| {
            let status = update_manager.status();
            let muted = cx.theme().muted_foreground;
            let busy = matches!(
                status.phase,
                UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
            ) || update_manager.is_busy();
            let check_label = if status.phase == UpdatePhase::Checking {
                crate::tr!("settings.about.checking").into_owned()
            } else {
                crate::tr!("settings.about.check_update").into_owned()
            };
            let check_weak = weak.clone();
            let check_btn = Button::new("btn-check-update")
                .small()
                .outline()
                .label(check_label)
                .disabled(busy)
                .on_click(move |_, _, cx| {
                    let _ = check_weak.update(cx, |view, cx| view.start_update_check(cx));
                });

            let (status_text, status_color) = match status.phase {
                UpdatePhase::Idle => (
                    crate::tr!("settings.about.status_idle").into_owned(),
                    muted,
                ),
                UpdatePhase::Checking => (
                    crate::tr!("settings.about.status_checking").into_owned(),
                    muted,
                ),
                UpdatePhase::UpToDate => (
                    crate::tr!("settings.about.status_uptodate").into_owned(),
                    cx.theme().success,
                ),
                UpdatePhase::Available => (
                    crate::tr!("settings.about.status_available").into_owned(),
                    cx.theme().info,
                ),
                UpdatePhase::Downloading => (
                    crate::tr!("settings.about.status_downloading").into_owned(),
                    cx.theme().info,
                ),
                UpdatePhase::Ready => (
                    crate::tr!("settings.about.status_ready").into_owned(),
                    cx.theme().success,
                ),
                UpdatePhase::Installing => (
                    crate::tr!("settings.about.status_installing").into_owned(),
                    cx.theme().info,
                ),
                UpdatePhase::Error => match status.error_code {
                    Some(UpdateErrorCode::RepoNotConfigured) => (
                        crate::tr!("settings.about.err_repo_missing").into_owned(),
                        cx.theme().warning,
                    ),
                    Some(UpdateErrorCode::NoReleaseYet) => (
                        crate::tr!("settings.about.err_no_release").into_owned(),
                        muted,
                    ),
                    Some(UpdateErrorCode::Busy) => (
                        crate::tr!("settings.about.err_busy").into_owned(),
                        muted,
                    ),
                    _ => (
                        crate::tr!("settings.about.err_incomplete").into_owned(),
                        cx.theme().danger,
                    ),
                },
            };

            let mut container = v_flex().w_full().min_w(px(0.0)).gap(px(10.0)).child(
                h_flex()
                    .w_full()
                    .min_w(px(0.0))
                    .justify_between()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(status_color)
                            .child(status_text),
                    )
                    .child(check_btn.into_any_element()),
            );

            if let Some(latest) = status.latest_version.as_deref()
                && !matches!(status.phase, UpdatePhase::Idle | UpdatePhase::UpToDate)
            {
                let label = match status.published_at.as_deref().and_then(|s| s.get(..10)) {
                    Some(date) => crate::tr!(
                        "settings.about.latest_version_dated",
                        version = latest,
                        date = date
                    )
                    .into_owned(),
                    None => crate::tr!("settings.about.latest_version", version = latest)
                        .into_owned(),
                };
                container = container
                    .child(Separator::horizontal().w_full().h(px(1.0)))
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_sm()
                            .text_color(cx.theme().info)
                            .child(label),
                    );
            }

            if let Some(notes) = status
                .notes
                .as_deref()
                .filter(|notes| !notes.trim().is_empty())
            {
                container = container
                    .child(Separator::horizontal().w_full().h(px(1.0)))
                    .child(
                        v_flex()
                            .w_full()
                            .min_w(px(0.0))
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_medium()
                                    .child(crate::tr!("settings.about.notes").into_owned()),
                            )
                            .child(
                                div()
                                    .id("update-notes-scroll")
                                    .w_full()
                                    .min_w(px(0.0))
                                    .max_h(px(220.0))
                                    .track_scroll(&notes_scroll)
                                    .overflow_y_scroll()
                                    .overflow_x_hidden()
                                    .vertical_scrollbar(&notes_scroll)
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w(px(0.0))
                                            .whitespace_normal()
                                            .text_sm()
                                            .text_color(muted)
                                            .child(notes.to_string()),
                                    ),
                            ),
                    );
            }

            if status.phase == UpdatePhase::Downloading {
                let total = status.total_bytes.unwrap_or(0);
                let ratio = if total > 0 {
                    (status.downloaded_bytes as f32 / total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let progress_text = match status.total_bytes {
                    Some(total) if total > 0 => format!(
                        "{:.1} / {:.1} MiB",
                        status.downloaded_bytes as f64 / 1_048_576.0,
                        total as f64 / 1_048_576.0
                    ),
                    _ => crate::tr!(
                        "settings.about.downloaded_mib",
                        size = format!("{:.1}", status.downloaded_bytes as f64 / 1_048_576.0)
                    )
                    .into_owned(),
                };
                container = container
                    .child(Separator::horizontal().w_full().h(px(1.0)))
                    .child(
                        v_flex()
                            .w_full()
                            .min_w(px(0.0))
                            .gap(px(6.0))
                            .child(
                                Progress::new("update-download-progress")
                                    .value(ratio * 100.0)
                                    .color(cx.theme().primary)
                                    .with_size(px(6.0))
                                    .accessibility_label(
                                        crate::tr!("a11y.update.download_progress").into_owned(),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_sm()
                                    .text_color(muted)
                                    .child(progress_text),
                            ),
                    );
            }

            if status.phase == UpdatePhase::Error {
                let simple_error = matches!(
                    status.error_code,
                    Some(UpdateErrorCode::NoReleaseYet) | Some(UpdateErrorCode::RepoNotConfigured)
                );
                if !simple_error
                    && let Some(message) = status
                        .error_message
                        .as_deref()
                        .filter(|message| !message.trim().is_empty())
                {
                    container = container
                        .child(Separator::horizontal().w_full().h(px(1.0)))
                        .child(
                            Alert::new("update-error", message.to_string())
                                .with_variant(AlertVariant::Error)
                                .icon(IconName::CircleX),
                        );
                }
            }

            let install_retry = status.phase == UpdatePhase::Error
                && status.error_code == Some(UpdateErrorCode::InstallFailed)
                && status.staged_path.is_some();
            let primary_install = install_retry || status.phase == UpdatePhase::Ready;
            let primary_label = if primary_install {
                Some(crate::tr!("settings.about.install_restart").into_owned())
            } else if status.phase == UpdatePhase::Available
                || (status.phase == UpdatePhase::Error && status.can_download)
            {
                Some(crate::tr!("settings.about.download_update").into_owned())
            } else {
                None
            };

            let mut action_row = h_flex().items_center().gap(px(8.0));
            if let Some(label) = primary_label {
                let primary_weak = weak.clone();
                action_row = action_row.child(
                    Button::new("btn-update-primary")
                        .small()
                        .primary()
                        .label(label)
                        .disabled(busy)
                        .on_click(move |_, _, cx| {
                            let _ = primary_weak.update(cx, |view, cx| {
                                if primary_install {
                                    view.install_staged_update(cx);
                                } else {
                                    view.start_update_download(cx);
                                }
                            });
                        }),
                );
            }
            let releases_url = status.release_url.clone().unwrap_or_else(|| {
                let repo_trim = repo.trim().trim_matches('/');
                if repo_trim.is_empty() {
                    "https://github.com/kentxxq/peek-panel/releases".to_string()
                } else {
                    format!("https://github.com/{repo_trim}/releases")
                }
            });
            action_row = action_row.child(
                Button::new("btn-open-releases")
                    .small()
                    .outline()
                    .label(crate::tr!("settings.about.releases").into_owned())
                    .on_click(move |_, _, _| {
                        platform::open_external_url(&releases_url);
                    }),
            );
            container = container
                .child(Separator::horizontal().w_full().h(px(1.0)))
                .child(action_row.into_any_element());

            container.into_any_element()
        })
        .keywords([update_title.clone()]);

        let update_group = SettingGroup::new().item(update_item);

        let about_title = crate::tr!("settings.nav.about").into_owned();
        // 侧栏小圆点随 UpdatePhase::Ready 持续显示，查看不清除，离开 Ready 或安装后消失
        let sidebar_title = if about_ready {
            format!("{about_title} \u{2022}")
        } else {
            about_title
        };
        let mut page = SettingPage::new(sidebar_title)
            .icon(Icon::new(IconName::Info).with_size(px(16.0)))
            .resettable(false)
            .groups([info_group, update_group]);
        if app_identity::IS_DEV {
            page = page.title_suffix(|_, _| Tag::warning().xsmall().rounded_full().child("DEV"));
        }
        page
    }
}
