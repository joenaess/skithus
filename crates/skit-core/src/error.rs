use thiserror::Error;

pub type Result<T> = std::result::Result<T, SkitError>;

#[derive(Debug, Error)]
pub enum SkitError {
    #[error("configuration error: {0}")]
    Config(String),

    #[error("invalid identifier '{value}': {reason}")]
    InvalidIdentifier { value: String, reason: String },

    #[error("invalid git ref '{reference}': {reason}")]
    InvalidRef { reference: String, reason: String },

    #[error("flush safety guard blocked destructive action: {0}")]
    UnsafeFlush(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("git command failed: {0}")]
    Git(String),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("authentication error: {0}")]
    Auth(String),

    #[error("backup error: {0}")]
    Backup(String),

    #[error("harness error: {0}")]
    Harness(String),

    #[error("not found: {0}")]
    NotFound(String),
}
