//! App settings: `ngplus-settings.toml` next to the exe (portable), falling
//! back to `%LOCALAPPDATA%\NewGamePlus` when that folder isn't writable.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;

pub const FILE_NAME: &str = "ngplus-settings.toml";

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Check GitHub for a newer version at startup (at most once a day).
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// Also offer pre-releases. `None` = automatic (yes while on a 0.x version).
    pub include_prereleases: Option<bool>,
    /// RFC 3339 time of the last update check.
    pub last_update_check: Option<String>,
    /// Path of the selected profile; `None` = built-in default.
    pub profile_path: Option<String>,
    /// Name of a built-in profile to use when `profile_path` is not set.
    pub profile_builtin: Option<String>,
    /// Last backup folder used.
    pub last_backup: Option<String>,
    /// Folders added with "Add folder", backed up on top of the profile's.
    pub extra_folders: Vec<crate::profile::FolderSpec>,
    /// What the user unticked in Before reset, so it stays unticked.
    pub left_out: LeftOut,
}

/// Items left out of the backup on purpose.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeftOut {
    /// winget IDs.
    pub apps: Vec<String>,
    /// Game names as Ludusavi shows them.
    pub saves: Vec<String>,
    /// Setting IDs from data/tweaks.toml.
    pub settings: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            check_for_updates: true,
            include_prereleases: None,
            last_update_check: None,
            profile_path: None,
            profile_builtin: None,
            last_backup: None,
            extra_folders: Vec::new(),
            left_out: LeftOut::default(),
        }
    }
}

impl Settings {
    /// Where settings are read from and written to.
    pub fn path() -> PathBuf {
        if let Some(exe) = crate::paths::exe_dir() {
            let portable = exe.join(FILE_NAME);
            if portable.is_file() || dir_is_writable(&exe) {
                return portable;
            }
        }
        crate::paths::local_data_dir()
            .map(|d| d.join(FILE_NAME))
            .unwrap_or_else(|_| PathBuf::from(FILE_NAME))
    }

    /// Loads settings; a missing or broken file gives defaults.
    pub fn load() -> Settings {
        let path = Settings::path();
        match crate::error::read_toml(&path) {
            Ok(s) => s,
            Err(e) => {
                if path.exists() {
                    tracing::warn!(%e, "settings file unreadable, using defaults");
                }
                Settings::default()
            }
        }
    }

    pub fn save(&self) -> Result<()> {
        crate::error::write_toml(Settings::path(), self)
    }

    /// Whether pre-releases should be offered by the updater.
    pub fn wants_prereleases(&self) -> bool {
        self.include_prereleases
            .unwrap_or_else(|| semver::Version::parse(crate::VERSION).is_ok_and(|v| v.major == 0))
    }

    /// Makes `entry` the profile in use.
    pub fn select_profile(&mut self, entry: &crate::profile::ProfileEntry) {
        match &entry.path {
            Some(path) => {
                self.profile_path = Some(path.display().to_string());
                self.profile_builtin = None;
            }
            None => {
                self.profile_path = None;
                self.profile_builtin = crate::profile::BUILT_IN
                    .iter()
                    .find(|(_, text)| {
                        crate::profile::Profile::from_toml(text)
                            .is_ok_and(|p| p.name == entry.profile.name)
                    })
                    .map(|(key, _)| key.to_string());
            }
        }
    }

    /// The selected profile, falling back to the built-in default.
    pub fn load_profile(&self) -> crate::profile::Profile {
        if let Some(path) = &self.profile_path {
            match crate::profile::Profile::load(std::path::Path::new(path)) {
                Ok(p) => return p,
                Err(e) => tracing::warn!(%e, "selected profile unreadable, using default"),
            }
        }
        if let Some(name) = &self.profile_builtin
            && let Some((_, text)) = crate::profile::BUILT_IN.iter().find(|(n, _)| n == name)
            && let Ok(p) = crate::profile::Profile::from_toml(text)
        {
            return p;
        }
        crate::profile::Profile::built_in_default()
    }
}

fn dir_is_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".ngplus-write-test");
    let ok = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_partial_files() {
        let s: Settings = toml::from_str(r"last_backup = 'D:\NewGamePlus'").unwrap();
        assert!(s.check_for_updates);
        assert_eq!(s.last_backup.as_deref(), Some(r"D:\NewGamePlus"));
    }

    #[test]
    fn prerelease_choice() {
        let mut s = Settings {
            include_prereleases: Some(false),
            ..Settings::default()
        };
        assert!(!s.wants_prereleases());
        s.include_prereleases = Some(true);
        assert!(s.wants_prereleases());
    }
}
