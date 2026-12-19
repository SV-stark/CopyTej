use crate::engine::TransferEngine;
use crate::engine::TransferJob;
use crate::engine::conflict::{ConflictManager, ConflictResolution};
use crate::engine::queue::QueueManager;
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

pub fn pause_transfer_job(queue_manager: &Arc<QueueManager>, job_id: Uuid) -> Result<(), String> {
    queue_manager.pause_job(job_id);
    Ok(())
}

pub fn resume_transfer_job(queue_manager: &Arc<QueueManager>, job_id: Uuid) -> Result<(), String> {
    queue_manager.resume_job(job_id);
    Ok(())
}

pub fn cancel_transfer_job(queue_manager: &Arc<QueueManager>, job_id: Uuid) -> Result<(), String> {
    queue_manager.cancel_job(job_id);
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
        let icon_val = format!("{},0", exe_str);
        let copy_cmd_val = format!("\"{}\" \"%1\"", exe_str);
        let move_cmd_val = format!("\"{}\" -m \"%1\"", exe_str);

        let roots = [
            r"HKCU\Software\Classes\*\shell",
            r"HKCU\Software\Classes\Directory\shell",
        ];
        let entries = [
            ("CopyTejCopy", "Copy with CopyTej", copy_cmd_val.as_str()),
            ("CopyTejMove", "Move with CopyTej", move_cmd_val.as_str()),
        ];

        for root in roots {
            for (subkey, label, cmd_val) in entries {
                let menu_key = format!(r"{}\{}", root, subkey);
                let cmd_key = format!(r"{}\command", menu_key);

                let status = std::process::Command::new("reg")
                    .args(["add", &menu_key, "/ve", "/t", "REG_SZ", "/d", label, "/f"])
                    .output()
                    .map_err(|e| format!("Failed to run reg: {}", e))?;
                if !status.status.success() {
                    return Err(format!("Failed to add context menu key {}", menu_key));
                }

                let icon_status = std::process::Command::new("reg")
                    .args([
                        "add", &menu_key, "/v", "Icon", "/t", "REG_SZ", "/d", &icon_val, "/f",
                    ])
                    .output()
                    .map_err(|e| format!("Failed to run reg: {}", e))?;
                if !icon_status.status.success() {
                    return Err(format!("Failed to set Icon on {}", menu_key));
                }

                let cmd_status = std::process::Command::new("reg")
                    .args(["add", &cmd_key, "/ve", "/t", "REG_SZ", "/d", cmd_val, "/f"])
                    .output()
                    .map_err(|e| format!("Failed to run reg: {}", e))?;
                if !cmd_status.status.success() {
                    return Err(format!("Failed to add command key {}", cmd_key));
                }
            }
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
        let roots = [
            r"HKCU\Software\Classes\*\shell",
            r"HKCU\Software\Classes\Directory\shell",
        ];
        for root in roots {
            for subkey in ["CopyTejCopy", "CopyTejMove", "CopyTej"] {
                let key = format!(r"{}\{}", root, subkey);
                let _ = std::process::Command::new("reg")
                    .args(["delete", &key, "/f"])
                    .output();
            }
        }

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
