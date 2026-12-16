use super::*;

impl SettingsView {
    fn start_update_check(&mut self, cx: &mut Context<Self>) {
        let repo = self.ui_state.config_snapshot().update.github_repo;
        updater::spawn_check(Arc::clone(&self.update_manager), repo);
        cx.notify();
    }

    fn start_update_download(&mut self, cx: &mut Context<Self>) {
        updater::spawn_download(Arc::clone(&self.update_manager));
        cx.notify();
    }

    fn install_staged_update(&mut self, cx: &mut Context<Self>) {
        if let Err(message) = platform::check_self_update_writable() {
            self.update_manager.report_install_failed(&message);
            cx.notify();
            return;
        }
        let Some(staged_path) = self.update_manager.status().staged_path else {
            self.update_manager
                .report_install_failed("未找到已下载的更新包，请重新下载。");
            cx.notify();
            return;
        };
        if self.update_manager.begin_install().is_err() {
            cx.notify();
            return;
        }
        match platform::launch_staged_update_installer(&staged_path) {
            Ok(()) => {
                self.ui_state.request_quit();
            }
            Err(message) => {
                self.update_manager
                    .report_install_failed(&format!("启动更新助手失败：{message}"));
            }
        }
        cx.notify();
    }

    pub(super) fn render_about(&self, cx: &mut Context<Self>) -> AnyElement {
        let repo = self.ui_state.config_snapshot().update.github_repo;
        let repo_display = if repo.trim().is_empty() {
            "未配置".to_string()
        } else {
            repo.trim().to_string()
        };
        let status = self.update_manager.status();

        let mut current_version_row = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(theme::TEXT_PRIMARY))
                    .child(format!("v{}", status.current_version)),
            );
        if app_identity::IS_DEV {
            current_version_row =
                current_version_row.child(theme::dev_badge(&theme::TextPalette::LIGHT));
        }

        let info_card = section_card()
            .child(setting_row(
                "当前版本",
                current_version_row.into_any_element(),
            ))
            .child(row_divider())
            .child(setting_row(
                "更新仓库",
                div()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .text_size(px(12.5))
                    .text_color(rgb(theme::TEXT_SECONDARY))
                    .child(repo_display)
                    .into_any_element(),
            ))
            .child(row_divider())
            .child(setting_row(
                "运行日志",
                action_button(
                    "btn-open-logs-dir",
                    "打开日志目录",
                    false,
                    cx.listener(|_, _, _, _| {
                        let dir = logging::logs_dir();
                        if let Err(err) = platform::open_directory(&dir) {
                            logging::error(format!("打开日志目录失败: {err}"));
                        }
                    }),
                ),
            ));

        let busy = matches!(
            status.phase,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
        ) || self.update_manager.is_busy();
        let check_label = if status.phase == UpdatePhase::Checking {
            "检查中..."
        } else {
            "检查更新"
        };
        let check_btn = action_button_enabled(
            "btn-check-update",
            check_label,
            false,
            !busy,
            cx.listener(|this, _, _, cx| {
                this.start_update_check(cx);
            }),
        );

        let (status_text, status_color) = match status.phase {
            UpdatePhase::Idle => ("可手动检查新版本".to_string(), rgb(theme::TEXT_SECONDARY)),
            UpdatePhase::Checking => ("正在检查更新...".to_string(), rgb(theme::TEXT_SECONDARY)),
            UpdatePhase::UpToDate => ("当前已是最新版本".to_string(), rgb(theme::COLOR_OK)),
            UpdatePhase::Available => ("发现新版本".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Downloading => ("正在下载更新...".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Ready => ("更新已下载，等待安装".to_string(), rgb(theme::COLOR_OK)),
            UpdatePhase::Installing => ("正在安装更新...".to_string(), rgb(theme::COLOR_INFO)),
            UpdatePhase::Error => match status.error_code {
                Some(UpdateErrorCode::RepoNotConfigured) => {
                    ("未配置更新仓库".to_string(), rgb(theme::COLOR_WARN))
                }
                Some(UpdateErrorCode::NoReleaseYet) => {
                    ("暂无已发布版本".to_string(), rgb(theme::TEXT_SECONDARY))
                }
                Some(UpdateErrorCode::Busy) => {
                    ("更新操作正在进行".to_string(), rgb(theme::TEXT_SECONDARY))
                }
                _ => ("更新未完成".to_string(), rgb(theme::COLOR_CRIT)),
            },
        };

        let mut update_card = section_card()
            .child(setting_row("版本更新", check_btn))
            .child(row_divider())
            .child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(status_color)
                    .child(status_text),
            );

        if let Some(latest) = status.latest_version.as_deref()
            && !matches!(status.phase, UpdatePhase::Idle | UpdatePhase::UpToDate)
        {
            let mut label = format!("新版本 v{latest}");
            if let Some(date) = status.published_at.as_deref().and_then(|s| s.get(..10)) {
                label.push_str(&format!("（{date}）"));
            }
            update_card = update_card.child(row_divider()).child(
                div()
                    .w_full()
                    .min_w(px(0.0))
                    .whitespace_normal()
                    .py(px(6.0))
                    .text_size(px(12.5))
                    .text_color(rgb(theme::COLOR_INFO))
                    .child(label),
            );
        }

        if let Some(notes) = status
            .notes
            .as_deref()
            .filter(|notes| !notes.trim().is_empty())
        {
            update_card = update_card.child(row_divider()).child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w(px(0.0))
                    .gap(px(6.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(rgb(theme::TEXT_PRIMARY))
                            .child("更新说明"),
                    )
                    .child(
                        div()
                            .id("update-notes-scroll")
                            .w_full()
                            .min_w(px(0.0))
                            .max_h(px(220.0))
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .child(
                                div()
                                    .w_full()
                                    .min_w(px(0.0))
                                    .whitespace_normal()
                                    .text_size(px(12.0))
                                    .text_color(rgb(theme::TEXT_SECONDARY))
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
                _ => format!(
                    "已下载 {:.1} MiB",
                    status.downloaded_bytes as f64 / 1_048_576.0
                ),
            };
            update_card = update_card.child(row_divider()).child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .py(px(8.0))
                    .child(
                        div()
                            .w_full()
                            .h(px(6.0))
                            .rounded(px(3.0))
                            .bg(rgba(theme::BG_TRACK))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(ratio))
                                    .rounded(px(3.0))
                                    .bg(rgb(theme::COLOR_INFO)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w(px(0.0))
                            .whitespace_normal()
                            .text_size(px(12.0))
                            .text_color(rgb(theme::TEXT_SECONDARY))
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
                update_card = update_card.child(row_divider()).child(
                    div()
                        .w_full()
                        .min_w(px(0.0))
                        .whitespace_normal()
                        .py(px(6.0))
                        .text_size(px(12.0))
                        .text_color(rgb(theme::COLOR_CRIT))
                        .child(message.to_string()),
                );
            }
        }

        let install_retry = status.phase == UpdatePhase::Error
            && status.error_code == Some(UpdateErrorCode::InstallFailed)
            && status.staged_path.is_some();
        let primary_install = install_retry || status.phase == UpdatePhase::Ready;
        let primary_label = if primary_install {
            Some("安装并重启")
        } else if !primary_install
            && (status.phase == UpdatePhase::Available
                || (status.phase == UpdatePhase::Error && status.can_download))
        {
            Some("下载并更新")
        } else {
            None
        };

        let mut action_row = div().flex().items_center().gap(px(8.0)).py(px(8.0));
        if let Some(label) = primary_label {
            action_row = action_row.child(action_button_enabled(
                "btn-update-primary",
                label,
                true,
                !busy,
                cx.listener(move |this, _, _, cx| {
                    if primary_install {
                        this.install_staged_update(cx);
                    } else {
                        this.start_update_download(cx);
                    }
                }),
            ));
        }
        let releases_url = status.release_url.clone().unwrap_or_else(|| {
            let repo_trim = repo.trim().trim_matches('/');
            if repo_trim.is_empty() {
                "https://github.com/kentxxq/peek-panel/releases".to_string()
            } else {
                format!("https://github.com/{repo_trim}/releases")
            }
        });
        action_row = action_row.child(action_button(
            "btn-open-releases",
            "前往 Releases",
            false,
            cx.listener(move |_, _, _, _| {
                platform::open_external_url(&releases_url);
            }),
        ));
        update_card = update_card
            .child(row_divider())
            .child(action_row.into_any_element());

        section_page(
            "关于与更新",
            vec![info_card.into_any_element(), update_card.into_any_element()],
        )
    }
}
