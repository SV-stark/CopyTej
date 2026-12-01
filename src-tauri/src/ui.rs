use crate::commands;
use crate::engine::conflict::{ConflictInfo, ConflictManager, ConflictResolution};
use crate::engine::queue::{QueueManager, TransferEvent};
use crate::engine::{JobStatus, TransferEngine};
use crate::store::db::{DbManager, TransferJobSummary};
use bytesize::ByteSize;
use chrono::{DateTime, Local};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::badge::*;
use gpui_kit::component::button::*;
use gpui_kit::component::scroll::ScrollableElement;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Transfers,
    NewTransfer,
    History,
    Settings,
}

pub struct CopyTejApp {
    db: Arc<DbManager>,
    engine: Arc<TransferEngine>,
    queue_manager: Arc<QueueManager>,
    conflict_manager: Arc<ConflictManager>,
    rt_handle: tokio::runtime::Handle,
    active_tab: Tab,
    active_jobs: Vec<TransferJobSummary>,
    history_jobs: Vec<TransferJobSummary>,
    active_conflict: Option<ConflictInfo>,
    new_src_paths: Vec<String>,
    new_dest_dir: String,
    new_is_move: bool,
    enable_atomic: bool,
    speed_limit_kbps: u64,
    status_banner: Option<(String, bool)>, // (message, is_error)
}

impl CopyTejApp {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        db: Arc<DbManager>,
        engine: Arc<TransferEngine>,
        queue_manager: Arc<QueueManager>,
        conflict_manager: Arc<ConflictManager>,
        rt_handle: tokio::runtime::Handle,
        initial_sources: Vec<String>,
        initial_is_move: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let active_jobs = db.get_active_job_summaries().unwrap_or_default();
        let history_jobs = db.get_history_summaries(50, 0).unwrap_or_default();
        let speed_str = db
            .get_setting("speed_limit_kbps")
            .unwrap_or_default()
            .unwrap_or_default();
        let speed_limit = speed_str.parse::<u64>().unwrap_or(0);
        let enable_atomic = db
            .get_setting("enable_atomic")
            .unwrap_or_default()
            .map(|v| v == "true")
            .unwrap_or(true);

        let (event_tx, event_rx) = async_channel::unbounded::<TransferEvent>();
        let mut broadcast_rx = queue_manager.subscribe();

