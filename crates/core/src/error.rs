//! Error type shared by everything in `ngplus-core`.

use std::path::{Path, PathBuf};

/// Result alias used across the core crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong in core logic. Messages are written for
/// people: they end up in the UI and in the log.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },

    #[error("could not read {path}: {message}")]
    Parse { path: String, message: String },

    #[error("could not run {program}: {message}")]
    Command { program: String, message: String },

    #[error("{0} is not installed")]
    NotInstalled(String),

    #[error("cancelled")]
    Cancelled,

    #[error("{0}")]
    Message(String),
}

impl Error {
    /// Shorthand for an [`Error::Io`] with the path that failed.
    pub fn io(action: &'static str, path: impl AsRef<Path>, source: std::io::Error) -> Self {
        Error::Io {
            action,
            path: path.as_ref().to_path_buf(),
            source,
        }
    }

    /// Shorthand for an [`Error::Parse`].
    pub fn parse(path: impl std::fmt::Display, message: impl std::fmt::Display) -> Self {
        Error::Parse {
            path: path.to_string(),
            message: message.to_string(),
        }
    }

    /// Shorthand for an [`Error::Message`].
    pub fn msg(message: impl Into<String>) -> Self {
        Error::Message(message.into())
    }
}

/// Reads a whole text file, with the path in the error.
pub fn read_to_string(path: impl AsRef<Path>) -> Result<String> {
    let path = path.as_ref();
    std::fs::read_to_string(path).map_err(|e| Error::io("could not read", path, e))
}

/// Writes a whole text file (creating parent folders), with the path in the error.
pub fn write_string(path: impl AsRef<Path>, contents: &str) -> Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        create_dir_all(parent)?;
    }
    std::fs::write(path, contents).map_err(|e| Error::io("could not write", path, e))
}

/// Creates a folder and its parents, with the path in the error.
pub fn create_dir_all(path: impl AsRef<Path>) -> Result<()> {
    let path = path.as_ref();
    std::fs::create_dir_all(path).map_err(|e| Error::io("could not create folder", path, e))
}

/// Reads and parses a TOML file.
pub fn read_toml<T: serde::de::DeserializeOwned>(path: impl AsRef<Path>) -> Result<T> {
    let path = path.as_ref();
    let text = read_to_string(path)?;
    toml::from_str(&text).map_err(|e| Error::parse(path.display(), e))
}

/// Serializes and writes a TOML file.
pub fn write_toml<T: serde::Serialize>(path: impl AsRef<Path>, value: &T) -> Result<()> {
    let text = toml::to_string_pretty(value).map_err(|e| Error::msg(e.to_string()))?;
    write_string(path, &text)
}
