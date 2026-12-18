use std::io;
use std::path::PathBuf;
use thiserror::Error;

/// Unified error type across the entire `agy-hud` crate.
#[derive(Debug, Error)]
pub enum HudError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },

    #[error("stdin read failed: {0}")]
    Stdin(#[source] io::Error),

    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("invalid configuration: {0}")]
    Config(String),

    #[error("command error: {0}")]
    Command(String),
}

pub type HudResult<T> = Result<T, HudError>;
