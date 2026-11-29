//! Well-known locations used by NewGame+.

use std::ffi::OsString;
use std::path::PathBuf;

/// Folder name used under `%LOCALAPPDATA%` and on backup drives.
pub const DATA_FOLDER: &str = "NewGamePlus";

/// Errors from resolving app paths.
#[derive(Debug, thiserror::Error)]
pub enum PathError {
    /// `%LOCALAPPDATA%` is not set or empty.
    #[error("the LOCALAPPDATA environment variable is not set")]
    NoLocalAppData,
}

/// Per-user data folder: `%LOCALAPPDATA%\NewGamePlus`.
pub fn local_data_dir() -> Result<PathBuf, PathError> {
    data_dir_from(std::env::var_os("LOCALAPPDATA"))
}

/// Folder for the app's own log files: `%LOCALAPPDATA%\NewGamePlus\logs`.
pub fn log_dir() -> Result<PathBuf, PathError> {
    Ok(local_data_dir()?.join("logs"))
}

fn data_dir_from(local_app_data: Option<OsString>) -> Result<PathBuf, PathError> {
    match local_app_data {
        Some(base) if !base.is_empty() => Ok(PathBuf::from(base).join(DATA_FOLDER)),
        _ => Err(PathError::NoLocalAppData),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_under_local_app_data() {
        let dir = data_dir_from(Some(OsString::from(r"C:\Users\test\AppData\Local"))).unwrap();
        assert_eq!(
            dir,
            PathBuf::from(r"C:\Users\test\AppData\Local\NewGamePlus")
        );
    }

    #[test]
    fn missing_local_app_data_is_an_error() {
        assert!(matches!(
            data_dir_from(None),
            Err(PathError::NoLocalAppData)
        ));
        assert!(matches!(
            data_dir_from(Some(OsString::new())),
            Err(PathError::NoLocalAppData)
        ));
    }
}
