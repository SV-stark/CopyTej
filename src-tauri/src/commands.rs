use crate::engine::TransferEngine;
use crate::engine::conflict::{ConflictManager, ConflictResolution};
use crate::engine::queue::QueueManager;
use crate::engine::{JobStatus, TransferJob};
use crate::store::db::DbManager;
use std::sync::Arc;
use uuid::Uuid;

pub async fn add_transfer_job(
    queue_manager: &Arc<QueueManager>,
    src_paths: Vec<String>,
    dest_dir: String,
    is_move: bool,
) -> Result<Uuid, String> {
    queue_manager
        .add_job(src_paths, dest_dir, is_move)
        .await
        .map_err(|e| e.to_string())
}

pub fn pause_transfer_job(
    engine: &Arc<TransferEngine>,
    db: &Arc<DbManager>,
    job_id: Uuid,
) -> Result<(), String> {
    engine.pause_job(job_id);
    db.update_job_status(job_id, JobStatus::Paused, None)
        .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn resume_transfer_job(
    engine: &Arc<TransferEngine>,
    queue_manager: &Arc<QueueManager>,
    db: &Arc<DbManager>,
    job_id: Uuid,
) -> Result<(), String> {
    engine.resume_job(job_id);
    db.update_job_status(job_id, JobStatus::Queued, None)
        .map_err(|e| e.to_string())?;
    queue_manager.trigger_worker();
    Ok(())
}

pub fn cancel_transfer_job(
    engine: &Arc<TransferEngine>,
    db: &Arc<DbManager>,
    job_id: Uuid,
) -> Result<(), String> {
    engine.cancel_job(job_id);
    db.update_job_status(
        job_id,
        JobStatus::Canceled,
        Some(chrono::Utc::now().timestamp()),
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

pub fn resolve_conflict(
    conflict_manager: &Arc<ConflictManager>,
    conflict_id: &str,
    resolution: ConflictResolution,
) -> bool {
    conflict_manager.resolve(conflict_id, resolution)
}

pub fn get_active_jobs(db: &Arc<DbManager>) -> Result<Vec<TransferJob>, String> {
    db.get_active_jobs().map_err(|e| e.to_string())
}

pub fn get_job_details(db: &Arc<DbManager>, job_id: Uuid) -> Result<Option<TransferJob>, String> {
    db.get_job(job_id).map_err(|e| e.to_string())
}

pub fn get_history(
    db: &Arc<DbManager>,
    limit: u32,
    offset: u32,
) -> Result<Vec<TransferJob>, String> {
    let ids = db
        .get_history_ids(limit, offset)
        .map_err(|e| e.to_string())?;
    let mut jobs = Vec::new();
    for id in ids {
        if let Some(job) = db.get_job(id).map_err(|e| e.to_string())? {
            jobs.push(job);
        }
    }
    Ok(jobs)
}

pub fn get_setting(db: &Arc<DbManager>, key: &str) -> Result<Option<String>, String> {
    db.get_setting(key).map_err(|e| e.to_string())
}

pub fn set_setting(
    engine: &Arc<TransferEngine>,
    db: &Arc<DbManager>,
    key: &str,
    value: &str,
) -> Result<(), String> {
    db.set_setting(key, value).map_err(|e| e.to_string())?;
    if key == "speed_limit_kbps" {
        let val = value.parse::<u64>().unwrap_or(0);
        engine
            .global_speed_limit_kbps
            .store(val, std::sync::atomic::Ordering::SeqCst);
    }
    Ok(())
}

pub fn select_directory() -> Option<String> {
    rfd::FileDialog::new()
        .pick_folder()
        .map(|p| p.to_string_lossy().to_string())
}

pub fn select_files() -> Option<Vec<String>> {
    rfd::FileDialog::new().pick_files().map(|paths| {
        paths
            .into_iter()
            .map(|p| p.to_string_lossy().to_string())
            .collect()
    })
}

pub fn delete_job(db: &Arc<DbManager>, job_id: Uuid) -> Result<(), String> {
    db.delete_job(job_id).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn clear_history(db: &Arc<DbManager>) -> Result<(), String> {
    db.clear_history().map_err(|e| e.to_string())?;
    Ok(())
}

pub fn register_explorer_context_menu() -> Result<(), String> {
    #[cfg(windows)]
    {
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to get current executable path: {}", e))?;
        let exe_str = exe_path.to_string_lossy();

        // Register for files (*)
        let reg_shell_file = r"HKCU\Software\Classes\*\shell\CopyTej";
        let reg_cmd_file = r"HKCU\Software\Classes\*\shell\CopyTej\command";

        let file_menu_cmd = std::process::Command::new("reg")
            .args([
                "add",
                reg_shell_file,
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                "Copy with CopyTej",
                "/f",
            ])
            .output()
            .map_err(|e| format!("Failed to run reg: {}", e))?;
        if !file_menu_cmd.status.success() {
            return Err("Failed to add file context menu registry key".to_string());
        }

        let file_exe_cmd = std::process::Command::new("reg")
            .args([
                "add",
                reg_cmd_file,
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\" \"%1\"", exe_str),
                "/f",
            ])
            .output()
            .map_err(|e| format!("Failed to run reg: {}", e))?;
        if !file_exe_cmd.status.success() {
            return Err("Failed to add file command registry key".to_string());
        }

        // Register for directories (Directory)
        let reg_shell_dir = r"HKCU\Software\Classes\Directory\shell\CopyTej";
        let reg_cmd_dir = r"HKCU\Software\Classes\Directory\shell\CopyTej\command";

        let dir_menu_cmd = std::process::Command::new("reg")
            .args([
                "add",
                reg_shell_dir,
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                "Copy with CopyTej",
                "/f",
            ])
            .output()
            .map_err(|e| format!("Failed to run reg: {}", e))?;
        if !dir_menu_cmd.status.success() {
            return Err("Failed to add directory context menu registry key".to_string());
        }

        let dir_exe_cmd = std::process::Command::new("reg")
            .args([
                "add",
                reg_cmd_dir,
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\" \"%1\"", exe_str),
                "/f",
            ])
            .output()
            .map_err(|e| format!("Failed to run reg: {}", e))?;
        if !dir_exe_cmd.status.success() {
            return Err("Failed to add directory command registry key".to_string());
        }

        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("Registry operations are only supported on Windows".to_string())
    }
}

pub fn unregister_explorer_context_menu() -> Result<(), String> {
    #[cfg(windows)]
    {
        let reg_shell_file = r"HKCU\Software\Classes\*\shell\CopyTej";
        let reg_shell_dir = r"HKCU\Software\Classes\Directory\shell\CopyTej";

        let _ = std::process::Command::new("reg")
            .args(["delete", reg_shell_file, "/f"])
            .output();

        let _ = std::process::Command::new("reg")
            .args(["delete", reg_shell_dir, "/f"])
            .output();

        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err("Registry operations are only supported on Windows".to_string())
    }
}

pub fn export_job_report(job: &TransferJob, format: &str) -> Result<String, String> {
    let contents = if format.to_lowercase() == "csv" {
        let mut csv = String::new();
        csv.push_str("Source,Destination,Size(Bytes),Status,Source Hash,Destination Hash,Error\n");
        for file in &job.files {
            let status_str = match &file.status {
                crate::engine::FileStatus::Queued => "Queued".to_string(),
                crate::engine::FileStatus::Copying => "Copying".to_string(),
                crate::engine::FileStatus::Verifying => "Verifying".to_string(),
                crate::engine::FileStatus::Done => "Done".to_string(),
                crate::engine::FileStatus::Skipped => "Skipped".to_string(),
                crate::engine::FileStatus::Error(e) => format!("Error: {}", e),
            };
            csv.push_str(&format!(
                "\"{}\",\"{}\",{},\"{}\",\"{}\",\"{}\",\"{}\"\n",
                file.src.replace('\"', "\"\""),
                file.dest.replace('\"', "\"\""),
                file.bytes_total,
                status_str,
                file.hash_src.as_deref().unwrap_or_default(),
                file.hash_dest.as_deref().unwrap_or_default(),
                file.error
                    .as_deref()
                    .unwrap_or_default()
                    .replace('\"', "\"\"")
            ));
        }
        csv
    } else {
        serde_json::to_string_pretty(job).map_err(|e| e.to_string())?
    };

    let ext = if format.to_lowercase() == "csv" {
        "csv"
    } else {
        "json"
    };
    let file_path_opt = rfd::FileDialog::new()
        .set_file_name(format!("copytej_report_{}.{}", job.id, ext))
        .save_file();

    if let Some(file_path) = file_path_opt {
        let path_str = file_path.to_string_lossy().to_string();
        std::fs::write(&path_str, contents).map_err(|e| e.to_string())?;
        Ok(format!("Report saved to: {}", path_str))
    } else {
        Err("Cancelled".to_string())
    }
}
