use super::{CopyTejApp, Tab};
use crate::engine::JobStatus;
use crate::store::db::TransferJobSummary;
use bytesize::ByteSize;
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

fn format_eta(done_bytes: u64, total_bytes: u64, speed_bps: u64, status: &JobStatus) -> String {
    match status {
        JobStatus::Paused => "Paused".to_string(),
        JobStatus::Queued => "Queued".to_string(),
        JobStatus::Done => "Done".to_string(),
        JobStatus::Canceled => "Canceled".to_string(),
        JobStatus::Error(_) => "Error".to_string(),
        JobStatus::Running => {
            if total_bytes > 0 && done_bytes >= total_bytes {
                "Finalizing…".to_string()
            } else if speed_bps == 0 {
                "Calculating…".to_string()
            } else {
                let rem_bytes = total_bytes.saturating_sub(done_bytes);
                let rem_secs = rem_bytes.div_ceil(speed_bps).max(1);
                let hours = rem_secs / 3600;
                let mins = (rem_secs % 3600) / 60;
                let secs = rem_secs % 60;
                if hours > 0 {
                    format!("ETA {:02}:{:02}:{:02}", hours, mins, secs)
                } else {
                    format!("ETA {:02}:{:02}", mins, secs)
                }
            }
        }
    }
}

impl CopyTejApp {
    pub(super) fn render_transfers_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        if self.active_jobs.is_empty() && self.active_conflict.is_none() {
            return div()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .size_full()
                .p_12()
                .gap_4()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme.foreground)
                        .child("No active transfers"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme.muted_foreground)
                        .child("Start a transfer manually or press Ctrl+Shift+V in Windows Explorer to paste immediately."),
                )
                .child(
                    Button::new("new-transfer-btn")
                        .primary()
                        .label("New transfer")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.active_tab = Tab::NewTransfer;
                            cx.notify();
                        })),
                )
                .into_any_element();
        }

        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .size_full()
            .overflow_y_scrollbar()
            .when_some(self.active_conflict.as_ref(), |this, conflict| {
                this.child(self.render_conflict_banner(conflict, cx))
            })
            .children(
                self.active_jobs
                    .iter()
                    .map(|job| self.render_job_card(job, cx)),
            )
            .into_any_element()
    }

    fn render_job_card(&self, job: &TransferJobSummary, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let job_id = job.id;
        let is_running = job.status == JobStatus::Running;
        let is_paused = job.status == JobStatus::Paused;
        let is_selected = self.selected_active_job_id == Some(job_id);

        let total_bytes = job.bytes_total;
        let done_bytes = job.bytes_done;
        let percent_f32 = if total_bytes > 0 {
            ((done_bytes as f64 / total_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32
        } else {
            0.0
        };
        let percent_label = format!("{:.1}%", percent_f32);

        let speed_str = if is_running && job.speed_bps == 0 && done_bytes < total_bytes {
            "Calculating…".to_string()
        } else {
            format!("{}/s", ByteSize(job.speed_bps))
        };
        let done_str = ByteSize(done_bytes).to_string();
        let total_str = ByteSize(total_bytes).to_string();

        let files_done = job.files_done;
        let files_total = job.files_total;

        let current_file = job.current_file.clone().unwrap_or_else(|| {
            if done_bytes == total_bytes && total_bytes > 0 {
                "Finalizing verification…".to_string()
            } else {
                "Preparing transfer engine…".to_string()
            }
        });

        let eta_str = format_eta(done_bytes, total_bytes, job.speed_bps, &job.status);

        let status_color = self.status_badge_color(&job.status, cx);
        let job_key = Self::job_element_key(job_id);

        div()
            .id(("job-card", job_key))
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(if is_selected {
                theme.primary
            } else {
                theme.border
            })
            .bg(theme.secondary)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selected_active_job_id = Some(job_id);
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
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
                            .child(
                                Button::new(("pause", job_key))
                                    .outline()
                                    .label(if is_paused { "Resume" } else { "Pause" })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if is_paused {
                                            this.queue_manager.resume_job(job_id);
                                        } else {
                                            this.queue_manager.pause_job(job_id);
                                        }
                                        this.schedule_refresh_active_jobs(cx);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new(("cancel", job_key))
                                    .danger()
                                    .outline()
                                    .label("Cancel")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.queue_manager.cancel_job(job_id);
                                        this.schedule_refresh_active_jobs(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                Progress::new(("job-progress", job_key))
                    .value(percent_f32)
                    .accessibility_label(format!("Job progress {}", percent_label)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} / {} ({})", done_str, total_str, percent_label))
                    .child(format!("Speed: {}", speed_str))
                    .child(format!("Files: {} / {}", files_done, files_total))
                    .child(eta_str),
            )
            .child(
                div()
                    .text_xs()
                    .font_family("Consolas, monospace")
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format!("Current: {}", current_file)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::{JobStatus, format_eta};

    #[::core::prelude::v1::test]
    fn test_format_eta_states_and_hours() {
        assert_eq!(format_eta(0, 1000, 0, &JobStatus::Queued), "Queued");
        assert_eq!(format_eta(500, 1000, 100, &JobStatus::Paused), "Paused");
        assert_eq!(format_eta(0, 1000, 0, &JobStatus::Running), "Calculating…");
        assert_eq!(
            format_eta(999, 1000, 1000, &JobStatus::Running),
            "ETA 00:01"
        );
        assert_eq!(format_eta(0, 3661, 1, &JobStatus::Running), "ETA 01:01:01");
        assert_eq!(
            format_eta(1000, 1000, 500, &JobStatus::Running),
            "Finalizing…"
        );
    }
}
