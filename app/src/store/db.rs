use crate::engine::{FileStatus, JobStatus, TransferFile, TransferJob};
use rusqlite::{Connection, Result, params};
use std::path::PathBuf;
use std::sync::Mutex;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct TransferJobSummary {
    pub id: Uuid,
    pub dest_dir: String,
    pub is_move: bool,
    pub status: JobStatus,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub speed_bps: u64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
    pub files_total: usize,
    pub files_done: usize,
    pub current_file: Option<String>,
}

pub struct DbManager {
    conn: Mutex<Connection>,
}

impl DbManager {
    pub fn new(db_path: PathBuf) -> Result<Self> {
        // Ensure parent directory exists
        if let Some(parent) = db_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let conn = Connection::open(db_path)?;
        let db = Self {
            conn: Mutex::new(conn),
        };
        db.init_tables()?;
        Ok(db)
    }

    fn init_tables(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());

        let _ = conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
        ",
        );

        conn.execute(
            "CREATE TABLE IF NOT EXISTS transfers (
                id TEXT PRIMARY KEY,
                src_paths TEXT NOT NULL,
                dest_dir TEXT NOT NULL,
                is_move INTEGER NOT NULL,
                status TEXT NOT NULL,
                bytes_total INTEGER NOT NULL,
                bytes_done INTEGER NOT NULL,
                speed_bps INTEGER NOT NULL,
                started_at INTEGER,
                finished_at INTEGER
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS transfer_files (
                job_id TEXT NOT NULL,
                src TEXT NOT NULL,
                dest TEXT NOT NULL,
                bytes_total INTEGER NOT NULL,
                bytes_done INTEGER NOT NULL,
                status TEXT NOT NULL,
                hash_src TEXT,
                hash_dest TEXT,
                error TEXT,
                PRIMARY KEY (job_id, src)
            )",
            [],
        )?;

        conn.execute(
            "CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            )",
            [],
        )?;

        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_transfers_status ON transfers (status)",
            [],
        )?;

        conn.execute(
            "CREATE INDEX IF NOT EXISTS idx_transfer_files_job_status ON transfer_files (job_id, status)",
            [],
        )?;

        Ok(())
    }

    pub fn create_job(&self, job: &TransferJob) -> Result<()> {
        self.insert_job(job)
    }

    pub fn insert_job(&self, job: &TransferJob) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let tx = conn.unchecked_transaction()?;

        let src_paths_json = serde_json::to_string(&job.src_paths).unwrap_or_default();

        tx.execute(
            "INSERT OR REPLACE INTO transfers (
                id, src_paths, dest_dir, is_move, status, bytes_total, bytes_done, speed_bps, started_at, finished_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                job.id.to_string(),
                src_paths_json,
                job.dest_dir,
                if job.is_move { 1 } else { 0 },
                serde_json::to_string(&job.status).unwrap_or_else(|_| "\"Queued\"".to_string()),
                job.bytes_total as i64,
                job.bytes_done as i64,
                job.speed_bps as i64,
                job.started_at,
                job.finished_at,
            ],
        )?;

        {
            let mut stmt = tx.prepare(
                "INSERT OR REPLACE INTO transfer_files (
                    job_id, src, dest, bytes_total, bytes_done, status, hash_src, hash_dest, error
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )?;

            for file in &job.files {
                stmt.execute(params![
                    job.id.to_string(),
                    file.src,
                    file.dest,
                    file.bytes_total as i64,
                    file.bytes_done as i64,
                    serde_json::to_string(&file.status)
                        .unwrap_or_else(|_| "\"Queued\"".to_string()),
                    file.hash_src,
                    file.hash_dest,
                    file.error,
                ])?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    pub fn update_job_progress(&self, id: Uuid, bytes_done: u64, speed_bps: u64) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "UPDATE transfers SET bytes_done = ?1, speed_bps = ?2 WHERE id = ?3",
            params![bytes_done as i64, speed_bps as i64, id.to_string()],
        )?;
        Ok(())
    }

    pub fn mark_job_started(&self, id: Uuid, started_at: i64) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let status_str = serde_json::to_string(&JobStatus::Running)
            .unwrap_or_else(|_| "\"Running\"".to_string());
        conn.execute(
            "UPDATE transfers SET status = ?1, started_at = COALESCE(started_at, ?2) WHERE id = ?3",
            params![status_str, started_at, id.to_string()],
        )?;
        Ok(())
    }

    pub fn update_job_status(
        &self,
        id: Uuid,
        status: JobStatus,
        finished_at: Option<i64>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let status_str = serde_json::to_string(&status).unwrap_or_else(|_| "\"Error\"".to_string());
        conn.execute(
            "UPDATE transfers SET status = ?1, finished_at = ?2 WHERE id = ?3",
            params![status_str, finished_at, id.to_string()],
        )?;
        Ok(())
    }

    pub fn update_file_progress(
        &self,
        job_id: Uuid,
        src: &str,
        bytes_done: u64,
        status: FileStatus,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let status_str =
            serde_json::to_string(&status).unwrap_or_else(|_| "\"Copying\"".to_string());
        conn.execute(
            "UPDATE transfer_files SET bytes_done = ?1, status = ?2 WHERE job_id = ?3 AND src = ?4",
            params![bytes_done as i64, status_str, job_id.to_string(), src],
        )?;
        Ok(())
    }

    pub fn update_file_result(
        &self,
        job_id: Uuid,
        src: &str,
        status: FileStatus,
        hash_src: Option<String>,
        hash_dest: Option<String>,
        error: Option<String>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let status_str = serde_json::to_string(&status).unwrap_or_else(|_| "\"Done\"".to_string());
        conn.execute(
            "UPDATE transfer_files SET status = ?1, hash_src = ?2, hash_dest = ?3, error = ?4 WHERE job_id = ?5 AND src = ?6",
            params![status_str, hash_src, hash_dest, error, job_id.to_string(), src],
        )?;
        Ok(())
    }

    pub fn get_job(&self, id: Uuid) -> Result<Option<TransferJob>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT src_paths, dest_dir, is_move, status, bytes_total, bytes_done, speed_bps, started_at, finished_at FROM transfers WHERE id = ?1")?;

        let job_opt = stmt.query_row(params![id.to_string()], |row| {
            let src_paths_json: String = row.get(0)?;
            let src_paths: Vec<String> = serde_json::from_str(&src_paths_json).unwrap_or_default();
            let status_json: String = row.get(3)?;
            let status: JobStatus = serde_json::from_str(&status_json)
                .unwrap_or(JobStatus::Error("Invalid status".into()));

            Ok(TransferJob {
                id,
                src_paths,
                dest_dir: row.get(1)?,
                is_move: row.get::<_, i32>(2)? != 0,
                status,
                files: Vec::new(),
                bytes_total: row.get::<_, i64>(4)? as u64,
                bytes_done: row.get::<_, i64>(5)? as u64,
                speed_bps: row.get::<_, i64>(6)? as u64,
                started_at: row.get(7)?,
                finished_at: row.get(8)?,
            })
        });

        match job_opt {
            Ok(mut job) => {
                let mut stmt_files = conn.prepare("SELECT src, dest, bytes_total, bytes_done, status, hash_src, hash_dest, error FROM transfer_files WHERE job_id = ?1")?;
                let files_iter = stmt_files.query_map(params![id.to_string()], |row| {
                    let status_json: String = row.get(4)?;
                    let status: FileStatus =
                        serde_json::from_str(&status_json).unwrap_or(FileStatus::Queued);
                    Ok(TransferFile {
                        src: row.get(0)?,
                        dest: row.get(1)?,
                        bytes_total: row.get::<_, i64>(2)? as u64,
                        bytes_done: row.get::<_, i64>(3)? as u64,
                        status,
                        hash_src: row.get(5)?,
                        hash_dest: row.get(6)?,
                        error: row.get(7)?,
                    })
                })?;

                for file in files_iter.flatten() {
                    job.files.push(file);
                }
                Ok(Some(job))
            }
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn get_active_jobs(&self) -> Result<Vec<TransferJob>> {
        let ids = {
            let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
            let mut stmt = conn.prepare("SELECT id FROM transfers WHERE status IN ('\"Queued\"', '\"Running\"', '\"Paused\"')")?;
            let id_iter = stmt.query_map([], |row| {
                let id_str: String = row.get(0)?;
                Ok(id_str)
            })?;

            let mut ids = Vec::new();
            for id_res in id_iter.flatten() {
                if let Ok(id) = Uuid::parse_str(&id_res) {
                    ids.push(id);
                }
            }
            ids
        };

        let mut jobs = Vec::new();
        for id in ids {
            if let Ok(Some(job)) = self.get_job(id) {
                jobs.push(job);
            }
        }
        Ok(jobs)
    }

    pub fn get_active_job_summaries(&self) -> Result<Vec<TransferJobSummary>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT
                t.id,
                t.dest_dir,
                t.is_move,
                t.status,
                t.bytes_total,
                t.bytes_done,
                t.speed_bps,
                t.started_at,
                t.finished_at,
                (SELECT COUNT(*) FROM transfer_files f WHERE f.job_id = t.id),
                (SELECT COUNT(*) FROM transfer_files f WHERE f.job_id = t.id AND f.status = '\"Done\"'),
                (SELECT f.src FROM transfer_files f WHERE f.job_id = t.id AND f.status = '\"Copying\"' LIMIT 1)
             FROM transfers t
             WHERE t.status IN ('\"Queued\"', '\"Running\"', '\"Paused\"')
             ORDER BY t.rowid ASC",
        )?;

        let rows = stmt.query_map([], |row| {
            let id_str: String = row.get(0)?;
            let id = Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::nil());
            let status_json: String = row.get(3)?;
            let status: JobStatus = serde_json::from_str(&status_json)
                .unwrap_or(JobStatus::Error("Invalid status".into()));
            Ok(TransferJobSummary {
                id,
                dest_dir: row.get(1)?,
                is_move: row.get::<_, i32>(2)? != 0,
                status,
                bytes_total: row.get::<_, i64>(4)? as u64,
                bytes_done: row.get::<_, i64>(5)? as u64,
                speed_bps: row.get::<_, i64>(6)? as u64,
                started_at: row.get(7)?,
                finished_at: row.get(8)?,
                files_total: row.get::<_, i64>(9)? as usize,
                files_done: row.get::<_, i64>(10)? as usize,
                current_file: row.get(11)?,
            })
        })?;

        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn get_history_summaries(
        &self,
        limit: u32,
        offset: u32,
    ) -> Result<Vec<TransferJobSummary>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT
                t.id,
                t.dest_dir,
                t.is_move,
                t.status,
                t.bytes_total,
                t.bytes_done,
                t.speed_bps,
                t.started_at,
                t.finished_at,
                (SELECT COUNT(*) FROM transfer_files f WHERE f.job_id = t.id),
                (SELECT COUNT(*) FROM transfer_files f WHERE f.job_id = t.id AND f.status = '\"Done\"'),
                NULL
             FROM transfers t
             ORDER BY COALESCE(t.started_at, t.finished_at, 0) DESC, t.rowid DESC
             LIMIT ?1 OFFSET ?2",
        )?;

        let rows = stmt.query_map(params![limit, offset], |row| {
            let id_str: String = row.get(0)?;
            let id = Uuid::parse_str(&id_str).unwrap_or_else(|_| Uuid::nil());
            let status_json: String = row.get(3)?;
            let status: JobStatus = serde_json::from_str(&status_json)
                .unwrap_or(JobStatus::Error("Invalid status".into()));
            Ok(TransferJobSummary {
                id,
                dest_dir: row.get(1)?,
                is_move: row.get::<_, i32>(2)? != 0,
                status,
                bytes_total: row.get::<_, i64>(4)? as u64,
                bytes_done: row.get::<_, i64>(5)? as u64,
                speed_bps: row.get::<_, i64>(6)? as u64,
                started_at: row.get(7)?,
                finished_at: row.get(8)?,
                files_total: row.get::<_, i64>(9)? as usize,
                files_done: row.get::<_, i64>(10)? as usize,
                current_file: row.get(11)?,
            })
        })?;

        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn get_history(&self, limit: u32, offset: u32) -> Result<Vec<TransferJob>> {
        let ids = self.get_history_ids(limit, offset)?;
        let mut jobs = Vec::new();
        for id in ids {
            if let Ok(Some(job)) = self.get_job(id) {
                jobs.push(job);
            }
        }
        Ok(jobs)
    }

    pub fn get_history_ids(&self, limit: u32, offset: u32) -> Result<Vec<Uuid>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare(
            "SELECT id FROM transfers ORDER BY COALESCE(started_at, finished_at, 0) DESC, rowid DESC LIMIT ?1 OFFSET ?2",
        )?;
        let id_iter = stmt.query_map(params![limit, offset], |row| {
            let id_str: String = row.get(0)?;
            Ok(id_str)
        })?;

        let mut ids = Vec::new();
        for id_res in id_iter.flatten() {
            if let Ok(id) = Uuid::parse_str(&id_res) {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = conn.prepare("SELECT value FROM settings WHERE key = ?1")?;
        let val_opt = stmt.query_row(params![key], |row| row.get::<_, String>(0));
        match val_opt {
            Ok(val) => Ok(Some(val)),
            Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn delete_job(&self, id: Uuid) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "DELETE FROM transfers WHERE id = ?1",
            params![id.to_string()],
        )?;
        conn.execute(
            "DELETE FROM transfer_files WHERE job_id = ?1",
            params![id.to_string()],
        )?;
        Ok(())
    }

    pub fn clear_history(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute(
            "DELETE FROM transfers WHERE status NOT IN ('\"Queued\"', '\"Running\"', '\"Paused\"')",
            [],
        )?;
        conn.execute(
            "DELETE FROM transfer_files WHERE job_id NOT IN (SELECT id FROM transfers)",
            [],
        )?;
        Ok(())
    }

    pub fn reset_running_jobs(&self) -> Result<()> {
        let conn = self.conn.lock().unwrap_or_else(|e| e.into_inner());
        conn.execute("UPDATE transfers SET status = '\"Paused\"' WHERE status IN ('\"Running\"', '\"Paused\"')", [])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{FileStatus, JobStatus, TransferFile, TransferJob};

    #[test]
    fn test_db_settings() {
        let temp_dir = std::env::temp_dir();
        let db_path = temp_dir.join(format!("copytej_test_settings_{}.db", Uuid::now_v7()));
        let db = DbManager::new(db_path.clone()).unwrap();

        assert_eq!(db.get_setting("test_key").unwrap(), None);

        db.set_setting("test_key", "test_value").unwrap();
        assert_eq!(
            db.get_setting("test_key").unwrap(),
            Some("test_value".to_string())
        );

        let _ = std::fs::remove_file(db_path);
    }

    #[test]
    fn test_db_job_operations() {
        let temp_dir = std::env::temp_dir();
        let db_path = temp_dir.join(format!("copytej_test_jobs_{}.db", Uuid::now_v7()));
        let db = DbManager::new(db_path.clone()).unwrap();

        let job_id = Uuid::now_v7();
        let file = TransferFile {
            src: "src/path/file.txt".to_string(),
            dest: "dest/path/file.txt".to_string(),
            bytes_total: 1000,
            bytes_done: 0,
            status: FileStatus::Queued,
            hash_src: None,
            hash_dest: None,
            error: None,
        };

        let job = TransferJob {
            id: job_id,
            src_paths: vec!["src/path/file.txt".to_string()],
            dest_dir: "dest/path".to_string(),
            is_move: false,
            status: JobStatus::Queued,
            files: vec![file],
            bytes_total: 1000,
            bytes_done: 0,
            speed_bps: 0,
            started_at: Some(chrono::Utc::now().timestamp()),
            finished_at: None,
        };

        db.insert_job(&job).unwrap();

        let retrieved = db.get_job(job_id).unwrap().unwrap();
        assert_eq!(retrieved.id, job_id);
        assert_eq!(retrieved.dest_dir, "dest/path");
        assert_eq!(retrieved.files.len(), 1);
        assert_eq!(retrieved.files[0].src, "src/path/file.txt");

        let active = db.get_active_jobs().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].id, job_id);

        db.update_file_progress(job_id, "src/path/file.txt", 500, FileStatus::Copying)
            .unwrap();
        db.update_job_progress(job_id, 500, 100).unwrap();

        let retrieved2 = db.get_job(job_id).unwrap().unwrap();
        assert_eq!(retrieved2.bytes_done, 500);
        assert_eq!(retrieved2.speed_bps, 100);
        assert_eq!(retrieved2.files[0].bytes_done, 500);
        assert!(matches!(retrieved2.files[0].status, FileStatus::Copying));

        db.update_file_result(
            job_id,
            "src/path/file.txt",
            FileStatus::Done,
            Some("hash1".to_string()),
            Some("hash1".to_string()),
            None,
        )
        .unwrap();
        db.update_job_status(
            job_id,
            JobStatus::Done,
            Some(chrono::Utc::now().timestamp()),
        )
        .unwrap();

        let active_after = db.get_active_jobs().unwrap();
        assert_eq!(active_after.len(), 0);

        let history = db.get_history(10, 0).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, job_id);

        let _ = std::fs::remove_file(db_path);
    }

    #[test]
    fn test_db_mark_job_started_and_summaries() {
        let temp_dir = std::env::temp_dir();
        let db_path = temp_dir.join(format!("copytej_test_summaries_{}.db", Uuid::now_v7()));
        let db = DbManager::new(db_path.clone()).unwrap();

        let job_id = Uuid::now_v7();
        let job = TransferJob {
            id: job_id,
            src_paths: vec!["a.bin".into(), "b.bin".into(), "c.bin".into()],
            dest_dir: "dest".into(),
            is_move: false,
            status: JobStatus::Queued,
            files: vec![
                TransferFile {
                    src: "a.bin".into(),
                    dest: "dest/a.bin".into(),
                    bytes_total: 100,
                    bytes_done: 100,
                    status: FileStatus::Done,
                    hash_src: None,
                    hash_dest: None,
                    error: None,
                },
                TransferFile {
                    src: "b.bin".into(),
                    dest: "dest/b.bin".into(),
                    bytes_total: 200,
                    bytes_done: 50,
                    status: FileStatus::Copying,
                    hash_src: None,
                    hash_dest: None,
                    error: None,
                },
                TransferFile {
                    src: "c.bin".into(),
                    dest: "dest/c.bin".into(),
                    bytes_total: 300,
                    bytes_done: 0,
                    status: FileStatus::Queued,
                    hash_src: None,
                    hash_dest: None,
                    error: None,
                },
            ],
            bytes_total: 600,
            bytes_done: 150,
            speed_bps: 50,
            started_at: None,
            finished_at: None,
        };

        db.insert_job(&job).unwrap();

        let ts = 1_700_000_000;
        db.mark_job_started(job_id, ts).unwrap();

        let loaded = db.get_job(job_id).unwrap().unwrap();
        assert_eq!(loaded.started_at, Some(ts));
        assert_eq!(loaded.finished_at, None);
        assert_eq!(loaded.status, JobStatus::Running);

        let active = db.get_active_job_summaries().unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].files_total, 3);
        assert_eq!(active[0].files_done, 1);
        assert_eq!(active[0].current_file.as_deref(), Some("b.bin"));

        db.update_job_status(job_id, JobStatus::Done, Some(ts + 10))
            .unwrap();

        let history = db.get_history_summaries(10, 0).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].started_at, Some(ts));
        assert_eq!(history[0].finished_at, Some(ts + 10));

        let _ = std::fs::remove_file(db_path);
    }
}
