use super::{CopyTejApp, Tab};
use crate::commands;
use crate::engine::{FileStatus, TransferFile, TransferJob};
use crate::store::db::TransferJobSummary;
use bytesize::ByteSize;
use chrono::{DateTime, Local};
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::resizable::{h_resizable, resizable_panel};
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::component::{ActiveTheme, Disableable};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;
use uuid::Uuid;

impl CopyTejApp {
    pub(super) fn select_history_job(&mut self, job_id: Uuid, cx: &mut Context<Self>) {
        if self.selected_history_job_id == Some(job_id) && self.selected_history_detail.is_some() {
            return;
        }
        self.selected_history_job_id = Some(job_id);
        self.selected_history_detail = None;
        self.selected_history_loading = true;

        let db = Arc::clone(&self.db);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { commands::get_job_details(&db, job_id) })
                .await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| {
                    if this.selected_history_job_id == Some(job_id) {
                        this.selected_history_loading = false;
                        match res {
                            Ok(job) => this.selected_history_detail = job,
                            Err(e) => {
                                this.status_banner =
                                    Some((format!("Failed to load job details: {}", e), true));
                            }
                        }
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn retry_failed_files(
        &mut self,
        failed_srcs: Vec<String>,
        dest_dir: String,
        is_move: bool,
        cx: &mut Context<Self>,
    ) {
        if failed_srcs.is_empty() {
            return;
        }
        let q_mgr = Arc::clone(&self.queue_manager);
        let count = failed_srcs.len();
        let (tx, rx) = async_channel::bounded(1);
        self.rt_handle.spawn(async move {
            let res = q_mgr
                .add_job(failed_srcs, dest_dir, is_move)
                .await
                .map_err(|e| e.to_string());
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            if let Ok(res) = rx.recv().await
                && let Some(this) = this.upgrade()
            {
                this.update(cx, |this, cx| {
                    match res {
                        Ok(_) => {
                            this.active_tab = Tab::Transfers;
                            this.status_banner = Some((
                                format!(
                                    "Retrying {} failed {}.",
                                    count,
                                    if count == 1 { "file" } else { "files" }
                                ),
                                false,
                            ));
                            this.schedule_refresh_active_jobs(cx);
                        }
                        Err(err) => {
                            this.status_banner =
                                Some((format!("Failed to retry files: {}", err), true));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn export_history_job(
        &self,
        job_id: Uuid,
        format: &'static str,
        cx: &mut Context<Self>,
    ) {
        let db = Arc::clone(&self.db);
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    match commands::get_job_details(&db, job_id) {
                        Ok(Some(full_job)) => commands::export_job_report(&full_job, format),
                        Ok(None) => Err("Job not found.".to_string()),
                        Err(e) => Err(e),
                    }
                })
                .await;
            if let Some(this) = this.upgrade() {
                this.update(cx, |this, cx| {
                    match res {
                        Ok(msg) => this.status_banner = Some((msg, false)),
                        Err(e) => this.status_banner = Some((e, true)),
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn render_history_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_6()
                    .py_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child(format!("Transfer history ({})", self.history_jobs.len())),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("refresh-history-btn")
                                    .outline()
                                    .label("Refresh")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.schedule_refresh_history(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("clear-history-btn")
                                    .danger()
                                    .outline()
                                    .disabled(self.history_jobs.is_empty())
                                    .label("Clear history")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.selected_history_job_id = None;
                                        this.selected_history_detail = None;
                                        let db = Arc::clone(&this.db);
                                        cx.spawn(async move |this, cx| {
                                            let _ = cx
                                                .background_executor()
                                                .spawn(async move { commands::clear_history(&db) })
                                                .await;
                                            if let Some(this) = this.upgrade() {
                                                this.update(cx, |this, cx| {
                                                    this.schedule_refresh_history(cx);
                                                });
                                            }
                                        })
                                        .detach();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    h_resizable("history-split")
                        .child(
                            resizable_panel()
                                .size(px(380.0))
                                .size_range(px(260.0)..px(640.0))
                                .child(self.render_history_list(cx)),
                        )
                        .child(resizable_panel().child(self.render_history_inspector(cx))),
                ),
            )
    }

    fn render_history_list(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .size_full()
            .overflow_y_scrollbar()
            .children(if self.history_jobs.is_empty() {
                vec![
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .p_12()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("No past transfer history.")
                        .into_any_element(),
                ]
            } else {
                self.history_jobs
                    .iter()
                    .map(|job| self.render_history_item(job, cx))
                    .collect()
            })
    }

    fn render_history_item(&self, job: &TransferJobSummary, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let job_id = job.id;
        let is_selected = self.selected_history_job_id == Some(job_id);

        let date_str = job
            .started_at
            .and_then(|ts| DateTime::from_timestamp(ts, 0))
            .map(|dt| {
                dt.with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "Unknown date".to_string());

        let total_size_str = ByteSize(job.bytes_total).to_string();
        let files_count = job.files_total;
        let status_color = self.status_badge_color(&job.status, cx);
        let job_key = Self::job_element_key(job_id);

        div()
            .id(("history-item", job_key))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(if is_selected {
                theme.primary
            } else {
                theme.border
            })
            .bg(if is_selected {
                theme.accent
            } else {
                theme.secondary
            })
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.select_history_job(job_id, cx);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_sm()
                            .text_color(theme.foreground)
                            .child(format!("Job {}", &job.id.to_string()[..8])),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(Badge::new().child(if job.is_move { "Move" } else { "Copy" }))
                            .child(
                                Badge::new()
                                    .color(status_color)
                                    .child(format!("{:?}", job.status)),
                            ),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} • {} files • {}",
                        date_str, files_count, total_size_str
                    )),
            )
            .into_any_element()
    }

    fn render_history_inspector(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        let Some(job_id) = self.selected_history_job_id else {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .p_8()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(
                    "Select a transfer from the list to inspect its files, checksums, and errors.",
                )
                .into_any_element();
        };

        if self.selected_history_loading {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .p_8()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("Loading job details…")
                .into_any_element();
        }

        let Some(ref job) = self.selected_history_detail else {
            return div()
                .flex()
                .items_center()
                .justify_center()
                .size_full()
                .p_8()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child("No details available for this job.")
                .into_any_element();
        };

        self.render_job_detail(job_id, job, cx).into_any_element()
    }

    fn render_job_detail(
        &self,
        job_id: Uuid,
        job: &TransferJob,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let job_key = Self::job_element_key(job_id);
        let status_color = self.status_badge_color(&job.status, cx);
        let failed_srcs: Vec<String> = job
            .files
            .iter()
            .filter(|f| matches!(f.status, FileStatus::Error(_)))
            .map(|f| f.src.clone())
            .collect();
        let retry_dest = job.dest_dir.clone();
        let retry_is_move = job.is_move;
        let failed_count = failed_srcs.len();

        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_5()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .flex_wrap()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.foreground)
                                    .child(format!("Job {}", &job.id.to_string()[..8])),
                            )
                            .child(Badge::new().child(if job.is_move { "Move" } else { "Copy" }))
                            .child(
                                Badge::new()
                                    .color(status_color)
                                    .child(format!("{:?}", job.status)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(failed_count > 0, |this| {
                                let srcs = failed_srcs.clone();
                                let dest = retry_dest.clone();
                                this.child(
                                    Button::new(("retry", job_key))
                                        .primary()
                                        .label(format!("Retry failed ({})", failed_count))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.retry_failed_files(
                                                srcs.clone(),
                                                dest.clone(),
                                                retry_is_move,
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .child(
                                Button::new(("csv", job_key))
                                    .outline()
                                    .label("Export CSV…")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.export_history_job(job_id, "csv", cx);
                                    })),
                            )
                            .child(
                                Button::new(("json", job_key))
                                    .outline()
                                    .label("Export JSON…")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.export_history_job(job_id, "json", cx);
                                    })),
                            )
                            .child(
                                Button::new(("del", job_key))
                                    .danger()
                                    .outline()
                                    .label("Delete")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if this.selected_history_job_id == Some(job_id) {
                                            this.selected_history_job_id = None;
                                            this.selected_history_detail = None;
                                        }
                                        let db = Arc::clone(&this.db);
                                        cx.spawn(async move |this, cx| {
                                            let _ =
                                                cx.background_executor()
                                                    .spawn(async move {
                                                        commands::delete_job(&db, job_id)
                                                    })
                                                    .await;
                                            if let Some(this) = this.upgrade() {
                                                this.update(cx, |this, cx| {
                                                    this.schedule_refresh_history(cx);
                                                });
                                            }
                                        })
                                        .detach();
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .text_xs()
                    .child(format!(
                        "Transferred: {} / {}",
                        ByteSize(job.bytes_done),
                        ByteSize(job.bytes_total)
                    ))
                    .child(format!("Files: {}", job.files.len()))
                    .child(
                        div()
                            .font_family("Consolas, monospace")
                            .text_color(theme.muted_foreground)
                            .truncate()
                            .child(format!("Destination: {}", job.dest_dir)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.foreground)
                            .child(format!("Files ({})", job.files.len())),
                    )
                    .children(
                        job.files
                            .iter()
                            .enumerate()
                            .map(|(ix, file)| self.render_inspector_file(ix, file, cx)),
                    ),
            )
    }

    fn render_inspector_file(
        &self,
        ix: usize,
        file: &TransferFile,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let (status_label, status_color) = match &file.status {
            FileStatus::Queued => ("Queued", theme.muted_foreground),
            FileStatus::Copying => ("Copying", theme.primary),
            FileStatus::Verifying => ("Verifying", theme.primary),
            FileStatus::Done => ("Done", theme.success),
            FileStatus::Skipped => ("Skipped", theme.warning),
            FileStatus::Error(_) => ("Error", theme.danger),
        };

        let hash_line = match (file.hash_src.as_deref(), file.hash_dest.as_deref()) {
            (Some(s), Some(d)) => {
                let s_short = &s[..s.len().min(12)];
                let d_short = &d[..d.len().min(12)];
                let match_label = if s == d { "match" } else { "mismatch" };
                Some(format!(
                    "Checksum: {} / {} ({})",
                    s_short, d_short, match_label
                ))
            }
            (Some(s), None) => Some(format!("Source hash: {}", &s[..s.len().min(16)])),
            _ => None,
        };

        div()
            .id(("inspector-file", ix))
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_family("Consolas, monospace")
                            .text_color(theme.foreground)
                            .truncate()
                            .child(file.src.clone()),
                    )
                    .child(Badge::new().color(status_color).child(status_label)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!(
                        "{} / {}",
                        ByteSize(file.bytes_done),
                        ByteSize(file.bytes_total)
                    )),
            )
            .when_some(hash_line, |this, line| {
                this.child(
                    div()
                        .text_xs()
                        .font_family("Consolas, monospace")
                        .text_color(theme.muted_foreground)
                        .child(line),
                )
            })
            .when_some(file.error.clone(), |this, err| {
                this.child(div().text_xs().text_color(theme.danger).child(err))
            })
    }
}
