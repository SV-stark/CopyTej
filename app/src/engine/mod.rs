pub mod conflict;
pub mod hasher;
pub mod queue;

use ahash::AHashMap as HashMap;
use bytesize::ByteSize;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::fs::{File, OpenOptions};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, SeekFrom};
use uuid::Uuid;

pub fn format_bytes(bytes: u64) -> String {
    ByteSize::b(bytes).to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum FileStatus {
    Queued,
    Copying,
    Verifying,
    Done,
    Skipped,
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum JobStatus {
    Queued,
    Running,
    Paused,
    Canceled,
    Done,
    Error(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferFile {
    pub src: String,
    pub dest: String,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub status: FileStatus,
    pub hash_src: Option<String>,
    pub hash_dest: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferJob {
    pub id: Uuid,
    pub src_paths: Vec<String>,
    pub dest_dir: String,
    pub is_move: bool,
    pub status: JobStatus,
    pub files: Vec<TransferFile>,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub speed_bps: u64,
    pub started_at: Option<i64>,
    pub finished_at: Option<i64>,
}

pub struct GlobalRateLimiter {
    pub limit_kbps: Arc<std::sync::atomic::AtomicU64>,
    state: Mutex<LimiterState>,
}

struct LimiterState {
    tokens: f64,
    last_refill: Instant,
}

impl GlobalRateLimiter {
    pub fn new(limit_kbps: Arc<std::sync::atomic::AtomicU64>) -> Self {
        Self {
            limit_kbps,
            state: Mutex::new(LimiterState {
                tokens: 0.0,
                last_refill: Instant::now(),
            }),
        }
    }

    pub async fn consume(&self, amount: usize) {
        let limit = self.limit_kbps.load(Ordering::Relaxed);
        if limit == 0 || amount == 0 {
            return;
        }

        let limit_bytes_per_sec = (limit * 1024) as f64;
        let max_tokens = limit_bytes_per_sec * 0.5;

        let sleep_dur = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let now = Instant::now();
            let elapsed = now.duration_since(state.last_refill).as_secs_f64();
            state.last_refill = now;

            state.tokens = (state.tokens + elapsed * limit_bytes_per_sec).min(max_tokens);
            state.tokens -= amount as f64;

            if state.tokens < 0.0 {
                Some(Duration::from_secs_f64(
                    (-state.tokens) / limit_bytes_per_sec,
                ))
            } else {
                None
            }
        };

        if let Some(dur) = sleep_dur {
            tokio::time::sleep(dur).await;
        }
    }

    pub fn is_unlimited(&self) -> bool {
        self.limit_kbps.load(Ordering::Relaxed) == 0
    }
}

pub struct TransferEngine {
    pub pause_flags: Arc<Mutex<HashMap<Uuid, Arc<AtomicBool>>>>,
    pub cancel_flags: Arc<Mutex<HashMap<Uuid, Arc<AtomicBool>>>>,
    pub global_speed_limit_kbps: Arc<std::sync::atomic::AtomicU64>,
    pub rate_limiter: Arc<GlobalRateLimiter>,
}

impl Default for TransferEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl TransferEngine {
    pub fn new() -> Self {
        let limit_kbps = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let rate_limiter = Arc::new(GlobalRateLimiter::new(Arc::clone(&limit_kbps)));
        Self {
            pause_flags: Arc::new(Mutex::new(HashMap::new())),
            cancel_flags: Arc::new(Mutex::new(HashMap::new())),
            global_speed_limit_kbps: limit_kbps,
            rate_limiter,
        }
    }

    pub fn get_or_create_pause_flag(&self, job_id: Uuid) -> Arc<AtomicBool> {
        let mut flags = self.pause_flags.lock().unwrap_or_else(|e| e.into_inner());
        flags
            .entry(job_id)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    pub fn get_or_create_cancel_flag(&self, job_id: Uuid) -> Arc<AtomicBool> {
        let mut flags = self.cancel_flags.lock().unwrap_or_else(|e| e.into_inner());
        flags
            .entry(job_id)
            .or_insert_with(|| Arc::new(AtomicBool::new(false)))
            .clone()
    }

    pub fn pause_job(&self, job_id: Uuid) {
        self.get_or_create_pause_flag(job_id)
            .store(true, Ordering::SeqCst);
    }

    pub fn resume_job(&self, job_id: Uuid) {
        self.get_or_create_pause_flag(job_id)
            .store(false, Ordering::SeqCst);
    }

    pub fn cancel_job(&self, job_id: Uuid) {
        self.get_or_create_cancel_flag(job_id)
            .store(true, Ordering::SeqCst);
    }

    pub fn remove_job_flags(&self, job_id: Uuid) {
        self.pause_flags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&job_id);
        self.cancel_flags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&job_id);
    }
}

pub fn get_adaptive_buffer_size(file_size: u64) -> usize {
    if file_size < 1024 * 1024 {
        64 * 1024 // 64 KB for < 1 MB
    } else if file_size < 100 * 1024 * 1024 {
        256 * 1024 // 256 KB for < 100 MB
    } else if file_size < 1024 * 1024 * 1024 {
        1024 * 1024 // 1 MB for < 1 GB
    } else {
        4 * 1024 * 1024 // 4 MB for >= 1 GB
    }
}

#[cfg(windows)]
fn set_win32_attributes(path: &Path, attrs: u32) {
    use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, SetFileAttributesW};
    use windows::core::PCWSTR;

    let wide_path: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    // SAFETY: `wide_path` is guaranteed to be a null-terminated UTF-16 wide string
    // valid for the duration of the call, and SetFileAttributesW does not retain the pointer.
    unsafe {
        let _ = SetFileAttributesW(PCWSTR(wide_path.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attrs));
    }
}

#[cfg(windows)]
fn try_block_clone(src_file: &std::fs::File, dest_file: &std::fs::File, len: u64) -> bool {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::IO::DeviceIoControl;
    use windows::Win32::System::Ioctl::{DUPLICATE_EXTENTS_DATA, FSCTL_DUPLICATE_EXTENTS_TO_FILE};

    if dest_file.set_len(len).is_err() {
        return false;
    }

    let data = DUPLICATE_EXTENTS_DATA {
        FileHandle: HANDLE(src_file.as_raw_handle() as _),
        SourceFileOffset: 0,
        TargetFileOffset: 0,
        ByteCount: len as i64,
    };

    let mut bytes_returned = 0u32;
    // SAFETY: `src_file` and `dest_file` are valid open OS file handles. `DUPLICATE_EXTENTS_DATA`
    // is properly laid out in memory with the correct byte size passed, and DeviceIoControl
    // operates on the open handle without violating memory safety.
    unsafe {
        DeviceIoControl(
            HANDLE(dest_file.as_raw_handle() as _),
            FSCTL_DUPLICATE_EXTENTS_TO_FILE,
            Some(&data as *const _ as *const std::ffi::c_void),
            std::mem::size_of::<DUPLICATE_EXTENTS_DATA>() as u32,
            None,
            0,
            Some(&mut bytes_returned),
            None,
        )
        .is_ok()
    }
}

#[cfg(windows)]
pub fn atomic_rename_file(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    use windows::core::PCWSTR;

    let from_wide: Vec<u16> = from
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let to_wide: Vec<u16> = to
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    let success = unsafe {
        MoveFileExW(
            PCWSTR(from_wide.as_ptr()),
            PCWSTR(to_wide.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };

    if success.is_ok() {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(windows))]
pub fn atomic_rename_file(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::rename(from, to)
}

fn copy_times_to_handle(src_meta: &std::fs::Metadata, dest_file: &std::fs::File) {
    let mut times = std::fs::FileTimes::new();
    let mut has_times = false;
    if let Ok(modified) = src_meta.modified() {
        times = times.set_modified(modified);
        has_times = true;
    }
    if let Ok(accessed) = src_meta.accessed() {
        times = times.set_accessed(accessed);
        has_times = true;
    }
    #[cfg(windows)]
    if let Ok(created) = src_meta.created() {
        use std::os::windows::fs::FileTimesExt;
        times = times.set_created(created);
        has_times = true;
    }
    if has_times {
        let _ = dest_file.set_times(times);
    }
}

fn hash_bytes(data: &[u8], algo: hasher::HashAlgorithm) -> String {
    match algo {
        hasher::HashAlgorithm::Blake3 => blake3::hash(data).to_hex().to_string(),
        hasher::HashAlgorithm::XxHash3 => {
            format!("{:016x}", xxhash_rust::xxh3::xxh3_64(data))
        }
        hasher::HashAlgorithm::Crc32 => format!("{:08x}", crc32fast::hash(data)),
        hasher::HashAlgorithm::Md5 => format!("{:x}", md5::compute(data)),
        hasher::HashAlgorithm::Sha256 => {
            use sha2::Digest;
            sha2::Sha256::digest(data)
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect()
        }
    }
}

#[allow(clippy::too_many_arguments, clippy::collapsible_if)]
pub async fn copy_file_chunked<F>(
    src_path: &Path,
    dest_path: &Path,
    start_offset: u64,
    expected_size: Option<u64>,
    pause_flag: Arc<AtomicBool>,
    cancel_flag: Arc<AtomicBool>,
    rate_limiter: Arc<GlobalRateLimiter>,
    hash_algorithm: Option<hasher::HashAlgorithm>,
    enable_block_cloning: bool,
    enable_atomic: bool,
    progress_callback: F,
) -> crate::errors::Result<(u64, Option<String>)>
where
    F: Fn(u64) + Send + Sync + 'static,
{
    // Create destination parent directory if it does not exist
    if let Some(parent) = dest_path.parent() {
        tokio::fs::create_dir_all(parent).await.map_err(|e| {
            crate::errors::CopyError::IoWithPath {
                path: parent.to_string_lossy().to_string(),
                source: e,
            }
        })?;
    }

    let actual_write_path = if enable_atomic {
        let parent = dest_path.parent().unwrap_or_else(|| Path::new(""));
        let file_name = dest_path.file_name().unwrap_or_default().to_string_lossy();
        parent.join(format!("{}.copytej.part", file_name))
    } else {
        dest_path.to_path_buf()
    };

    let effective_start = if start_offset > 0 {
        match tokio::fs::metadata(&actual_write_path).await {
            Ok(meta) if meta.len() >= start_offset => start_offset,
            _ => 0,
        }
    } else {
        0
    };

    #[cfg(windows)]
    if enable_block_cloning && effective_start == 0 {
        if let Ok(src_meta) = std::fs::metadata(src_path) {
            let file_len = src_meta.len();
            if let Some(expected) = expected_size {
                if expected != file_len {
                    return Err(crate::errors::CopyError::SizeChanged {
                        expected,
                        actual: file_len,
                    });
                }
            }
            if let (Ok(src_std_file), Ok(dest_std_file)) = (
                std::fs::File::open(src_path),
                std::fs::OpenOptions::new()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .open(&actual_write_path),
            ) {
                if try_block_clone(&src_std_file, &dest_std_file, file_len) {
                    tracing::info!("ReFS block clone succeeded for {:?}", dest_path);
                    progress_callback(file_len);

                    let src_hash = match hash_algorithm {
                        Some(algo) => {
                            hasher::hash_file_async(src_path.to_string_lossy().to_string(), algo)
                                .await
                                .ok()
                        }
                        None => None,
                    };

                    let mut times = std::fs::FileTimes::new();
                    let mut has_times = false;
                    if let Ok(modified) = src_meta.modified() {
                        times = times.set_modified(modified);
                        has_times = true;
                    }
                    if let Ok(accessed) = src_meta.accessed() {
                        times = times.set_accessed(accessed);
                        has_times = true;
                    }
                    if let Ok(created) = src_meta.created() {
                        use std::os::windows::fs::FileTimesExt;
                        times = times.set_created(created);
                        has_times = true;
                    }
                    if has_times {
                        let _ = dest_std_file.set_times(times);
                    }
                    drop(dest_std_file);

                    let attrs = std::os::windows::fs::MetadataExt::file_attributes(&src_meta);
                    set_win32_attributes(&actual_write_path, attrs);

                    if enable_atomic && actual_write_path != dest_path {
                        atomic_rename_file(&actual_write_path, dest_path).map_err(|e| {
                            crate::errors::CopyError::IoWithPath {
                                path: dest_path.to_string_lossy().to_string(),
                                source: e,
                            }
                        })?;
                    }

                    return Ok((file_len, src_hash));
                }
            }
        }
    }

    let file_len = match std::fs::metadata(src_path) {
        Ok(m) => m.len(),
        Err(e) => {
            return Err(crate::errors::CopyError::IoWithPath {
                path: src_path.to_string_lossy().to_string(),
                source: e,
            });
        }
    };

    if let Some(expected) = expected_size {
        if expected != file_len {
            return Err(crate::errors::CopyError::SizeChanged {
                expected,
                actual: file_len,
            });
        }
    }

    // Fast path for small files (<= 256 KB) when starting fresh and unthrottled:
    // single sync read/write reusing the handle, avoiding Tokio channel & task overhead.
    const SMALL_FAST_PATH_BYTES: u64 = 256 * 1024;
    if effective_start == 0
        && file_len <= SMALL_FAST_PATH_BYTES
        && rate_limiter.is_unlimited()
        && !cancel_flag.load(Ordering::SeqCst)
        && !pause_flag.load(Ordering::SeqCst)
    {
        let src_buf = src_path.to_path_buf();
        let write_buf = actual_write_path.clone();
        let dest_buf = dest_path.to_path_buf();
        let (written, src_hash) = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            let src_meta =
                std::fs::metadata(&src_buf).map_err(|e| crate::errors::CopyError::IoWithPath {
                    path: src_buf.to_string_lossy().to_string(),
                    source: e,
                })?;
            let data =
                std::fs::read(&src_buf).map_err(|e| crate::errors::CopyError::IoWithPath {
                    path: src_buf.to_string_lossy().to_string(),
                    source: e,
                })?;
            let hash = hash_algorithm.map(|algo| hash_bytes(&data, algo));

            let mut out = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&write_buf)
                .map_err(|e| crate::errors::CopyError::IoWithPath {
                    path: write_buf.to_string_lossy().to_string(),
                    source: e,
                })?;
            out.write_all(&data)
                .map_err(|e| crate::errors::CopyError::IoWithPath {
                    path: write_buf.to_string_lossy().to_string(),
                    source: e,
                })?;
            copy_times_to_handle(&src_meta, &out);
            drop(out);

            #[cfg(windows)]
            {
                let attrs = std::os::windows::fs::MetadataExt::file_attributes(&src_meta);
                // Skip redundant SetFileAttributesW for plain FILE_ATTRIBUTE_ARCHIVE (0x20)
                if attrs != 0x20 {
                    set_win32_attributes(&write_buf, attrs);
                }
            }

            if enable_atomic && write_buf != dest_buf {
                atomic_rename_file(&write_buf, &dest_buf).map_err(|e| {
                    crate::errors::CopyError::IoWithPath {
                        path: dest_buf.to_string_lossy().to_string(),
                        source: e,
                    }
                })?;
            }
            Ok::<(u64, Option<String>), crate::errors::CopyError>((data.len() as u64, hash))
        })
        .await
        .map_err(crate::errors::CopyError::Join)??;

        progress_callback(written);
        return Ok((written, src_hash));
    }

    // Fast path for unhashed, unthrottled large files starting from 0:
    // delegates to std::fs::copy (Win32 CopyFileExW kernel-tuned copy on Windows).
    if effective_start == 0
        && hash_algorithm.is_none()
        && rate_limiter.is_unlimited()
        && !cancel_flag.load(Ordering::SeqCst)
        && !pause_flag.load(Ordering::SeqCst)
    {
        let src_buf = src_path.to_path_buf();
        let write_buf = actual_write_path.clone();
        let dest_buf = dest_path.to_path_buf();
        let written = tokio::task::spawn_blocking(move || {
            let copied = std::fs::copy(&src_buf, &write_buf).map_err(|e| {
                crate::errors::CopyError::IoWithPath {
                    path: src_buf.to_string_lossy().to_string(),
                    source: e,
                }
            })?;
            if enable_atomic && write_buf != dest_buf {
                atomic_rename_file(&write_buf, &dest_buf).map_err(|e| {
                    crate::errors::CopyError::IoWithPath {
                        path: dest_buf.to_string_lossy().to_string(),
                        source: e,
                    }
                })?;
            }
            Ok::<u64, crate::errors::CopyError>(copied)
        })
        .await
        .map_err(crate::errors::CopyError::Join)??;

        progress_callback(written);
        return Ok((written, None));
    }

    let mut src_file =
        File::open(src_path)
            .await
            .map_err(|e| crate::errors::CopyError::IoWithPath {
                path: src_path.to_string_lossy().to_string(),
                source: e,
            })?;

    let file_metadata =
        src_file
            .metadata()
            .await
            .map_err(|e| crate::errors::CopyError::IoWithPath {
                path: src_path.to_string_lossy().to_string(),
                source: e,
            })?;
    let file_len = file_metadata.len();

    // Verify source file size has not changed since the job was enqueued (especially on resume)
    if let Some(expected) = expected_size {
        if expected != file_len {
            return Err(crate::errors::CopyError::SizeChanged {
                expected,
                actual: file_len,
            });
        }
    }

    let mut dest_file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(effective_start == 0)
        .open(&actual_write_path)
        .await
        .map_err(|e| crate::errors::CopyError::IoWithPath {
            path: actual_write_path.to_string_lossy().to_string(),
            source: e,
        })?;

    // Seek if we are resuming
    if effective_start > 0 && effective_start < file_len {
        src_file
            .seek(SeekFrom::Start(effective_start))
            .await
            .map_err(|e| crate::errors::CopyError::IoWithPath {
                path: src_path.to_string_lossy().to_string(),
                source: e,
            })?;
        dest_file
            .seek(SeekFrom::Start(effective_start))
            .await
            .map_err(|e| crate::errors::CopyError::IoWithPath {
                path: actual_write_path.to_string_lossy().to_string(),
                source: e,
            })?;
    }

    let buffer_size = get_adaptive_buffer_size(file_len);
    let mut bytes_copied = effective_start;

    // Initialize streaming hasher if effective_start is 0
    let mut blake3_hasher = if effective_start == 0 {
        match hash_algorithm {
            Some(hasher::HashAlgorithm::Blake3) => Some(blake3::Hasher::new()),
            _ => None,
        }
    } else {
        None
    };

    let mut xxhash_hasher = if effective_start == 0 {
        match hash_algorithm {
            Some(hasher::HashAlgorithm::XxHash3) => Some(xxhash_rust::xxh3::Xxh3::new()),
            _ => None,
        }
    } else {
        None
    };

    let mut md5_hasher = if effective_start == 0 {
        match hash_algorithm {
            Some(hasher::HashAlgorithm::Md5) => Some(md5::Context::new()),
            _ => None,
        }
    } else {
        None
    };

    let mut sha256_hasher = if effective_start == 0 {
        match hash_algorithm {
            Some(hasher::HashAlgorithm::Sha256) => Some(sha2::Sha256::new()),
            _ => None,
        }
    } else {
        None
    };

    let mut crc32_hasher = if effective_start == 0 {
        match hash_algorithm {
            Some(hasher::HashAlgorithm::Crc32) => Some(crc32fast::Hasher::new()),
            _ => None,
        }
    } else {
        None
    };

    // Tokio Channel Double-Buffering with Buffer Pooling (zero allocations per chunk)
    let (tx_data, mut rx_data) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    let (tx_recycle, mut rx_recycle) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
    for _ in 0..4 {
        let _ = tx_recycle.try_send(vec![0u8; buffer_size]);
    }

    let mut reader_src_file = src_file;
    let reader_cancel_flag = Arc::clone(&cancel_flag);
    let reader_pause_flag = Arc::clone(&pause_flag);
    let reader_src_path_str = src_path.to_string_lossy().to_string();

    let read_task = tokio::spawn(async move {
        let mut read_bytes_copied = effective_start;
        while read_bytes_copied < file_len {
            if reader_cancel_flag.load(Ordering::SeqCst) {
                return Err(crate::errors::CopyError::Cancelled);
            }
            if reader_pause_flag.load(Ordering::SeqCst) {
                return Err(crate::errors::CopyError::Paused);
            }

            let to_read = std::cmp::min(buffer_size as u64, file_len - read_bytes_copied) as usize;
            let mut read_buf = match rx_recycle.try_recv() {
                Ok(mut b) => {
                    b.resize(to_read, 0);
                    b
                }
                Err(_) => vec![0u8; to_read],
            };

            match reader_src_file.read_exact(&mut read_buf).await {
                Ok(_) => {
                    read_bytes_copied += to_read as u64;
                    if tx_data.send(read_buf).await.is_err() {
                        break;
                    }
                }
                Err(e) => {
                    return Err(crate::errors::CopyError::IoWithPath {
                        path: reader_src_path_str,
                        source: e,
                    });
                }
            }
        }
        Ok(())
    });

    while let Some(chunk) = rx_data.recv().await {
        if cancel_flag.load(Ordering::SeqCst) {
            read_task.abort();
            drop(dest_file);
            if enable_atomic && actual_write_path != dest_path {
                let _ = tokio::fs::remove_file(&actual_write_path).await;
            }
            return Err(crate::errors::CopyError::Cancelled);
        }
        if pause_flag.load(Ordering::SeqCst) {
            read_task.abort();
            let _ = dest_file.flush().await;
            return Err(crate::errors::CopyError::Paused);
        }

        dest_file
            .write_all(&chunk)
            .await
            .map_err(|e| crate::errors::CopyError::IoWithPath {
                path: dest_path.to_string_lossy().to_string(),
                source: e,
            })?;

        let read_bytes = chunk.len();
        if read_bytes > 0 {
            if let Some(ref mut hasher) = blake3_hasher {
                hasher.update_rayon(&chunk);
            }
            if let Some(ref mut hasher) = xxhash_hasher {
                hasher.update(&chunk);
            }
            if let Some(ref mut hasher) = md5_hasher {
                hasher.consume(&chunk);
            }
            if let Some(ref mut hasher) = sha256_hasher {
                use sha2::Digest;
                hasher.update(&chunk);
            }
            if let Some(ref mut hasher) = crc32_hasher {
                hasher.update(&chunk);
            }
        }

        bytes_copied += read_bytes as u64;
        progress_callback(read_bytes as u64);

        // Recycle chunk buffer back to the reader
        let _ = tx_recycle.try_send(chunk);

        // Dynamic Global Rate Limiting
        rate_limiter.consume(read_bytes).await;
    }

    match read_task.await {
        Ok(Ok(())) => {}
        Ok(Err(crate::errors::CopyError::Cancelled)) => {
            drop(dest_file);
            if enable_atomic && actual_write_path != dest_path {
                let _ = tokio::fs::remove_file(&actual_write_path).await;
            }
            return Err(crate::errors::CopyError::Cancelled);
        }
        Ok(Err(crate::errors::CopyError::Paused)) => {
            let _ = dest_file.flush().await;
            return Err(crate::errors::CopyError::Paused);
        }
        Ok(Err(e)) => return Err(e),
        Err(e) => return Err(crate::errors::CopyError::Join(e)),
    }

    // Finalize hash
    let src_hash = if let Some(hasher) = blake3_hasher {
        Some(hasher.finalize().to_hex().to_string())
    } else if let Some(hasher) = xxhash_hasher {
        Some(format!("{:016x}", hasher.digest()))
    } else if let Some(hasher) = md5_hasher {
        Some(format!("{:x}", hasher.finalize()))
    } else if let Some(hasher) = sha256_hasher {
        use sha2::Digest;
        Some(
            hasher
                .finalize()
                .iter()
                .map(|b| format!("{:02x}", b))
                .collect(),
        )
    } else {
        crc32_hasher.map(|hasher| format!("{:08x}", hasher.finalize()))
    };

    // Flush destination file and reuse the open handle for setting timestamps
    dest_file
        .flush()
        .await
        .map_err(|e| crate::errors::CopyError::IoWithPath {
            path: actual_write_path.to_string_lossy().to_string(),
            source: e,
        })?;
    let dest_std_file = dest_file.into_std().await;
    copy_times_to_handle(&file_metadata, &dest_std_file);
    drop(dest_std_file);

    // Try copy Windows File Attributes (Hidden, Read-Only, System, Archive)
    #[cfg(windows)]
    {
        if let Ok(meta) = std::fs::metadata(src_path) {
            let attrs = std::os::windows::fs::MetadataExt::file_attributes(&meta);
            set_win32_attributes(&actual_write_path, attrs);
        }
    }

    if enable_atomic && actual_write_path != dest_path {
        atomic_rename_file(&actual_write_path, dest_path).map_err(|e| {
            crate::errors::CopyError::IoWithPath {
                path: dest_path.to_string_lossy().to_string(),
                source: e,
            }
        })?;
    }

    Ok((bytes_copied, src_hash))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn test_buffer_sizing() {
        assert_eq!(get_adaptive_buffer_size(500 * 1024), 64 * 1024);
        assert_eq!(get_adaptive_buffer_size(50 * 1024 * 1024), 256 * 1024);
        assert_eq!(get_adaptive_buffer_size(500 * 1024 * 1024), 1024 * 1024);
        assert_eq!(
            get_adaptive_buffer_size(2 * 1024 * 1024 * 1024),
            4 * 1024 * 1024
        );
    }

    #[tokio::test]
    async fn test_copy_file_chunked_success() {
        let temp_dir = std::env::temp_dir();
        let src_path = temp_dir.join(format!("copytej_src_{}.txt", uuid::Uuid::now_v7()));
        let dest_path = temp_dir.join(format!("copytej_dest_{}.txt", uuid::Uuid::now_v7()));

        {
            let mut file = std::fs::File::create(&src_path).unwrap();
            file.write_all(
                b"Hello World from CopyTej! This is a test file for streaming hashing and copying.",
            )
            .unwrap();
        }

        let pause = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let limit = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let rate_limiter = Arc::new(GlobalRateLimiter::new(limit));

        let res = copy_file_chunked(
            &src_path,
            &dest_path,
            0,
            None,
            pause.clone(),
            cancel.clone(),
            rate_limiter,
            Some(hasher::HashAlgorithm::Blake3),
            true,
            true,
            |_| {},
        )
        .await;

        assert!(res.is_ok());
        let (bytes, hash_opt) = res.unwrap();
        assert_eq!(bytes, 80);
        assert!(hash_opt.is_some());

        let dest_content = std::fs::read_to_string(&dest_path).unwrap();
        assert_eq!(
            dest_content,
            "Hello World from CopyTej! This is a test file for streaming hashing and copying."
        );

        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&dest_path);
    }

    #[tokio::test]
    async fn test_rate_limiter_does_not_livelock_on_large_chunk() {
        let limit = Arc::new(std::sync::atomic::AtomicU64::new(100)); // 100 KB/s -> max_tokens = 50 KB
        let rate_limiter = GlobalRateLimiter::new(limit);

        // 128 KB chunk > max_tokens (50 KB); previously livelocked forever
        let res =
            tokio::time::timeout(Duration::from_secs(3), rate_limiter.consume(128 * 1024)).await;
        assert!(
            res.is_ok(),
            "rate_limiter.consume livelocked on chunk larger than max_tokens"
        );
    }

    #[tokio::test]
    async fn test_atomic_pause_and_resume_completes_intact() {
        let temp_dir = std::env::temp_dir();
        let src_path = temp_dir.join(format!("copytej_resume_src_{}.bin", uuid::Uuid::now_v7()));
        let dest_path = temp_dir.join(format!("copytej_resume_dest_{}.bin", uuid::Uuid::now_v7()));
        let part_path = temp_dir.join(format!(
            "{}.copytej.part",
            dest_path.file_name().unwrap().to_string_lossy()
        ));

        let payload: Vec<u8> = (0..(256 * 1024)).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src_path, &payload).unwrap();

        // Simulate a paused partial `.copytej.part` containing the first 64 KB
        std::fs::write(&part_path, &payload[..64 * 1024]).unwrap();

        let pause = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        let limit = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let rate_limiter = Arc::new(GlobalRateLimiter::new(limit));

        let res = copy_file_chunked(
            &src_path,
            &dest_path,
            64 * 1024,
            Some(payload.len() as u64),
            pause,
            cancel,
            rate_limiter,
            None,
            false,
            true,
            |_| {},
        )
        .await;

        assert!(res.is_ok(), "resume failed: {:?}", res.err());
        assert!(
            !part_path.exists(),
            ".copytej.part should be renamed away on completion"
        );
        assert_eq!(std::fs::read(&dest_path).unwrap(), payload);

        let _ = std::fs::remove_file(&src_path);
        let _ = std::fs::remove_file(&dest_path);
    }

    #[tokio::test]
    async fn test_atomic_cancel_cleans_up_part_file() {
        let temp_dir = std::env::temp_dir();
        let src_path = temp_dir.join(format!("copytej_cancel_src_{}.bin", uuid::Uuid::now_v7()));
        let dest_path = temp_dir.join(format!("copytej_cancel_dest_{}.bin", uuid::Uuid::now_v7()));
        let part_path = temp_dir.join(format!(
            "{}.copytej.part",
            dest_path.file_name().unwrap().to_string_lossy()
        ));

        let payload = vec![42u8; 512 * 1024];
        std::fs::write(&src_path, &payload).unwrap();

        let pause = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(true));
        let limit = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let rate_limiter = Arc::new(GlobalRateLimiter::new(limit));

        let res = copy_file_chunked(
            &src_path,
            &dest_path,
            0,
            Some(payload.len() as u64),
            pause,
            cancel,
            rate_limiter,
            None,
            false,
            true,
            |_| {},
        )
        .await;

        assert!(matches!(res, Err(crate::errors::CopyError::Cancelled)));
        assert!(
            !part_path.exists(),
            ".copytej.part must be cleaned up on cancel"
        );
        assert!(
            !dest_path.exists(),
            "dest_path must not be created on cancel"
        );

        let _ = std::fs::remove_file(&src_path);
    }
}
