//! Profiles: shareable TOML files that say what to back up and restore.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// The built-in default profile (`profiles/default.toml`).
pub const DEFAULT_PROFILE: &str = include_str!("../../../profiles/default.toml");

/// Example profiles that ship with the app.
pub const BUILT_IN: [(&str, &str); 2] = [
    ("default", DEFAULT_PROFILE),
    ("gaming", include_str!("../../../profiles/gaming.toml")),
];

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    pub description: String,
    pub apps: AppsConfig,
    pub saves: SavesConfig,
    pub folders: Vec<FolderSpec>,
    pub tweaks: TweaksConfig,
    pub optimize: OptimizeConfig,
}

impl Default for Profile {
    fn default() -> Self {
        Profile {
            name: "Unnamed".into(),
            description: String::new(),
            apps: AppsConfig::default(),
            saves: SavesConfig::default(),
            folders: Vec::new(),
            tweaks: TweaksConfig::default(),
            optimize: OptimizeConfig::default(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppsConfig {
    /// Back up everything winget can see.
    #[serde(default = "yes")]
    pub use_winget_export: bool,
    /// winget IDs to always install.
    pub extra: Vec<String>,
    /// winget IDs to never reinstall.
    pub skip: Vec<String>,
}

impl Default for AppsConfig {
    fn default() -> Self {
        AppsConfig {
            use_winget_export: true,
            extra: Vec::new(),
            skip: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SavesConfig {
    #[serde(default = "yes")]
    pub enabled: bool,
}

impl Default for SavesConfig {
    fn default() -> Self {
        SavesConfig { enabled: true }
    }
}

/// A folder to back up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderSpec {
    pub name: String,
    /// Path with optional `%VAR%`s.
    pub path: String,
    /// Glob patterns relative to `path`, e.g. `**\node_modules`.
    #[serde(default)]
    pub exclude: Vec<String>,
}

impl FolderSpec {
    /// The path with environment variables expanded for this user.
    pub fn expanded_path(&self) -> PathBuf {
        PathBuf::from(crate::paths::expand_env(&self.path))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TweaksConfig {
    /// Tweak IDs to apply after the reset.
    pub enable: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OptimizeConfig {
    /// "light", "recommended" or "custom".
    pub preset: String,
    pub add: Vec<String>,
    pub remove: Vec<String>,
    pub keep_apps: Vec<String>,
}

impl Default for OptimizeConfig {
    fn default() -> Self {
        OptimizeConfig {
            preset: "recommended".into(),
            add: Vec::new(),
            remove: Vec::new(),
            keep_apps: Vec::new(),
        }
    }
}

impl Profile {
    /// Parses a profile from TOML text.
    pub fn from_toml(text: &str) -> Result<Profile> {
        toml::from_str(text).map_err(|e| Error::parse("profile", e))
    }

    /// The built-in default profile.
    pub fn built_in_default() -> Profile {
        Profile::from_toml(DEFAULT_PROFILE).expect("built-in default profile is valid")
    }

    pub fn load(path: &Path) -> Result<Profile> {
        crate::error::read_toml(path)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        crate::error::write_toml(path, self)
    }
}

/// A profile found on disk or built in.
#[derive(Debug, Clone, PartialEq)]
pub struct ProfileEntry {
    pub profile: Profile,
    /// `None` for built-in profiles.
    pub path: Option<PathBuf>,
}

/// Lists built-in profiles plus `*.toml` files in `profiles/` next to the
/// exe and in `%LOCALAPPDATA%\NewGamePlus\profiles`.
pub fn list_profiles() -> Vec<ProfileEntry> {
    let mut out: Vec<ProfileEntry> = BUILT_IN
        .iter()
        .filter_map(|(_, text)| Profile::from_toml(text).ok())
        .map(|profile| ProfileEntry {
            profile,
            path: None,
        })
        .collect();
    let mut dirs = Vec::new();
    if let Some(exe) = crate::paths::exe_dir() {
        dirs.push(exe.join("profiles"));
    }
    if let Ok(local) = crate::paths::local_data_dir() {
        dirs.push(local.join("profiles"));
    }
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("toml"))
            {
                match Profile::load(&path) {
                    Ok(profile) => out.push(ProfileEntry {
                        profile,
                        path: Some(path),
                    }),
                    Err(e) => tracing::warn!(%e, "skipping profile"),
                }
            }
        }
    }
    out
}

/// Folder where imported profiles are kept.
pub fn user_profiles_dir() -> Result<PathBuf> {
    crate::paths::local_data_dir()
        .map(|d| d.join("profiles"))
        .map_err(|e| Error::msg(e.to_string()))
}

/// Copies a profile file into the user's profiles folder and returns the new
/// path. The file is checked first; an existing profile is never
/// overwritten (the copy gets a number instead).
pub fn import_profile(source: &Path) -> Result<PathBuf> {
    import_profile_into(source, &user_profiles_dir()?)
}

pub fn import_profile_into(source: &Path, dir: &Path) -> Result<PathBuf> {
    let profile = Profile::load(source)?;
    crate::error::create_dir_all(dir)?;
    let base = safe_file_name(&profile.name);
    let target = (1..1000)
        .map(|n| {
            if n == 1 {
                dir.join(format!("{base}.toml"))
            } else {
                dir.join(format!("{base}-{n}.toml"))
            }
        })
        .find(|p| !p.exists())
        .ok_or_else(|| Error::msg("too many profiles with that name"))?;
    profile.save(&target)?;
    Ok(target)
}

/// Writes `profile` to `target` (a file the user picked) to share it.
pub fn export_profile(profile: &Profile, target: &Path) -> Result<()> {
    if let Some(parent) = target.parent() {
        crate::error::create_dir_all(parent)?;
    }
    profile.save(target)
}

fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "profile".into()
    } else {
        trimmed.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_profiles_parse() {
        for (name, text) in BUILT_IN {
            let p = Profile::from_toml(text).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert!(!p.name.is_empty());
        }
        let d = Profile::built_in_default();
        assert!(d.apps.use_winget_export);
        assert_eq!(d.optimize.preset, "recommended");
        assert!(d.folders.iter().any(|f| f.name == "Documents"));
    }

    #[test]
    fn missing_sections_use_defaults() {
        let p = Profile::from_toml("name = \"Tiny\"").unwrap();
        assert!(p.apps.use_winget_export);
        assert!(p.saves.enabled);
        assert!(p.folders.is_empty());
    }

    #[test]
    fn roundtrip_through_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.toml");
        let p = Profile::built_in_default();
        p.save(&path).unwrap();
        assert_eq!(Profile::load(&path).unwrap(), p);
    }

    #[test]
    fn file_names_are_safe() {
        assert_eq!(safe_file_name("My Gaming PC!"), "my-gaming-pc");
        assert_eq!(safe_file_name("***"), "profile");
    }

    #[test]
    fn import_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("shared.toml");
        let p = Profile::from_toml("name = \"My Setup!\"").unwrap();
        export_profile(&p, &src).unwrap();
        let store = dir.path().join("profiles");
        let first = import_profile_into(&src, &store).unwrap();
        assert!(first.ends_with("my-setup.toml"));
        let second = import_profile_into(&src, &store).unwrap();
        assert!(second.ends_with("my-setup-2.toml"));
        assert_eq!(Profile::load(&first).unwrap().name, "My Setup!");
        let bad = dir.path().join("bad.toml");
        std::fs::write(&bad, "name = [").unwrap();
        assert!(import_profile_into(&bad, &store).is_err());
    }
}
