mod conflict_dialog;
mod history;
mod new_transfer;
mod settings;
mod themes;
mod transfers;

pub use themes::ThemePreference;

use crate::commands;
use crate::engine::conflict::{ConflictInfo, ConflictManager, ConflictResolution};
use crate::engine::queue::{QueueManager, TransferEvent};
use crate::engine::{JobStatus, TransferEngine, TransferJob};
use crate::store::db::{DbManager, TransferJobSummary};
use gpui_kit::component::ActiveTheme;
use gpui_kit::component::alert::Alert;
use gpui_kit::component::badge::Badge;
use gpui_kit::component::tab::{Tab as TabItem, TabBar};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::sync::Arc;
use uuid::Uuid;

actions!(
    copytej,
    [
        SelectTabTransfers,
        SelectTabNew,
        SelectTabHistory,
        SelectTabSettings,
        MoveSelectionUp,
        MoveSelectionDown,
        MoveSelectionFirst,
        MoveSelectionLast,
        TogglePauseSelected,
        DeleteSelected,
        DismissOverlay,
    ]
);

pub fn register_keybindings(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-1", SelectTabTransfers, Some("CopyTej")),
        KeyBinding::new("ctrl-2", SelectTabNew, Some("CopyTej")),
        KeyBinding::new("ctrl-n", SelectTabNew, Some("CopyTej")),
        KeyBinding::new("ctrl-3", SelectTabHistory, Some("CopyTej")),
        KeyBinding::new("ctrl-4", SelectTabSettings, Some("CopyTej")),
        KeyBinding::new("up", MoveSelectionUp, Some("CopyTej")),
        KeyBinding::new("down", MoveSelectionDown, Some("CopyTej")),
        KeyBinding::new("home", MoveSelectionFirst, Some("CopyTej")),
        KeyBinding::new("end", MoveSelectionLast, Some("CopyTej")),
        KeyBinding::new("space", TogglePauseSelected, Some("CopyTej")),
        KeyBinding::new("delete", DeleteSelected, Some("CopyTej")),
        KeyBinding::new("escape", DismissOverlay, Some("CopyTej")),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Transfers,
    NewTransfer,
    History,
    Settings,
}