        // Bridge Tokio broadcast channel into async_channel for GPUI
        rt_handle.spawn(async move {
            loop {
                match broadcast_rx.recv().await {
                    Ok(event) => {
                        if event_tx.send(event).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!("UI event bridge lagged by {} events", skipped);
                        continue;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        // Spawn GPUI background event consumer
        cx.spawn(async move |this, cx| {
            while let Ok(event) = event_rx.recv().await {
                if let Some(this) = this.upgrade() {
                    this.update(cx, |this, cx| {
                        this.handle_transfer_event(event, cx);
                        cx.notify();
                    });
                } else {
                    break;
                }
            }
        })
        .detach();

        Self {
            db,
            engine,
            queue_manager,
            conflict_manager,
            rt_handle,
            active_tab: if !initial_sources.is_empty() {
                Tab::NewTransfer
            } else if !active_jobs.is_empty() {
                Tab::Transfers
            } else {
                Tab::NewTransfer
            },
            active_jobs,
            history_jobs,
            active_conflict: None,
            new_src_paths: initial_sources,
            new_dest_dir: String::new(),
            new_is_move: initial_is_move,
            enable_atomic,
            speed_limit_kbps: speed_limit,
            status_banner: None,
        }
    }

    fn schedule_refresh_active_jobs(&self, cx: &mut Context<Self>) {
        let db = Arc::clone(&self.db);
        cx.spawn(async move |this, cx| {
            let jobs = cx
                .background_executor()
                .spawn(async move { db.get_active_job_summaries() })
                .await;
            if let Ok(jobs) = jobs
                && let Some(this) = this.upgrade()
            {
                this.update(cx, |this, cx| {
                    this.active_jobs = jobs;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn schedule_refresh_history(&self, cx: &mut Context<Self>) {
        let db = Arc::clone(&self.db);
        cx.spawn(async move |this, cx| {
            let jobs = cx
                .background_executor()
                .spawn(async move { db.get_history_summaries(50, 0) })
                .await;
            if let Ok(jobs) = jobs
                && let Some(this) = this.upgrade()
            {
                this.update(cx, |this, cx| {
                    this.history_jobs = jobs;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn handle_transfer_event(&mut self, event: TransferEvent, cx: &mut Context<Self>) {
        match event {
            TransferEvent::Conflict(conflict) => {
                self.active_conflict = Some(conflict);
                self.active_tab = Tab::Transfers;
            }
            TransferEvent::JobProgress {
                job_id,
                bytes_done,
                speed_bps,
                ..
            } => {
                if let Ok(uuid) = Uuid::parse_str(&job_id)
                    && let Some(job) = self.active_jobs.iter_mut().find(|j| j.id == uuid)
                {
                    job.bytes_done = bytes_done;
                    job.speed_bps = speed_bps;
                }
            }
            TransferEvent::FileStatus {
                job_id,
                src_path,
                status,
            } => {
                if let Ok(uuid) = Uuid::parse_str(&job_id)
                    && let Some(job) = self.active_jobs.iter_mut().find(|j| j.id == uuid)
                {
                    if status == "Copying" {
                        job.current_file = Some(src_path);
                    } else if status == "Done" {
                        job.files_done = (job.files_done + 1).min(job.files_total);
                    }
                }
            }
            TransferEvent::StatusChanged { .. } => {
                self.schedule_refresh_active_jobs(cx);
                self.schedule_refresh_history(cx);
            }
            TransferEvent::ConfigureNew { src_paths, is_move } => {
                for path in src_paths {
                    if !self.new_src_paths.contains(&path) {
                        self.new_src_paths.push(path);
                    }
                }
                self.new_is_move = is_move;
                self.active_tab = Tab::NewTransfer;
                self.schedule_refresh_active_jobs(cx);
            }
            TransferEvent::Notification { title, body } => {
                self.status_banner = Some((format!("{}: {}", title, body), false));
            }
            _ => {}
        }
    }

    fn resolve_active_conflict(&mut self, resolution: ConflictResolution) {
        if let Some(conflict) = self.active_conflict.take() {
            self.conflict_manager
                .resolve(&conflict.conflict_id, resolution);
        }
    }

    fn start_new_transfer(&mut self, cx: &mut Context<Self>) {
        if self.new_src_paths.is_empty() {
            self.status_banner = Some((
                "Please add at least one source file or folder.".to_string(),
                true,
            ));
            return;
        }
        if self.new_dest_dir.trim().is_empty() {
            self.status_banner = Some(("Please choose a destination directory.".to_string(), true));
            return;
        }

        let q_mgr = Arc::clone(&self.queue_manager);
        let src_paths = self.new_src_paths.clone();
        let dest_dir = self.new_dest_dir.clone();
        let is_move = self.new_is_move;

        let (tx, rx) = async_channel::bounded(1);
        self.rt_handle.spawn(async move {
            let res = q_mgr
                .add_job(src_paths, dest_dir, is_move)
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
                            this.new_src_paths.clear();
                            this.active_tab = Tab::Transfers;
                            this.status_banner =
                                Some(("Transfer queued successfully.".to_string(), false));
                            this.schedule_refresh_active_jobs(cx);
                        }
                        Err(err) => {
                            this.status_banner =
                                Some((format!("Failed to queue transfer: {}", err), true));
                        }
                    }
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .items_center()
            .justify_between()
            .px_6()
            .py_3()
            .border_b_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .text_xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("CopyTej"),
                    )
                    .child(Badge::new().child("v0.6.0 Pure Rust"))
                    .child(Badge::new().child("DirectX12 Engine")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size_2().rounded_full().bg(theme.primary))
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Explorer Interceptor: Ctrl+Shift+V"),
                    ),
            )
    }

    fn render_tabs(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let active_count = self.active_jobs.len();

        let tab_btn =
            |id: &'static str, tab: Tab, label: &str, count: Option<usize>, cx: &Context<Self>| {
                let is_active = self.active_tab == tab;
                let label_str = if let Some(c) = count {
                    if c > 0 {
                        format!("{} ({})", label, c)
                    } else {
                        label.to_string()
                    }
                } else {
                    label.to_string()
                };

                let btn = Button::new(id).label(label_str).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.active_tab = tab;
                        if tab == Tab::History {
                            this.schedule_refresh_history(cx);
                        } else if tab == Tab::Transfers {
                            this.schedule_refresh_active_jobs(cx);
                        }
                        cx.notify();
                    },
                ));

                if is_active {
                    btn.primary()
                } else {
                    btn.outline()
                }
            };

        div()
            .flex()
            .items_center()
            .gap_2()
            .px_6()
            .py_2()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .child(tab_btn(
                "tab-transfers",
                Tab::Transfers,
                "Active Transfers",
                Some(active_count),
                cx,
            ))
            .child(tab_btn(
                "tab-new",
                Tab::NewTransfer,
                "New Transfer",
                None,
                cx,
            ))
            .child(tab_btn("tab-history", Tab::History, "History", None, cx))
            .child(tab_btn(
                "tab-settings",
                Tab::Settings,
                "Settings & Explorer",
                None,
                cx,
            ))
    }

    fn render_transfers_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        if let Some(ref conflict) = self.active_conflict {
            return self.render_conflict_dialog(conflict, cx).into_any_element();
        }

        if self.active_jobs.is_empty() {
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
                        .child("No Active Transfers"),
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
                        .label("Start New Transfer")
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

        let total_bytes = job.bytes_total;
        let done_bytes = job.bytes_done;
        let percent = if total_bytes > 0 {
            (done_bytes as f64 / total_bytes as f64 * 100.0).clamp(0.0, 100.0) as u32
        } else {
            0
        };

        let speed_str = format!("{}/s", ByteSize(job.speed_bps));
        let done_str = ByteSize(done_bytes).to_string();
        let total_str = ByteSize(total_bytes).to_string();

        let files_done = job.files_done;
        let files_total = job.files_total;

        let current_file = job.current_file.clone().unwrap_or_else(|| {
            if done_bytes == total_bytes && total_bytes > 0 {
                "Finalizing verification...".to_string()
            } else {
                "Preparing transfer engine...".to_string()
            }
        });

        // ETA calculation
        let eta_str = if is_running && job.speed_bps > 0 && done_bytes < total_bytes {
            let rem_bytes = total_bytes.saturating_sub(done_bytes);
            let rem_secs = rem_bytes / job.speed_bps;
            let mins = rem_secs / 60;
            let secs = rem_secs % 60;
            format!("ETA {:02}:{:02}", mins, secs)
        } else if is_paused {
            "Paused".to_string()
        } else {
            "--:--".to_string()
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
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
                            .child(Badge::new().child(format!("{:?}", job.status))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new(format!("pause-{}", job_id))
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
                                Button::new(format!("cancel-{}", job_id))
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
            // Progress Bar
            .child(
                div()
                    .w_full()
                    .h_3()
                    .rounded_full()
                    .bg(theme.secondary)
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(relative(percent as f32 / 100.0))
                            .rounded_full()
                            .bg(theme.primary),
                    ),
            )
            // Metrics row
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(format!("{} / {} ({}%)", done_str, total_str, percent))
                    .child(format!("Speed: {}", speed_str))
                    .child(format!("Files: {} / {}", files_done, files_total))
                    .child(eta_str),
            )
            // Current File
            .child(
                div()
                    .text_xs()
                    .font_family("Consolas, monospace")
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(format!("Current: {}", current_file)),
            )
    }

    fn render_conflict_dialog(
        &self,
        conflict: &ConflictInfo,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .size_full()
            .p_8()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .p_6()
                    .w_full()
                    .max_w(px(580.0))
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("File Conflict Detected"),
                    )
                    .child(div().text_sm().text_color(theme.muted_foreground).child(
                        "The destination file already exists. Choose how CopyTej should proceed:",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .rounded_md()
                            .bg(theme.background)
                            .text_xs()
                            .font_family("Consolas, monospace")
                            .child(format!("File: {}", conflict.file_path))
                            .child(format!("Source Size: {}", ByteSize(conflict.src_size)))
                            .child(format!(
                                "Destination Size: {}",
                                ByteSize(conflict.dest_size)
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .pt_2()
                            .child(
                                Button::new("res-overwrite")
                                    .primary()
                                    .label("Overwrite")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictResolution::Overwrite);
                                        cx.notify();
                                    })),
                            )
                            .child(Button::new("res-skip").outline().label("Skip").on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.resolve_active_conflict(ConflictResolution::Skip);
                                    cx.notify();
                                }),
                            ))
                            .child(
                                Button::new("res-rename")
                                    .outline()
                                    .label("Auto Rename")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictResolution::Rename);
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("res-overwrite-all")
                                    .outline()
                                    .label("Overwrite All")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(
                                            ConflictResolution::OverwriteAll,
                                        );
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("res-skip-all")
                                    .outline()
                                    .label("Skip All")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.resolve_active_conflict(ConflictResolution::SkipAll);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn render_new_transfer_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .gap_5()
            .p_6()
            .size_full()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .child("New Transfer Job"),
            )
            // Sources Section
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.foreground)
                                    .child(format!("Source Items ({})", self.new_src_paths.len())),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        Button::new("add-files-btn")
                                            .outline()
                                            .label("Add Files...")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let files = cx
                                                        .background_executor()
                                                        .spawn(async move { commands::select_files() })
                                                        .await;
                                                    if let Some(files) = files
                                                        && let Some(this) = this.upgrade()
                                                    {
                                                        this.update(cx, |this, cx| {
                                                            this.new_src_paths.extend(files);
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("add-folder-btn")
                                            .outline()
                                            .label("Add Folder...")
                                            .on_click(cx.listener(|_, _, _, cx| {
                                                cx.spawn(async move |this, cx| {
                                                    let dir = cx
                                                        .background_executor()
                                                        .spawn(async move { commands::select_directory() })
                                                        .await;
                                                    if let Some(dir) = dir
                                                        && let Some(this) = this.upgrade()
                                                    {
                                                        this.update(cx, |this, cx| {
                                                            this.new_src_paths.push(dir);
                                                            cx.notify();
                                                        });
                                                    }
                                                })
                                                .detach();
                                            })),
                                    )
                                    .child(
                                        Button::new("clear-src-btn")
                                            .outline()
                                            .label("Clear")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.new_src_paths.clear();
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
                            .h(px(144.0))
                            .overflow_y_scrollbar()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .bg(theme.secondary)
                            .children(if self.new_src_paths.is_empty() {
                                vec![div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child("No sources selected. Use buttons above to select files or folders.")
                                    .into_any_element()]
                            } else {
                                self.new_src_paths
                                    .iter()
                                    .map(|p| {
                                        div()
                                            .text_xs()
                                            .font_family("Consolas, monospace")
                                            .text_color(theme.foreground)
                                            .truncate()
                                            .child(p.clone())
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ),
            )
            // Destination Section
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
                            .child("Destination Directory"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .flex_1()
                                    .p_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(theme.border)
                                    .bg(theme.secondary)
                                    .text_xs()
                                    .font_family("Consolas, monospace")
                                    .truncate()
                                    .child(if self.new_dest_dir.is_empty() {
                                        "(Click 'Browse Destination' to select folder)".to_string()
                                    } else {
                                        self.new_dest_dir.clone()
                                    }),
                            )
                            .child(
                                Button::new("browse-dest-btn")
                                    .outline()
                                    .label("Browse Destination...")
                                    .on_click(cx.listener(|_, _, _, cx| {
                                        cx.spawn(async move |this, cx| {
                                            let dir = cx
                                                .background_executor()
                                                .spawn(async move { commands::select_directory() })
                                                .await;
                                            if let Some(dir) = dir
                                                && let Some(this) = this.upgrade()
                                            {
                                                this.update(cx, |this, cx| {
                                                    this.new_dest_dir = dir;
                                                    cx.notify();
                                                });
                                            }
                                        })
                                        .detach();
                                    })),
                            ),
                    ),
            )
            // Transfer Options
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_6()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("mode-copy")
                                    .outline()
                                    .label(if !self.new_is_move { "✓ Copy Mode" } else { "Copy Mode" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_is_move = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("mode-move")
                                    .outline()
                                    .label(if self.new_is_move { "✓ Move Mode" } else { "Move Mode" })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_is_move = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("toggle-atomic")
                                    .outline()
                                    .label(if self.enable_atomic {
                                        "✓ Atomic Staging (.copytej.part)"
                                    } else {
                                        "Atomic Staging (Off)"
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.enable_atomic = !this.enable_atomic;
                                        let val = if this.enable_atomic { "true" } else { "false" };
                                        let _ = commands::set_setting(
                                            &this.engine,
                                            &this.db,
                                            "enable_atomic",
                                            val,
                                        );
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Action button
            .child(
                div()
                    .pt_2()
                    .child(
                        Button::new("start-transfer-btn")
                            .primary()
                            .label("Start Transfer")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.start_new_transfer(cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    fn render_history_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .gap_4()
            .p_6()
            .size_full()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_lg()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child(format!("Transfer History ({})", self.history_jobs.len())),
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
                                    .outline()
                                    .label("Clear History")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let _ = commands::clear_history(&this.db);
                                        this.schedule_refresh_history(cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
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
                    }),
            )
    }

    fn render_history_item(&self, job: &TransferJobSummary, cx: &Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let job_id = job.id;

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

        div()
            .flex()
            .items_center()
            .justify_between()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_sm()
                                    .text_color(theme.foreground)
                                    .child(format!("Job {}", &job.id.to_string()[..8])),
                            )
                            .child(Badge::new().child(if job.is_move { "Move" } else { "Copy" }))
                            .child(Badge::new().child(format!("{:?}", job.status))),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{} • {} files • {}",
                                date_str, files_count, total_size_str
                            )),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        Button::new(format!("csv-{}", job_id))
                            .outline()
                            .label("Export CSV")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let db = Arc::clone(&this.db);
                                cx.spawn(async move |this, cx| {
                                    let res = cx
                                        .background_executor()
                                        .spawn(async move {
                                            match commands::get_job_details(&db, job_id) {
                                                Ok(Some(full_job)) => {
                                                    commands::export_job_report(&full_job, "csv")
                                                }
                                                Ok(None) => Err("Job not found".to_string()),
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
                            })),
                    )
                    .child(
                        Button::new(format!("del-{}", job_id))
                            .outline()
                            .label("Delete")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let _ = commands::delete_job(&this.db, job_id);
                                this.schedule_refresh_history(cx);
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element()
    }

    fn render_settings_view(&self, cx: &Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .gap_6()
            .p_6()
            .size_full()
            .overflow_y_scrollbar()
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.foreground)
                    .child("Settings & Integrations"),
            )
            // Windows Explorer Interceptor Card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme.foreground)
                                    .child("Windows Explorer Interceptor (Ctrl+Shift+V)"),
                            )
                            .child({
                                #[cfg(windows)]
                                let active = crate::interceptor::is_interceptor_running();
                                #[cfg(not(windows))]
                                let active = false;
                                Badge::new().child(if active { "Active" } else { "Inactive" })
                            }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Copy files normally with Ctrl+C in Windows Explorer or Desktop, then press Ctrl+Shift+V. CopyTej instantly queries the active Explorer folder and transfers the files with maximum hardware speed, atomic staging, and full metadata preservation."),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .pt_2()
                            .child(
                                Button::new("reg-ctx-menu")
                                    .outline()
                                    .label("Register Explorer Context Menu")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        match commands::register_explorer_context_menu() {
                                            Ok(_) => this.status_banner = Some(("Explorer context menu registered successfully.".to_string(), false)),
                                            Err(e) => this.status_banner = Some((e, true)),
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("unreg-ctx-menu")
                                    .outline()
                                    .label("Unregister Explorer Context Menu")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        match commands::unregister_explorer_context_menu() {
                                            Ok(_) => this.status_banner = Some(("Explorer context menu unregistered.".to_string(), false)),
                                            Err(e) => this.status_banner = Some((e, true)),
                                        }
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Speed Limit Card
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child(format!(
                                "Speed Limit: {}",
                                if self.speed_limit_kbps == 0 {
                                    "Unlimited".to_string()
                                } else {
                                    format!("{}/s", ByteSize(self.speed_limit_kbps * 1024))
                                }
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                Button::new("speed-unlimited")
                                    .outline()
                                    .label("Unlimited")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 0;
                                        let _ = commands::set_setting(&this.engine, &this.db, "speed_limit_kbps", "0");
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-10m")
                                    .outline()
                                    .label("10 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 10_240;
                                        let _ = commands::set_setting(&this.engine, &this.db, "speed_limit_kbps", "10240");
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-50m")
                                    .outline()
                                    .label("50 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 51_200;
                                        let _ = commands::set_setting(&this.engine, &this.db, "speed_limit_kbps", "51200");
                                        cx.notify();
                                    })),
                            )
                            .child(
                                Button::new("speed-100m")
                                    .outline()
                                    .label("100 MB/s")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.speed_limit_kbps = 102_400;
                                        let _ = commands::set_setting(&this.engine, &this.db, "speed_limit_kbps", "102400");
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
            // Engine Architecture Details
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .p_4()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.border)
                    .bg(theme.secondary)
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(theme.foreground)
                            .child("CopyTej Pure Rust Engine Specifications"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• UI: GPUI Kit 0.12.0 with DirectX 12 hardware acceleration (gpui-fast)"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• I/O: Async double-buffered chunked pipeline with adaptive 64KB–4MB buffer pooling"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Verification: Streaming xxHash3 (64-bit) & Blake3 multi-threaded SIMD hashes"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("• Reliability: Atomic staging (.copytej.part) + MoveFileExW flush"),
                    ),
            )
    }

    fn render_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let (msg, is_error) = self.status_banner.as_ref()?;
        let theme = cx.theme();
        let bg = if *is_error {
            theme.danger
        } else {
            theme.primary
        };
        let text = if *is_error {
            theme.danger_foreground
        } else {
            theme.primary_foreground
        };

        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px_6()
                .py_2()
                .bg(bg)
                .text_color(text)
                .text_xs()
                .child(msg.clone())
                .child(
                    Button::new("dismiss-banner")
                        .compact()
                        .label("✕")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.status_banner = None;
                            cx.notify();
                        })),
                ),
        )
    }
}

impl Render for CopyTejApp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .child(self.render_header(cx))
            .child(self.render_tabs(cx))
            .when_some(self.render_banner(cx), |this, banner| this.child(banner))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .child(match self.active_tab {
                        Tab::Transfers => self.render_transfers_view(cx).into_any_element(),
                        Tab::NewTransfer => self.render_new_transfer_view(cx).into_any_element(),
                        Tab::History => self.render_history_view(cx).into_any_element(),
                        Tab::Settings => self.render_settings_view(cx).into_any_element(),
                    }),
            )
    }
}
