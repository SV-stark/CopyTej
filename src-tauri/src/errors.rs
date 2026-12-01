use thiserror::Error;

#[derive(Error, Debug)]
pub enum CopyError {
    #[error("Source file does not exist: {0}")]
    NotFound(String),

    #[error("I/O error for '{path}': {source}")]
    IoWithPath {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Checksum mismatch for '{path}': expected {expected}, got {actual}")]
    ChecksumMismatch {
        path: String,
        expected: String,
        actual: String,
    },

    #[error("Source file size changed from {expected} to {actual} bytes during transfer")]
    SizeChanged { expected: u64, actual: u64 },

    #[error("Database error: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("Serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("UUID parse error: {0}")]
    Uuid(#[from] uuid::Error),

    #[error("Task join error: {0}")]
    Join(#[from] tokio::task::JoinError),

    #[error("Operation cancelled")]
    Cancelled,

    #[error("Operation paused")]
    Paused,

    #[error("Insufficient disk space: available {available} bytes, required {required} bytes")]
    InsufficientSpace { available: u64, required: u64 },

    #[error("Directory scan error: {0}")]
    Jwalk(String),

    #[error("Conflict channel error: {0}")]
    Conflict(String),

    #[error("{0}")]
    Custom(String),
}

pub type Result<T> = std::result::Result<T, CopyError>;

impl From<String> for CopyError {
    fn from(s: String) -> Self {
        CopyError::Custom(s)
    }
}

impl From<&str> for CopyError {
    fn from(s: &str) -> Self {
        CopyError::Custom(s.to_string())
    }
}