pub struct CopyTejApp {
    pub(super) db: Arc<DbManager>,
    pub(super) engine: Arc<TransferEngine>,
    pub(super) queue_manager: Arc<QueueManager>,
    pub(super) conflict_manager: Arc<ConflictManager>,
    pub(super) rt_handle: tokio::runtime::Handle,
    pub(super) focus_handle: FocusHandle,
    pub(super) active_tab: Tab,
    pub(super) theme_preference: ThemePreference,
    pub(super) active_jobs: Vec<TransferJobSummary>,
    pub(super) selected_active_job_id: Option<Uuid>,
    pub(super) history_jobs: Vec<TransferJobSummary>,
    pub(super) selected_history_job_id: Option<Uuid>,
    pub(super) selected_history_detail: Option<TransferJob>,
    pub(super) selected_history_loading: bool,
    pub(super) active_conflict: Option<ConflictInfo>,
    pub(super) conflict_dialog_pending: bool,
    pub(super) conflict_dialog_open: bool,
    pub(super) new_src_paths: Vec<String>,
    pub(super) new_dest_dir: String,
    pub(super) new_is_move: bool,
    pub(super) enable_atomic: bool,
    pub(super) intercept_ctrl_v: bool,
    pub(super) speed_limit_kbps: u64,
    pub(super) status_banner: Option<(String, bool)>,
    pub(super) update_status: String,
    pub(super) update_checking: bool,
    pub(super) update_downloading: bool,
    pub(super) available_update: Option<velopack::UpdateInfo>,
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
        window: &mut Window,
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
        let intercept_ctrl_v = db
            .get_setting("intercept_ctrl_v")
            .unwrap_or_default()
            .map(|v| v == "true")
            .unwrap_or(false);
        let theme_str = db.get_setting("theme_mode").unwrap_or_default();
        let theme_preference = ThemePreference::from_setting(theme_str.as_deref());

        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);

        Self::apply_theme(theme_preference, window, cx);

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

        // Spawn GPUI background event consumer with batch draining so bursts never starve clicks.
        cx.spawn(async move |this, cx| {
            while let Ok(first) = event_rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = event_rx.try_recv() {
                    batch.push(more);
                    if batch.len() >= 256 {
                        break;
                    }
                }
                if let Some(this) = this.upgrade() {
                    this.update(cx, |this, cx| {
                        let mut dirty = false;
                        for event in batch {
                            if this.handle_transfer_event(event, cx) {
                                dirty = true;
                            }
                        }
                        if dirty {
                            cx.notify();
                        }
                    });
                } else {
                    break;
                }
            }
        })
        .detach();

        let selected_active_job_id = active_jobs.first().map(|j| j.id);

        Self {
            db,
            engine,
            queue_manager,
            conflict_manager,
            rt_handle,
            focus_handle,
            active_tab: if !initial_sources.is_empty() {
                Tab::NewTransfer
            } else if !active_jobs.is_empty() {
                Tab::Transfers
            } else {
                Tab::NewTransfer
            },
            theme_preference,
            active_jobs,
            selected_active_job_id,
            history_jobs,
            selected_history_job_id: None,
            selected_history_detail: None,
            selected_history_loading: false,
            active_conflict: None,
            conflict_dialog_pending: false,
            conflict_dialog_open: false,
            new_src_paths: initial_sources,
            new_dest_dir: String::new(),
            new_is_move: initial_is_move,
            enable_atomic,
            intercept_ctrl_v,
            speed_limit_kbps: speed_limit,
            status_banner: None,
            update_status: format!("Current version: v{}", env!("CARGO_PKG_VERSION")),
            update_checking: false,
            update_downloading: false,
            available_update: None,
        }
    }

    fn apply_theme(pref: ThemePreference, window: &mut Window, cx: &mut App) {
        pref.apply(window, cx);
    }

    pub(super) fn save_setting_bg(
        &self,
        key: &'static str,
        value: impl Into<String>,
        cx: &Context<Self>,
    ) {
        let engine = Arc::clone(&self.engine);
        let db = Arc::clone(&self.db);
        let val = value.into();
        if key == "speed_limit_kbps" {
            let parsed = val.parse::<u64>().unwrap_or(0);
            engine
                .global_speed_limit_kbps
                .store(parsed, std::sync::atomic::Ordering::SeqCst);
        }
        cx.background_executor()
            .spawn(async move {
                if let Err(e) = commands::set_setting(&engine, &db, key, &val) {
                    tracing::warn!("Failed to persist setting '{}': {}", key, e);
                }
            })
            .detach();
    }

    pub(super) fn set_theme_preference(
        &mut self,
        pref: ThemePreference,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.theme_preference = pref;
        self.save_setting_bg("theme_mode", pref.as_setting(), cx);
        Self::apply_theme(pref, window, cx);
        cx.notify();
    }

    pub(super) fn schedule_refresh_active_jobs(&self, cx: &mut Context<Self>) {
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
                    let keep = this
                        .selected_active_job_id
                        .filter(|id| jobs.iter().any(|j| j.id == *id));
                    this.selected_active_job_id = keep.or_else(|| jobs.first().map(|j| j.id));
                    this.active_jobs = jobs;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn schedule_refresh_history(&self, cx: &mut Context<Self>) {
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
                    if let Some(sel) = this.selected_history_job_id
                        && !jobs.iter().any(|j| j.id == sel)
                    {
                        this.selected_history_job_id = None;
                        this.selected_history_detail = None;
                    }
                    this.history_jobs = jobs;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn handle_transfer_event(&mut self, event: TransferEvent, cx: &mut Context<Self>) -> bool {
        match event {
            TransferEvent::Conflict(conflict) => {
                self.active_conflict = Some(conflict);
                self.conflict_dialog_pending = true;
                self.active_tab = Tab::Transfers;
                true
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
                    return true;
                }
                false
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
                        return true;
                    } else if status == "Done" {
                        job.files_done = (job.files_done + 1).min(job.files_total);
                        return true;
                    }
                }
                false
            }
            TransferEvent::StatusChanged { .. } => {
                self.schedule_refresh_active_jobs(cx);
                self.schedule_refresh_history(cx);
                true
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
                true
            }
            TransferEvent::Notification { title, body } => {
                self.status_banner = Some((format!("{}: {}", title, body), false));
                true
            }
            _ => false,
        }
    }

    pub(super) fn status_badge_color(&self, status: &JobStatus, cx: &Context<Self>) -> Hsla {
        let theme = cx.theme();
        match status {
            JobStatus::Running => theme.primary,
            JobStatus::Done => theme.success,
            JobStatus::Error(_) => theme.danger,
            JobStatus::Paused => theme.warning,
            JobStatus::Queued | JobStatus::Canceled => theme.muted_foreground,
        }
    }

    pub(super) fn job_element_key(id: Uuid) -> u64 {
        let (hi, lo) = id.as_u64_pair();
        hi ^ lo
    }

    pub(super) fn resolve_active_conflict(&mut self, resolution: ConflictResolution) {
        if let Some(conflict) = self.active_conflict.take() {
            self.conflict_manager
                .resolve(&conflict.conflict_id, resolution);
        }
    }

    pub(super) fn start_new_transfer(&mut self, cx: &mut Context<Self>) {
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
                            this.status_banner = Some(("Transfer queued.".to_string(), false));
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

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        match self.active_tab {
            Tab::Transfers => {
                if self.active_jobs.is_empty() {
                    return;
                }
                let len = self.active_jobs.len() as isize;
                let cur = self
                    .selected_active_job_id
                    .and_then(|id| self.active_jobs.iter().position(|j| j.id == id))
                    .map(|i| i as isize)
                    .unwrap_or(0);
                let next = (cur + delta).clamp(0, len - 1) as usize;
                self.selected_active_job_id = Some(self.active_jobs[next].id);
                cx.notify();
            }
            Tab::History => {
                if self.history_jobs.is_empty() {
                    return;
                }
                let len = self.history_jobs.len() as isize;
                let cur = self
                    .selected_history_job_id
                    .and_then(|id| self.history_jobs.iter().position(|j| j.id == id))
                    .map(|i| i as isize)
                    .unwrap_or(0);
                let next = (cur + delta).clamp(0, len - 1) as usize;
                let id = self.history_jobs[next].id;
                self.select_history_job(id, cx);
                cx.notify();
            }
            _ => {}
        }
    }

    fn select_edge(&mut self, last: bool, cx: &mut Context<Self>) {
        match self.active_tab {
            Tab::Transfers => {
                let job = if last {
                    self.active_jobs.last()
                } else {
                    self.active_jobs.first()
                };
                if let Some(j) = job {
                    self.selected_active_job_id = Some(j.id);
                    cx.notify();
                }
            }
            Tab::History => {
                let job = if last {
                    self.history_jobs.last()
                } else {
                    self.history_jobs.first()
                };
                if let Some(j) = job {
                    let id = j.id;
                    self.select_history_job(id, cx);
                    cx.notify();
                }
            }
            _ => {}
        }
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
                    .child(Badge::new().child(concat!("v", env!("CARGO_PKG_VERSION")))),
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
        let transfers_label = if active_count > 0 {
            format!("Active transfers ({})", active_count)
        } else {
            "Active transfers".to_string()
        };
        let selected_ix = match self.active_tab {
            Tab::Transfers => 0,
            Tab::NewTransfer => 1,
            Tab::History => 2,
            Tab::Settings => 3,
        };

        div()
            .px_6()
            .bg(theme.background)
            .border_b_1()
            .border_color(theme.border)
            .child(
                TabBar::new("main-tabs")
                    .underline()
                    .selected_index(selected_ix)
                    .on_click(cx.listener(|this, ix: &usize, _, cx| {
                        this.active_tab = match *ix {
                            0 => {
                                this.schedule_refresh_active_jobs(cx);
                                Tab::Transfers
                            }
                            1 => Tab::NewTransfer,
                            2 => {
                                this.schedule_refresh_history(cx);
                                Tab::History
                            }
                            _ => Tab::Settings,
                        };
                        cx.notify();
                    }))
                    .child(TabItem::new().label(transfers_label))
                    .child(TabItem::new().label("New transfer"))
                    .child(TabItem::new().label("History"))
                    .child(TabItem::new().label("Settings")),
            )
    }

    fn render_banner(&self, cx: &Context<Self>) -> Option<impl IntoElement> {
        let (msg, is_error) = self.status_banner.as_ref()?;
        let alert = if *is_error {
            Alert::error("status-banner", msg.clone())
        } else {
            Alert::info("status-banner", msg.clone())
        };

        Some(alert.banner().on_close(cx.listener(|this, _, _, cx| {
            this.status_banner = None;
            cx.notify();
        })))
    }
}

