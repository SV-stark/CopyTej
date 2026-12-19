use crate::engine::conflict::{ConflictManager, ConflictResolution};
use crate::engine::hasher::{HashAlgorithm, hash_file_async};
use crate::engine::{
    FileStatus, JobStatus, TransferEngine, TransferFile, TransferJob, copy_file_chunked,
};
use crate::errors::{CopyError, Result};
use crate::store::db::DbManager;
use ahash::AHashSet as HashSet;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, atomic::Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Notify, Semaphore, broadcast};
use uuid::Uuid;

const SMALL_FILE_THRESHOLD: u64 = 1024 * 1024;
const SMALL_FILE_CONCURRENCY: usize = 8;

#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;

/// Returns true if `path` is a symbolic link or Windows NTFS reparse point (e.g., junction).
pub(crate) fn is_symlink_or_reparse(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    false
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum TransferEvent {
    StatusChanged {
        job_id: String,
        status: String,
    },
    JobProgress {
        job_id: String,
        bytes_done: u64,
        speed_bps: u64,
    },
    FileProgress {
        job_id: String,
        src_path: String,
        bytes_done: u64,
    },
    FileStatus {
        job_id: String,
        src_path: String,
        status: String,
    },
    Conflict(crate::engine::conflict::ConflictInfo),
    ConfigureNew {
        src_paths: Vec<String>,
        is_move: bool,
    },
    Notification {
        title: String,
        body: String,
    },
}

pub struct QueueManager {
    pub db: Arc<DbManager>,
    pub engine: Arc<TransferEngine>,
    pub conflict_manager: Arc<ConflictManager>,
    pub event_tx: broadcast::Sender<TransferEvent>,
    pub running_jobs: Mutex<HashSet<Uuid>>,
    notify_run: Arc<Notify>,
    rt_handle: tokio::runtime::Handle,
}

impl QueueManager {
    pub fn new(
        db: Arc<DbManager>,
        engine: Arc<TransferEngine>,
        conflict_manager: Arc<ConflictManager>,
        rt_handle: tokio::runtime::Handle,
    ) -> Self {
        let (event_tx, _) = broadcast::channel(512);
        Self {
            db,
            engine,
            conflict_manager,
            event_tx,
            running_jobs: Mutex::new(HashSet::default()),
            notify_run: Arc::new(Notify::new()),
            rt_handle,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<TransferEvent> {
        self.event_tx.subscribe()
    }

    pub fn emit_event(&self, event: TransferEvent) {
        let _ = self.event_tx.send(event);
    }

    pub fn start_worker(self: Arc<Self>) {
        let manager = Arc::clone(&self);
        self.rt_handle.spawn(async move {
            tracing::info!("QueueManager background worker started.");
            loop {
                // Wait until notified or search for a queued job
                let queued_jobs = match manager.db.get_active_jobs() {
                    Ok(jobs) => jobs,
                    Err(e) => {
                        tracing::error!("Failed to fetch active jobs from DB: {}", e);
                        Vec::new()
                    }
                };

                let running = manager
                    .running_jobs
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .clone();
                // Sequential queue processing: wait for current running transfer to finish
                if !running.is_empty() {
                    manager.notify_run.notified().await;
                    continue;
                }

                let next_job = queued_jobs
                    .into_iter()
                    .find(|j| j.status == JobStatus::Queued && !running.contains(&j.id));

                if let Some(mut job) = next_job {
                    tracing::info!(
                        "Picked up queued job: {} ({} files)",
                        job.id,
                        job.files.len()
                    );
                    manager
                        .running_jobs
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .insert(job.id);

                    // Clean up/init flags for this job
                    manager
                        .engine
                        .get_or_create_pause_flag(job.id)
                        .store(false, Ordering::SeqCst);
                    manager
                        .engine
                        .get_or_create_cancel_flag(job.id)
                        .store(false, Ordering::SeqCst);

                    let manager_clone = Arc::clone(&manager);
                    manager.rt_handle.spawn(async move {
                        let _ =
                            manager_clone
                                .db
                                .update_job_status(job.id, JobStatus::Running, None);
                        manager_clone.emit_event(TransferEvent::StatusChanged {
                            job_id: job.id.to_string(),
                            status: "Running".to_string(),
                        });

                        let job_res = manager_clone.run_job(&mut job).await;
                        let now = chrono::Utc::now().timestamp();

                        let (final_status, finished_at) = match job_res {
                            Ok(_) => {
                                tracing::info!("Job {} completed successfully.", job.id);
                                (JobStatus::Done, Some(now))
                            }
                            Err(CopyError::Paused) => {
                                tracing::info!("Job {} paused.", job.id);
                                (JobStatus::Paused, None)
                            }
                            Err(CopyError::Cancelled) => {
                                tracing::info!("Job {} cancelled.", job.id);
                                (JobStatus::Canceled, Some(now))
                            }
                            Err(e) => {
                                let err_str = e.to_string();
                                tracing::error!("Job {} finished with error: {}", job.id, err_str);
                                (JobStatus::Error(err_str), Some(now))
                            }
                        };

                        let _ = manager_clone.db.update_job_status(
                            job.id,
                            final_status.clone(),
                            finished_at,
                        );
                        manager_clone.emit_event(TransferEvent::StatusChanged {
                            job_id: job.id.to_string(),
                            status: format!("{:?}", final_status),
                        });

                        if let JobStatus::Done = final_status
                            && let Ok(Some(loaded_job)) = manager_clone.db.get_job(job.id)
                        {
                            let verb = if loaded_job.is_move {
                                "moved"
                            } else {
                                "copied"
                            };
                            manager_clone.emit_event(TransferEvent::Notification {
                                title: "Transfer Completed".to_string(),
                                body: format!(
                                    "Successfully {} {} items to {}",
                                    verb,
                                    loaded_job.files.len(),
                                    loaded_job.dest_dir
                                ),
                            });
                        }

                        manager_clone
                            .running_jobs
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&job.id);
                        manager_clone.engine.remove_job_flags(job.id);
                        manager_clone
                            .conflict_manager
                            .clear_job(&job.id.to_string());

                        // Wake up worker to check for more jobs
                        manager_clone.trigger_worker();
                    });
                } else {
                    manager.notify_run.notified().await;
                }
            }
        });
    }

    pub fn trigger_worker(&self) {
        self.notify_run.notify_one();
    }

    pub async fn add_job(
        &self,
        src_paths: Vec<String>,
        dest_dir: String,
        is_move: bool,
    ) -> Result<Uuid> {
        let job_id = Uuid::now_v7();
        let src_paths_clone = src_paths.clone();
        let dest_dir_clone = dest_dir.clone();

        // Perform directory scanning, file discovery, and disk space interrogation
        // on a dedicated blocking thread to avoid freezing Tokio runtime workers.
        let (files, bytes_total) =
            tokio::task::spawn_blocking(move || -> Result<(Vec<TransferFile>, u64)> {
                let mut files = Vec::new();
                let mut bytes_total = 0u64;

                for src_str in &src_paths_clone {
                    let src_path = Path::new(src_str);
                    if !src_path.exists() {
                        return Err(CopyError::NotFound(src_str.clone()));
                    }
                    if is_symlink_or_reparse(src_path) {
                        tracing::warn!("Skipping symlink or reparse point: {}", src_str);
                        continue;
                    }

                    if src_path.is_file() {
                        let metadata =
                            std::fs::metadata(src_path).map_err(|e| CopyError::IoWithPath {
                                path: src_str.clone(),
                                source: e,
                            })?;
                        let file_size = metadata.len();
                        let filename = src_path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "unnamed".to_string());
                        let dest_path = Path::new(&dest_dir_clone).join(filename);

                        files.push(TransferFile {
                            src: src_str.clone(),
                            dest: dest_path.to_string_lossy().to_string(),
                            bytes_total: file_size,
                            bytes_done: 0,
                            status: FileStatus::Queued,
                            hash_src: None,
                            hash_dest: None,
                            error: None,
                        });
                        bytes_total += file_size;
                    } else if src_path.is_dir() {
                        let dirname = src_path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "root".to_string());
                        let root_dest = Path::new(&dest_dir_clone).join(dirname);

                        for entry in jwalk::WalkDir::new(src_path).follow_links(false) {
                            let entry = entry.map_err(|e| CopyError::Jwalk(e.to_string()))?;
                            let path = entry.path();
                            if is_symlink_or_reparse(&path) {
                                tracing::warn!(
                                    "Skipping symlink or reparse point: {}",
                                    path.display()
                                );
                                continue;
                            }
                            let relative_path = path.strip_prefix(src_path).map_err(|e| {
                                CopyError::Custom(format!("Path prefix strip error: {}", e))
                            })?;
                            let dest_path = root_dest.join(relative_path);

                            if path.is_file() {
                                let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                                files.push(TransferFile {
                                    src: path.to_string_lossy().to_string(),
                                    dest: dest_path.to_string_lossy().to_string(),
                                    bytes_total: size,
                                    bytes_done: 0,
                                    status: FileStatus::Queued,
                                    hash_src: None,
                                    hash_dest: None,
                                    error: None,
                                });
                                bytes_total += size;
                            } else if path.is_dir() {
                                // Recreate directory as 0-byte transfer task
                                files.push(TransferFile {
                                    src: path.to_string_lossy().to_string(),
                                    dest: dest_path.to_string_lossy().to_string(),
                                    bytes_total: 0,
                                    bytes_done: 0,
                                    status: FileStatus::Queued,
                                    hash_src: None,
                                    hash_dest: None,
                                    error: None,
                                });
                            }
                        }
                    }
                }

                Ok((files, bytes_total))
            })
            .await
            .map_err(|e| CopyError::Custom(format!("Thread join error: {}", e)))??;

        // Pre-flight disk space interrogation
        if !files.is_empty() {
            let dest_parent = Path::new(&dest_dir);
            let mut check_dir = dest_parent.to_path_buf();
            while !check_dir.exists() {
                if let Some(parent) = check_dir.parent() {
                    check_dir = parent.to_path_buf();
                } else {
                    break;
                }
            }

            if let Ok(disks) = sysinfo::Disks::new_with_refreshed_list()
                .list()
                .iter()
                .try_fold(Vec::new(), |mut acc, d| {
                    acc.push((d.mount_point().to_path_buf(), d.available_space()));
                    Ok::<_, ()>(acc)
                })
            {
                let canonical_target =
                    dunce::canonicalize(&check_dir).unwrap_or_else(|_| check_dir.clone());
                let mut best_match: Option<(PathBuf, u64)> = None;

                for (mount_point, available_space) in disks {
                    let canonical_mount =
                        dunce::canonicalize(&mount_point).unwrap_or_else(|_| mount_point.clone());
                    if canonical_target.starts_with(&canonical_mount) {
                        if let Some((ref cur_mount, _)) = best_match {
                            if canonical_mount.as_os_str().len() > cur_mount.as_os_str().len() {
                                best_match = Some((canonical_mount, available_space));
                            }
                        } else {
                            best_match = Some((canonical_mount, available_space));
                        }
                    }
                }

                if let Some((_, available_space)) = best_match
                    && available_space < bytes_total
                {
                    return Err(CopyError::InsufficientSpace {
                        required: bytes_total,
                        available: available_space,
                    });
                }
            }
        }

        let job = TransferJob {
            id: job_id,
            src_paths,
            dest_dir,
            is_move,
            status: JobStatus::Queued,
            files,
            bytes_total,
            bytes_done: 0,
            speed_bps: 0,
            started_at: None,
            finished_at: None,
        };

        self.db.create_job(&job)?;
        self.trigger_worker();
        Ok(job_id)
    }

    pub fn pause_job(&self, job_id: Uuid) {
        self.engine.pause_job(job_id);
        self.conflict_manager
            .cancel_job_conflicts(&job_id.to_string());
        let _ = self.db.update_job_status(job_id, JobStatus::Paused, None);
        self.emit_event(TransferEvent::StatusChanged {
            job_id: job_id.to_string(),
            status: "Paused".to_string(),
        });
    }

    pub fn resume_job(&self, job_id: Uuid) {
        self.engine.resume_job(job_id);
        let _ = self.db.update_job_status(job_id, JobStatus::Queued, None);
        self.emit_event(TransferEvent::StatusChanged {
            job_id: job_id.to_string(),
            status: "Queued".to_string(),
        });
        self.trigger_worker();
    }

    pub fn cancel_job(&self, job_id: Uuid) {
        self.engine.cancel_job(job_id);
        self.conflict_manager
            .cancel_job_conflicts(&job_id.to_string());
        let _ = self.db.update_job_status(
            job_id,
            JobStatus::Canceled,
            Some(chrono::Utc::now().timestamp()),
        );
        self.emit_event(TransferEvent::StatusChanged {
            job_id: job_id.to_string(),
            status: "Canceled".to_string(),
        });
    }

    async fn run_job(&self, job: &mut TransferJob) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        self.db.mark_job_started(job.id, now)?;
        job.started_at = Some(now);

        let auto_verify = self
            .db
            .get_setting("auto_verify")
            .unwrap_or(Some("true".to_string()))
            .unwrap_or("true".to_string())
            == "true";

        let hash_algo_str = self
            .db
            .get_setting("hash_algorithm")
            .unwrap_or(Some("Blake3".to_string()))
            .unwrap_or("Blake3".to_string());
        let hash_algo = match hash_algo_str.as_str() {
            "XxHash3" => HashAlgorithm::XxHash3,
            "Crc32" => HashAlgorithm::Crc32,
            "Md5" => HashAlgorithm::Md5,
            "Sha256" => HashAlgorithm::Sha256,
            _ => HashAlgorithm::Blake3,
        };

        let enable_block_cloning = self
            .db
            .get_setting("enable_block_cloning")
            .unwrap_or(Some("true".to_string()))
            .unwrap_or("true".to_string())
            == "true";

        let enable_atomic = self
            .db
            .get_setting("enable_atomic")
            .unwrap_or(Some("true".to_string()))
            .unwrap_or("true".to_string())
            == "true";

        let speed_limit_kbps = self
            .db
            .get_setting("speed_limit_kbps")
            .unwrap_or(Some("0".to_string()))
            .unwrap_or("0".to_string())
            .parse::<u64>()
            .unwrap_or(0);
        self.engine
            .global_speed_limit_kbps
            .store(speed_limit_kbps, Ordering::SeqCst);

        let mut overall_bytes_done = job.bytes_done;
        let mut failed_files = 0usize;

        // Get fresh files list
        let db_job = self
            .db
            .get_job(job.id)?
            .ok_or_else(|| CopyError::Custom("Job not found in database".to_string()))?;

        // Hybrid fast path: copy non-conflicting small copy files in parallel
        let mut handled_small_files: HashSet<String> = HashSet::new();
        if !job.is_move {
            let small_batch: Vec<TransferFile> = db_job
                .files
                .iter()
                .filter(|f| {
                    f.status == FileStatus::Queued
                        && f.bytes_total > 0
                        && f.bytes_total < SMALL_FILE_THRESHOLD
                        && f.bytes_done == 0
                        && Path::new(&f.src).is_file()
                        && !Path::new(&f.dest).exists()
                })
                .cloned()
                .collect();

            if small_batch.len() > 1 {
                for f in &small_batch {
                    handled_small_files.insert(f.src.clone());
                }
                let (batch_bytes, batch_failed, aborted) = self
                    .copy_small_files_batch(
                        job.id,
                        small_batch,
                        auto_verify,
                        hash_algo,
                        enable_block_cloning,
                        enable_atomic,
                        overall_bytes_done,
                    )
                    .await;
                overall_bytes_done += batch_bytes;
                failed_files += batch_failed;
                job.bytes_done = overall_bytes_done;
                let _ = self.db.update_job_progress(job.id, overall_bytes_done, 0);
                self.emit_event(TransferEvent::JobProgress {
                    job_id: job.id.to_string(),
                    bytes_done: overall_bytes_done,
                    speed_bps: 0,
                });
                if let Some(err) = aborted {
                    return Err(err);
                }
            }
        }

        for orig_file in &db_job.files {
            if handled_small_files.contains(&orig_file.src) {
                continue;
            }
            let mut file = orig_file.clone();

            if file.status == FileStatus::Done || file.status == FileStatus::Skipped {
                continue;
            }

            // Check cancellation or pause
            if self
                .engine
                .get_or_create_cancel_flag(job.id)
                .load(Ordering::SeqCst)
            {
                return Err(CopyError::Cancelled);
            }
            if self
                .engine
                .get_or_create_pause_flag(job.id)
                .load(Ordering::SeqCst)
            {
                return Err(CopyError::Paused);
            }

            let src_path = Path::new(&file.src);
            let mut dest_path = PathBuf::from(&file.dest);

            // Handle directory creation separately
            if src_path.is_dir() {
                match tokio::fs::create_dir_all(&dest_path).await {
                    Ok(_) => {
                        file.status = FileStatus::Done;
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Done,
                            None,
                            None,
                            None,
                        );
                        self.emit_event(TransferEvent::FileStatus {
                            job_id: job.id.to_string(),
                            src_path: file.src.clone(),
                            status: "Done".to_string(),
                        });
                        continue;
                    }
                    Err(e) => {
                        let err_msg = format!("Failed to create directory: {}", e);
                        failed_files += 1;
                        file.status = FileStatus::Error(err_msg.clone());
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Error(err_msg.clone()),
                            None,
                            None,
                            Some(err_msg),
                        );
                        continue;
                    }
                }
            }

            // Resolve name conflict before any rename or copy
            if dest_path.exists() {
                let src_meta = std::fs::metadata(src_path).map_err(|e| CopyError::IoWithPath {
                    path: file.src.clone(),
                    source: e,
                })?;
                let dest_meta =
                    std::fs::metadata(&dest_path).map_err(|e| CopyError::IoWithPath {
                        path: file.dest.clone(),
                        source: e,
                    })?;

                let get_modified_time = |meta: &std::fs::Metadata| -> u64 {
                    meta.modified()
                        .map(|t| {
                            t.duration_since(std::time::UNIX_EPOCH)
                                .unwrap_or_default()
                                .as_secs()
                        })
                        .unwrap_or(0)
                };

                let mut resolution = None;

                // Check active job resolutions first
                if let Some(job_res) = self
                    .conflict_manager
                    .get_job_resolution(&job.id.to_string())
                {
                    resolution = match job_res {
                        ConflictResolution::SkipAll => Some(ConflictResolution::Skip),
                        ConflictResolution::OverwriteAll => Some(ConflictResolution::Overwrite),
                        ConflictResolution::RenameAll => Some(ConflictResolution::Rename),
                        ConflictResolution::OverwriteOlderAll => {
                            let src_mod = get_modified_time(&src_meta);
                            let dest_mod = get_modified_time(&dest_meta);
                            if src_mod > dest_mod {
                                Some(ConflictResolution::Overwrite)
                            } else {
                                Some(ConflictResolution::Skip)
                            }
                        }
                        ConflictResolution::SkipSameSizeDateAll => {
                            let src_mod = get_modified_time(&src_meta);
                            let dest_mod = get_modified_time(&dest_meta);
                            if src_meta.len() == dest_meta.len() && src_mod == dest_mod {
                                Some(ConflictResolution::Skip)
                            } else {
                                Some(ConflictResolution::Overwrite)
                            }
                        }
                        _ => None,
                    };
                }

                let resolution = match resolution {
                    Some(res) => res,
                    None => {
                        let bus = self.event_tx.clone();
                        let res = match self
                            .conflict_manager
                            .ask_user(
                                job.id.to_string(),
                                file.src.clone(),
                                src_meta.len(),
                                get_modified_time(&src_meta),
                                dest_meta.len(),
                                get_modified_time(&dest_meta),
                                move |info| {
                                    let _ = bus.send(TransferEvent::Conflict(info));
                                },
                            )
                            .await
                        {
                            Ok(r) => r,
                            Err(e) => {
                                if self
                                    .engine
                                    .get_or_create_cancel_flag(job.id)
                                    .load(Ordering::SeqCst)
                                {
                                    return Err(CopyError::Cancelled);
                                }
                                if self
                                    .engine
                                    .get_or_create_pause_flag(job.id)
                                    .load(Ordering::SeqCst)
                                {
                                    return Err(CopyError::Paused);
                                }
                                return Err(e);
                            }
                        };

                        match res {
                            ConflictResolution::OverwriteOlder => {
                                let src_mod = get_modified_time(&src_meta);
                                let dest_mod = get_modified_time(&dest_meta);
                                if src_mod > dest_mod {
                                    ConflictResolution::Overwrite
                                } else {
                                    ConflictResolution::Skip
                                }
                            }
                            ConflictResolution::SkipSameSizeDate => {
                                let src_mod = get_modified_time(&src_meta);
                                let dest_mod = get_modified_time(&dest_meta);
                                if src_meta.len() == dest_meta.len() && src_mod == dest_mod {
                                    ConflictResolution::Skip
                                } else {
                                    ConflictResolution::Overwrite
                                }
                            }
                            ConflictResolution::OverwriteOlderAll => {
                                let src_mod = get_modified_time(&src_meta);
                                let dest_mod = get_modified_time(&dest_meta);
                                if src_mod > dest_mod {
                                    ConflictResolution::Overwrite
                                } else {
                                    ConflictResolution::Skip
                                }
                            }
                            ConflictResolution::SkipSameSizeDateAll => {
                                let src_mod = get_modified_time(&src_meta);
                                let dest_mod = get_modified_time(&dest_meta);
                                if src_meta.len() == dest_meta.len() && src_mod == dest_mod {
                                    ConflictResolution::Skip
                                } else {
                                    ConflictResolution::Overwrite
                                }
                            }
                            other => other,
                        }
                    }
                };

                match resolution {
                    ConflictResolution::Skip | ConflictResolution::SkipAll => {
                        file.status = FileStatus::Skipped;
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Skipped,
                            None,
                            None,
                            None,
                        );
                        overall_bytes_done += file.bytes_total;
                        let _ = self.db.update_job_progress(job.id, overall_bytes_done, 0);
                        continue;
                    }
                    ConflictResolution::Rename | ConflictResolution::RenameAll => {
                        // Find unique name
                        let mut counter = 1;
                        let stem = dest_path
                            .file_stem()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file".to_string());
                        let ext = dest_path
                            .extension()
                            .map(|e| e.to_string_lossy().to_string())
                            .unwrap_or_default();
                        let parent = dest_path.parent().unwrap_or(Path::new("."));

                        loop {
                            let new_name = if ext.is_empty() {
                                format!("{} ({})", stem, counter)
                            } else {
                                format!("{} ({}).{}", stem, counter, ext)
                            };
                            let check_path = parent.join(new_name);
                            if !check_path.exists() {
                                dest_path = check_path;
                                file.dest = dest_path.to_string_lossy().to_string();
                                break;
                            }
                            counter += 1;
                        }
                    }
                    ConflictResolution::Overwrite | ConflictResolution::OverwriteAll => {
                        // Truncate/overwrite
                    }
                    _ => {}
                }
            }

            // Optimize same-drive moves (rename) after conflict resolution
            let is_rename = job.is_move && {
                let p1_abs =
                    std::fs::canonicalize(src_path).unwrap_or_else(|_| src_path.to_path_buf());
                let p2_parent = dest_path.parent().unwrap_or(&dest_path);
                let p2_abs =
                    std::fs::canonicalize(p2_parent).unwrap_or_else(|_| p2_parent.to_path_buf());
                let p1_root = p1_abs.components().next();
                let p2_root = p2_abs.components().next();
                p1_root.is_some() && p1_root == p2_root
            };

            if is_rename {
                if let Some(parent) = dest_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }

                match std::fs::rename(src_path, &dest_path) {
                    Ok(_) => {
                        let delta = file.bytes_total.saturating_sub(file.bytes_done);
                        file.bytes_done = file.bytes_total;
                        file.status = FileStatus::Done;
                        overall_bytes_done += delta;
                        let _ = self.db.update_file_progress(
                            job.id,
                            &file.src,
                            file.bytes_total,
                            FileStatus::Done,
                        );
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Done,
                            None,
                            None,
                            None,
                        );
                        let _ = self.db.update_job_progress(job.id, overall_bytes_done, 0);
                        self.emit_event(TransferEvent::FileProgress {
                            job_id: job.id.to_string(),
                            src_path: file.src.clone(),
                            bytes_done: file.bytes_total,
                        });
                        self.emit_event(TransferEvent::FileStatus {
                            job_id: job.id.to_string(),
                            src_path: file.src.clone(),
                            status: "Done".to_string(),
                        });
                        continue;
                    }
                    Err(_) => {
                        // Fall back to copy-then-delete if rename fails
                    }
                }
            }

            // Perform Copy
            file.status = FileStatus::Copying;
            let _ = self.db.update_file_progress(
                job.id,
                &file.src,
                file.bytes_done,
                FileStatus::Copying,
            );

            let job_id = job.id;

            struct ProgressState {
                overall_bytes_done: u64,
                last_bytes_done: u64,
                last_speed_calc: Instant,
                last_emit: Instant,
                last_file_emit: Instant,
                speed_bps: u64,
            }

            let progress_state = Arc::new(Mutex::new(ProgressState {
                overall_bytes_done,
                last_bytes_done: overall_bytes_done,
                last_speed_calc: Instant::now(),
                last_emit: Instant::now(),
                last_file_emit: Instant::now(),
                speed_bps: job.speed_bps,
            }));

            let last_file_bytes_done = Arc::new(Mutex::new(file.bytes_done));

            let mut copy_res: Result<(u64, Option<String>)> =
                Err(CopyError::Custom("Initial".to_string()));
            let mut retries = 0;
            const MAX_RETRIES: usize = 3;

            while retries <= MAX_RETRIES {
                if self
                    .engine
                    .get_or_create_cancel_flag(job.id)
                    .load(Ordering::SeqCst)
                {
                    copy_res = Err(CopyError::Cancelled);
                    break;
                }

                if self
                    .engine
                    .get_or_create_pause_flag(job.id)
                    .load(Ordering::SeqCst)
                {
                    copy_res = Err(CopyError::Paused);
                    break;
                }

                let last_done_val = *last_file_bytes_done
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());

                copy_res = copy_file_chunked(
                    src_path,
                    &dest_path,
                    last_done_val,
                    Some(file.bytes_total),
                    self.engine.get_or_create_pause_flag(job.id),
                    self.engine.get_or_create_cancel_flag(job.id),
                    Arc::clone(&self.engine.rate_limiter),
                    if auto_verify { Some(hash_algo) } else { None },
                    enable_block_cloning,
                    enable_atomic,
                    {
                        let last_file_bytes_done_cb = Arc::clone(&last_file_bytes_done);
                        let progress_state_cb = Arc::clone(&progress_state);
                        let db_ref = Arc::clone(&self.db);
                        let bus_emitter = self.event_tx.clone();
                        let file_src = file.src.clone();
                        let file_total = file.bytes_total;
                        move |chunk_size| {
                            let mut file_bytes = last_file_bytes_done_cb
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            *file_bytes += chunk_size;
                            let current_file_bytes = *file_bytes;

                            let now = Instant::now();
                            let mut state =
                                progress_state_cb.lock().unwrap_or_else(|e| e.into_inner());
                            state.overall_bytes_done += chunk_size;

                            // Throttle file progress updates and DB writes (every 200ms or on completion)
                            if now.duration_since(state.last_file_emit) > Duration::from_millis(200)
                                || current_file_bytes >= file_total
                            {
                                let _ = db_ref.update_file_progress(
                                    job_id,
                                    &file_src,
                                    current_file_bytes,
                                    FileStatus::Copying,
                                );

                                let _ = bus_emitter.send(TransferEvent::FileProgress {
                                    job_id: job_id.to_string(),
                                    src_path: file_src.clone(),
                                    bytes_done: current_file_bytes,
                                });
                                state.last_file_emit = now;
                            }

                            let elapsed_speed = state.last_speed_calc.elapsed().as_secs_f64();
                            if elapsed_speed > 0.5 {
                                let copied_diff = state
                                    .overall_bytes_done
                                    .saturating_sub(state.last_bytes_done);
                                let inst_speed = if elapsed_speed > 0.0 {
                                    (copied_diff as f64 / elapsed_speed) as u64
                                } else {
                                    0
                                };
                                if state.speed_bps == 0 {
                                    state.speed_bps = inst_speed;
                                } else {
                                    let alpha = 0.3;
                                    state.speed_bps = ((alpha * inst_speed as f64)
                                        + ((1.0 - alpha) * state.speed_bps as f64))
                                        as u64;
                                }
                                state.last_bytes_done = state.overall_bytes_done;
                                state.last_speed_calc = now;

                                let _ = db_ref.update_job_progress(
                                    job_id,
                                    state.overall_bytes_done,
                                    state.speed_bps,
                                );
                            }

                            if now.duration_since(state.last_emit) > Duration::from_millis(200) {
                                let _ = bus_emitter.send(TransferEvent::JobProgress {
                                    job_id: job_id.to_string(),
                                    bytes_done: state.overall_bytes_done,
                                    speed_bps: state.speed_bps,
                                });
                                state.last_emit = now;
                            }
                        }
                    },
                )
                .await;

                if copy_res.is_ok() {
                    break;
                }

                if let Err(ref err) = copy_res
                    && matches!(
                        err,
                        CopyError::Cancelled | CopyError::Paused | CopyError::SizeChanged { .. }
                    )
                {
                    break;
                }

                retries += 1;
                if retries <= MAX_RETRIES {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            }

            match copy_res {
                Ok((bytes_written, src_hash_opt)) => {
                    let old_done = file.bytes_done;
                    file.bytes_done = bytes_written;

                    {
                        let mut state = progress_state.lock().unwrap_or_else(|e| e.into_inner());
                        let actual_written_diff = bytes_written.saturating_sub(old_done);
                        let expected_overall = overall_bytes_done + actual_written_diff;
                        if state.overall_bytes_done < expected_overall {
                            state.overall_bytes_done = expected_overall;
                        }
                    }

                    // Verify if requested
                    if auto_verify {
                        file.status = FileStatus::Verifying;
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Verifying,
                            None,
                            None,
                            None,
                        );
                        self.emit_event(TransferEvent::FileStatus {
                            job_id: job.id.to_string(),
                            src_path: file.src.clone(),
                            status: "Verifying".to_string(),
                        });

                        let src_hash = match src_hash_opt {
                            Some(h) => Ok(h),
                            None => hash_file_async(file.src.clone(), hash_algo).await,
                        };
                        let dest_hash = hash_file_async(file.dest.clone(), hash_algo).await;

                        match (src_hash, dest_hash) {
                            (Ok(sh), Ok(dh)) => {
                                file.hash_src = Some(sh.clone());
                                file.hash_dest = Some(dh.clone());

                                if sh == dh {
                                    file.status = FileStatus::Done;
                                    let _ = self.db.update_file_result(
                                        job.id,
                                        &file.src,
                                        FileStatus::Done,
                                        Some(sh),
                                        Some(dh),
                                        None,
                                    );
                                } else {
                                    failed_files += 1;
                                    file.status =
                                        FileStatus::Error("Checksum mismatch".to_string());
                                    let _ = self.db.update_file_result(
                                        job.id,
                                        &file.src,
                                        FileStatus::Error("Checksum mismatch".to_string()),
                                        Some(sh),
                                        Some(dh),
                                        Some("Checksum mismatch".to_string()),
                                    );
                                }
                            }
                            (e1, e2) => {
                                failed_files += 1;
                                let err_msg = format!(
                                    "Verification failed: Src: {:?}, Dest: {:?}",
                                    e1.err(),
                                    e2.err()
                                );
                                file.status = FileStatus::Error(err_msg.clone());
                                let _ = self.db.update_file_result(
                                    job.id,
                                    &file.src,
                                    FileStatus::Error(err_msg.clone()),
                                    None,
                                    None,
                                    Some(err_msg),
                                );
                            }
                        }
                    } else {
                        file.status = FileStatus::Done;
                        let _ = self.db.update_file_result(
                            job.id,
                            &file.src,
                            FileStatus::Done,
                            None,
                            None,
                            None,
                        );
                    }

                    // Delete source if it is a move operation
                    if job.is_move && matches!(file.status, FileStatus::Done) {
                        let _ = std::fs::remove_file(src_path);
                    }
                }
                Err(CopyError::Cancelled) => {
                    return Err(CopyError::Cancelled);
                }
                Err(CopyError::Paused) => {
                    let current_file_bytes = *last_file_bytes_done
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let _ = self.db.update_file_progress(
                        job.id,
                        &file.src,
                        current_file_bytes,
                        FileStatus::Copying,
                    );
                    let (final_overall, speed_bps) = {
                        let state = progress_state.lock().unwrap_or_else(|e| e.into_inner());
                        (state.overall_bytes_done, state.speed_bps)
                    };
                    let _ = self
                        .db
                        .update_job_progress(job.id, final_overall, speed_bps);
                    return Err(CopyError::Paused);
                }
                Err(e) => {
                    failed_files += 1;
                    let err_msg = e.to_string();
                    tracing::error!("File copy failed for {}: {}", file.src, err_msg);
                    file.status = FileStatus::Error(err_msg.clone());
                    let _ = self.db.update_file_result(
                        job.id,
                        &file.src,
                        FileStatus::Error(err_msg.clone()),
                        None,
                        None,
                        Some(err_msg),
                    );
                }
            }

            let (final_overall, speed_bps) = {
                let state = progress_state.lock().unwrap_or_else(|e| e.into_inner());
                (state.overall_bytes_done, state.speed_bps)
            };
            overall_bytes_done = final_overall;

            job.bytes_done = overall_bytes_done;
            job.speed_bps = speed_bps;
            let _ = self
                .db
                .update_job_progress(job.id, overall_bytes_done, speed_bps);

            self.emit_event(TransferEvent::JobProgress {
                job_id: job.id.to_string(),
                bytes_done: overall_bytes_done,
                speed_bps,
            });
        }

        // Clean up empty directories for move jobs
        if job.is_move {
            for file in db_job.files.iter().rev() {
                let src_path = Path::new(&file.src);
                if src_path.is_dir() && src_path.exists() {
                    let _ = std::fs::remove_dir(src_path); // only removes if empty
                }
            }
            for src_str in &job.src_paths {
                let src_path = Path::new(src_str);
                if src_path.is_dir() && src_path.exists() {
                    let _ = std::fs::remove_dir(src_path); // only removes if empty
                }
            }
        }

        // Final UI progress update
        self.emit_event(TransferEvent::JobProgress {
            job_id: job.id.to_string(),
            bytes_done: overall_bytes_done,
            speed_bps: 0,
        });

        if failed_files > 0 {
            return Err(CopyError::Custom(format!(
                "{} file(s) failed during transfer",
                failed_files
            )));
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    async fn copy_small_files_batch(
        &self,
        job_id: Uuid,
        files: Vec<TransferFile>,
        auto_verify: bool,
        hash_algo: HashAlgorithm,
        enable_block_cloning: bool,
        enable_atomic: bool,
        base_overall_bytes: u64,
    ) -> (u64, usize, Option<CopyError>) {
        let sem = Arc::new(Semaphore::new(SMALL_FILE_CONCURRENCY));
        let cancel_flag = self.engine.get_or_create_cancel_flag(job_id);
        let pause_flag = self.engine.get_or_create_pause_flag(job_id);
        let overall_added = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let last_emit = Arc::new(Mutex::new(Instant::now()));
        let batch_start = Instant::now();
        let mut join_set = tokio::task::JoinSet::new();

        for file in files {
            let sem = Arc::clone(&sem);
            let db = Arc::clone(&self.db);
            let engine = Arc::clone(&self.engine);
            let event_tx = self.event_tx.clone();
            let cancel = Arc::clone(&cancel_flag);
            let pause = Arc::clone(&pause_flag);
            let overall_added_ref = Arc::clone(&overall_added);
            let last_emit_ref = Arc::clone(&last_emit);

            join_set.spawn(async move {
                let Ok(_permit) = sem.acquire_owned().await else {
                    return (0u64, 0usize, None);
                };
                if cancel.load(Ordering::SeqCst) {
                    return (0u64, 0usize, Some(CopyError::Cancelled));
                }
                if pause.load(Ordering::SeqCst) {
                    return (0u64, 0usize, Some(CopyError::Paused));
                }

                let dest_path = PathBuf::from(&file.dest);
                if let Some(parent) = dest_path.parent() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }

                let res = copy_file_chunked(
                    Path::new(&file.src),
                    &dest_path,
                    0,
                    Some(file.bytes_total),
                    pause,
                    cancel,
                    Arc::clone(&engine.rate_limiter),
                    if auto_verify { Some(hash_algo) } else { None },
                    enable_block_cloning,
                    enable_atomic,
                    |_| {},
                )
                .await;

                match res {
                    Ok((bytes_written, src_hash_opt)) => {
                        let new_overall = base_overall_bytes
                            + overall_added_ref.fetch_add(bytes_written, Ordering::SeqCst)
                            + bytes_written;

                        if auto_verify {
                            let src_hash = match src_hash_opt {
                                Some(h) => Ok(h),
                                None => hash_file_async(file.src.clone(), hash_algo).await,
                            };
                            let dest_hash = hash_file_async(file.dest.clone(), hash_algo).await;
                            match (src_hash, dest_hash) {
                                (Ok(sh), Ok(dh)) if sh == dh => {
                                    let _ = db.update_file_result(
                                        job_id,
                                        &file.src,
                                        FileStatus::Done,
                                        Some(sh),
                                        Some(dh),
                                        None,
                                    );
                                    let should_emit = {
                                        let mut last =
                                            last_emit_ref.lock().unwrap_or_else(|e| e.into_inner());
                                        if last.elapsed() >= Duration::from_millis(100) {
                                            *last = Instant::now();
                                            true
                                        } else {
                                            false
                                        }
                                    };
                                    if should_emit {
                                        let elapsed = batch_start.elapsed().as_secs_f64();
                                        let speed_bps = if elapsed > 0.05 {
                                            ((new_overall.saturating_sub(base_overall_bytes))
                                                as f64
                                                / elapsed)
                                                as u64
                                        } else {
                                            0
                                        };
                                        let _ = event_tx.send(TransferEvent::FileStatus {
                                            job_id: job_id.to_string(),
                                            src_path: file.src,
                                            status: "Copying".to_string(),
                                        });
                                        let _ = event_tx.send(TransferEvent::JobProgress {
                                            job_id: job_id.to_string(),
                                            bytes_done: new_overall,
                                            speed_bps,
                                        });
                                    }
                                    (bytes_written, 0usize, None)
                                }
                                (Ok(sh), Ok(dh)) => {
                                    let msg = "Checksum mismatch".to_string();
                                    let _ = db.update_file_result(
                                        job_id,
                                        &file.src,
                                        FileStatus::Error(msg.clone()),
                                        Some(sh),
                                        Some(dh),
                                        Some(msg),
                                    );
                                    (bytes_written, 1usize, None)
                                }
                                (e1, e2) => {
                                    let msg = format!(
                                        "Verification failed: Src: {:?}, Dest: {:?}",
                                        e1.err(),
                                        e2.err()
                                    );
                                    let _ = db.update_file_result(
                                        job_id,
                                        &file.src,
                                        FileStatus::Error(msg.clone()),
                                        None,
                                        None,
                                        Some(msg),
                                    );
                                    (bytes_written, 1usize, None)
                                }
                            }
                        } else {
                            let _ = db.update_file_result(
                                job_id,
                                &file.src,
                                FileStatus::Done,
                                None,
                                None,
                                None,
                            );
                            let should_emit = {
                                let mut last =
                                    last_emit_ref.lock().unwrap_or_else(|e| e.into_inner());
                                if last.elapsed() >= Duration::from_millis(100) {
                                    *last = Instant::now();
                                    true
                                } else {
                                    false
                                }
                            };
                            if should_emit {
                                let elapsed = batch_start.elapsed().as_secs_f64();
                                let speed_bps = if elapsed > 0.05 {
                                    ((new_overall.saturating_sub(base_overall_bytes)) as f64
                                        / elapsed) as u64
                                } else {
                                    0
                                };
                                let _ = event_tx.send(TransferEvent::FileStatus {
                                    job_id: job_id.to_string(),
                                    src_path: file.src,
                                    status: "Copying".to_string(),
                                });
                                let _ = event_tx.send(TransferEvent::JobProgress {
                                    job_id: job_id.to_string(),
                                    bytes_done: new_overall,
                                    speed_bps,
                                });
                            }
                            (bytes_written, 0usize, None)
                        }
                    }
                    Err(CopyError::Cancelled) => (0u64, 0usize, Some(CopyError::Cancelled)),
                    Err(CopyError::Paused) => (0u64, 0usize, Some(CopyError::Paused)),
                    Err(e) => {
                        let msg = e.to_string();
                        tracing::error!("Small-file copy failed for {}: {}", file.src, msg);
                        let _ = db.update_file_result(
                            job_id,
                            &file.src,
                            FileStatus::Error(msg.clone()),
                            None,
                            None,
                            Some(msg),
                        );
                        (0u64, 1usize, None)
                    }
                }
            });
        }

        let mut total_bytes = 0u64;
        let mut total_failed = 0usize;
        let mut aborted: Option<CopyError> = None;

        while let Some(joined) = join_set.join_next().await {
            if let Ok((bytes, failed, err)) = joined {
                total_bytes += bytes;
                total_failed += failed;
                if aborted.is_none() && err.is_some() {
                    aborted = err;
                }
            }
        }

        (total_bytes, total_failed, aborted)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_symlink_or_reparse_regular_file() {
        let dir = std::env::temp_dir().join(format!("copytej_symlink_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("regular.txt");
        std::fs::write(&file, b"hello").unwrap();

        assert!(!is_symlink_or_reparse(&file));
        assert!(!is_symlink_or_reparse(&dir));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
