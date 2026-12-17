use super::*;
use gpui_kit::component::alert::{Alert, AlertVariant};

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
        let foreground = cx.theme().foreground;
        let muted = cx.theme().muted_foreground;

        let mut version_row = h_flex().items_center().gap(px(6.0)).child(
            div()
                .text_sm()
                .child(format!("v{}", status.current_version)),
        );
        if app_identity::IS_DEV {
            version_row = version_row.child(
                Tag::warning()
                    .xsmall()
                    .rounded_full()
                    .child("DEV"),
            );
        }

        let info_group = group_box("group-about-info", "关于", foreground)
            .child(
                Form::horizontal()
                    .label_width(px(132.0))
                    .children(vec![
                        field_right("当前版本", version_row.into_any_element()),
                        field_right(
                            "更新仓库",
                            div()
                                .min_w(px(0.0))
                                .whitespace_normal()
                                .text_sm()
                                .text_color(muted)
                                .child(repo_display)
                                .into_any_element(),
                        ),
                        field_right(
                            "运行日志",
                            Button::new("btn-open-logs-dir")
                                .small()
                                .outline()
                                .label("打开日志目录")
                                .on_click(cx.listener(|_, _, _, _| {
                                    let dir = logging::logs_dir();
                                    if let Err(err) = platform::open_directory(&dir) {
                                        logging::error(format!("打开日志目录失败: {err}"));
                                    }
                                }))
                                .into_any_element(),
                        ),
                    ]),
            )
            .into_any_element();

        let busy = matches!(
            status.phase,
            UpdatePhase::Checking | UpdatePhase::Downloading | UpdatePhase::Installing
        ) || self.update_manager.is_busy();
        let check_label = if status.phase == UpdatePhase::Checking {
            "检查中..."
        } else {
            "检查更新"
        };
        let check_btn = Button::new("btn-check-update")
            .small()
            .outline()
            .label(check_label)
            .disabled(busy)
            .on_click(cx.listener(|this, _, _, cx| {
                this.start_update_check(cx);
            }));

        let (status_text, status_color) = match status.phase {
            UpdatePhase::Idle => ("可手动检查新版本".to_string(), muted),
            UpdatePhase::Checking => ("正在检查更新...".to_string(), muted),
            UpdatePhase::UpToDate => ("当前已是最新版本".to_string(), cx.theme().success),
            UpdatePhase::Available => ("发现新版本".to_string(), cx.theme().info),
            UpdatePhase::Downloading => ("正在下载更新...".to_string(), cx.theme().info),
            UpdatePhase::Ready => (
                "更新已下载，等待安装".to_string(),
                cx.theme().success,
            ),
            UpdatePhase::Installing => ("正在安装更新...".to_string(), cx.theme().info),
            UpdatePhase::Error => match status.error_code {
                Some(UpdateErrorCode::RepoNotConfigured) => {
                    ("未配置更新仓库".to_string(), cx.theme().warning)
                }
                Some(UpdateErrorCode::NoReleaseYet) => {
                    ("暂无已发布版本".to_string(), muted)
                }
                Some(UpdateErrorCode::Busy) => {
                    ("更新操作正在进行".to_string(), muted)
                }
                _ => ("更新未完成".to_string(), cx.theme().danger),
            },
        };

        let mut update_group = group_box("group-about-update", "版本更新", foreground).child(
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
            let mut label = format!("新版本 v{latest}");
            if let Some(date) = status.published_at.as_deref().and_then(|s| s.get(..10)) {
                label.push_str(&format!("（{date}）"));
            }
            update_group = update_group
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
            update_group = update_group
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
                            .child("更新说明"),
                    )
                    .child(
                        div()
                            .id("update-notes-scroll")
                            .w_full()
                            .min_w(px(0.0))
                            .max_h(px(220.0))
                            .track_scroll(&self.notes_scroll)
                            .overflow_y_scroll()
                            .overflow_x_hidden()
                            .vertical_scrollbar(&self.notes_scroll)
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
                _ => format!(
                    "已下载 {:.1} MiB",
                    status.downloaded_bytes as f64 / 1_048_576.0
                ),
            };
            update_group = update_group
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
                            .with_size(px(6.0)),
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
                update_group = update_group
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
            Some("安装并重启")
        } else if status.phase == UpdatePhase::Available
            || (status.phase == UpdatePhase::Error && status.can_download)
        {
            Some("下载并更新")
        } else {
            None
        };

        let mut action_row = h_flex().items_center().gap(px(8.0));
        if let Some(label) = primary_label {
            action_row = action_row.child(
                Button::new("btn-update-primary")
                    .small()
                    .primary()
                    .label(label)
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if primary_install {
                            this.install_staged_update(cx);
                        } else {
                            this.start_update_download(cx);
                        }
                    })),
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
                .label("前往 Releases")
                .on_click(cx.listener(move |_, _, _, _| {
                    platform::open_external_url(&releases_url);
                })),
        );
        update_group = update_group
            .child(Separator::horizontal().w_full().h(px(1.0)))
            .child(action_row.into_any_element());

        section_page(
            "关于与更新",
            vec![info_group, update_group.into_any_element()],
        )
    }
}