impl Render for CopyTejApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.conflict_dialog_pending && self.active_conflict.is_some() {
            self.conflict_dialog_pending = false;
            let entity = cx.entity().downgrade();
            window.defer(cx, move |window, cx| {
                if let Some(app) = entity.upgrade() {
                    app.update(cx, |this, cx| {
                        this.open_conflict_dialog(window, cx);
                    });
                }
            });
        }

        let theme = cx.theme();

        div()
            .key_context("CopyTej")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(|this, _: &SelectTabTransfers, _, cx| {
                this.active_tab = Tab::Transfers;
                this.schedule_refresh_active_jobs(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectTabNew, _, cx| {
                this.active_tab = Tab::NewTransfer;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectTabHistory, _, cx| {
                this.active_tab = Tab::History;
                this.schedule_refresh_history(cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SelectTabSettings, _, cx| {
                this.active_tab = Tab::Settings;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionUp, _, cx| {
                this.move_selection(-1, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionDown, _, cx| {
                this.move_selection(1, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionFirst, _, cx| {
                this.select_edge(false, cx);
            }))
            .on_action(cx.listener(|this, _: &MoveSelectionLast, _, cx| {
                this.select_edge(true, cx);
            }))
            .on_action(cx.listener(|this, _: &TogglePauseSelected, _, cx| {
                if this.active_tab == Tab::Transfers
                    && let Some(job_id) = this.selected_active_job_id
                    && let Some(job) = this.active_jobs.iter().find(|j| j.id == job_id)
                {
                    if job.status == JobStatus::Paused {
                        this.queue_manager.resume_job(job_id);
                    } else {
                        this.queue_manager.pause_job(job_id);
                    }
                    this.schedule_refresh_active_jobs(cx);
                    cx.notify();
                }
            }))
            .on_action(
                cx.listener(|this, _: &DeleteSelected, _, cx| match this.active_tab {
                    Tab::Transfers => {
                        if let Some(job_id) = this.selected_active_job_id {
                            this.queue_manager.cancel_job(job_id);
                            this.schedule_refresh_active_jobs(cx);
                            cx.notify();
                        }
                    }
                    Tab::History => {
                        if let Some(job_id) = this.selected_history_job_id {
                            this.selected_history_job_id = None;
                            this.selected_history_detail = None;
                            let db = Arc::clone(&this.db);
                            cx.spawn(async move |this, cx| {
                                let _ = cx
                                    .background_executor()
                                    .spawn(async move { commands::delete_job(&db, job_id) })
                                    .await;
                                if let Some(this) = this.upgrade() {
                                    this.update(cx, |this, cx| {
                                        this.schedule_refresh_history(cx);
                                    });
                                }
                            })
                            .detach();
                            cx.notify();
                        }
                    }
                    _ => {}
                }),
            )
            .on_action(cx.listener(|this, _: &DismissOverlay, _, cx| {
                if this.status_banner.is_some() {
                    this.status_banner = None;
                    cx.notify();
                }
            }))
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
                    .min_h_0()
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
