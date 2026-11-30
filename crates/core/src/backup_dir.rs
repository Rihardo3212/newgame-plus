//! The backup folder layout (`<drive>:\NewGamePlus\...`) and its manifest.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// Name of the backup folder on a drive.
pub const FOLDER: &str = "NewGamePlus";

/// Paths inside a backup folder. See PLAN.md section 4.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupDir {
    root: PathBuf,
}

impl BackupDir {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        BackupDir { root: root.into() }
    }

    /// `D:` → `D:\NewGamePlus`
    pub fn on_drive(letter: &str) -> Self {
        let letter = letter.trim_end_matches(['\\', '/']);
        BackupDir::new(format!(r"{letter}\{FOLDER}"))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn manifest(&self) -> PathBuf {
        self.root.join("manifest.toml")
    }
    pub fn profile(&self) -> PathBuf {
        self.root.join("profile.toml")
    }
    pub fn apps_dir(&self) -> PathBuf {
        self.root.join("apps")
    }
    pub fn winget_json(&self) -> PathBuf {
        self.apps_dir().join("winget.json")
    }
    pub fn manual_txt(&self) -> PathBuf {
        self.apps_dir().join("manual.txt")
    }
    pub fn saves_dir(&self) -> PathBuf {
        self.root.join("saves")
    }
    pub fn launchers_dir(&self) -> PathBuf {
        self.root.join("launchers")
    }
    pub fn folders_dir(&self) -> PathBuf {
        self.root.join("folders")
    }
    pub fn settings_dir(&self) -> PathBuf {
        self.root.join("settings")
    }
    /// Settings found on the old PC, to re-apply after the reset.
    pub fn tweaks_wanted(&self) -> PathBuf {
        self.settings_dir().join("tweaks-wanted.toml")
    }
    pub fn tools_dir(&self) -> PathBuf {
        self.root.join("tools")
    }
    pub fn snapshots_dir(&self) -> PathBuf {
        self.root.join("snapshots")
    }
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// A new log file for a job, e.g. `logs\2026-11-29_1530_backup.log`.
    pub fn new_log_file(&self, job: &str) -> PathBuf {
        let stamp = chrono::Local::now().format("%Y-%m-%d_%H%M%S");
        self.logs_dir().join(format!("{stamp}_{job}.log"))
    }

    pub fn exists(&self) -> bool {
        self.manifest().is_file()
    }

    pub fn read_manifest(&self) -> Result<Manifest> {
        crate::error::read_toml(self.manifest())
    }

    pub fn write_manifest(&self, manifest: &Manifest) -> Result<()> {
        crate::error::write_toml(self.manifest(), manifest)
    }

    /// Reads the manifest, or starts a new one for this PC.
    pub fn manifest_or_new(&self) -> Manifest {
        self.read_manifest()
            .unwrap_or_else(|_| Manifest::new_for_this_pc())
    }
}

/// `manifest.toml`: what a backup contains.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub created: String,
    pub updated: String,
    pub pc_name: String,
    pub windows: String,
    pub windows_build: u32,
    pub ngplus_version: String,
    pub apps: Option<usize>,
    pub manual_apps: Option<usize>,
    pub games: Option<usize>,
    pub saves_bytes: Option<u64>,
    pub folders: Vec<String>,
    pub folders_bytes: Option<u64>,
    pub settings: Option<usize>,
}

impl Default for Manifest {
    fn default() -> Self {
        Manifest {
            created: String::new(),
            updated: String::new(),
            pc_name: String::new(),
            windows: String::new(),
            windows_build: 0,
            ngplus_version: crate::VERSION.into(),
            apps: None,
            manual_apps: None,
            games: None,
            saves_bytes: None,
            folders: Vec::new(),
            folders_bytes: None,
            settings: None,
        }
    }
}

impl Manifest {
    pub fn new_for_this_pc() -> Manifest {
        let version = crate::system::windows_version();
        let now = chrono::Local::now().to_rfc3339();
        Manifest {
            created: now.clone(),
            updated: now,
            pc_name: crate::system::computer_name(),
            windows: version.describe(),
            windows_build: version.build,
            ..Default::default()
        }
    }

    pub fn touch(&mut self) {
        self.updated = chrono::Local::now().to_rfc3339();
        self.ngplus_version = crate::VERSION.into();
    }

    /// When the backup was last written.
    pub fn updated_at(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        chrono::DateTime::parse_from_rfc3339(&self.updated).ok()
    }

    /// "42 apps, 17 games, 2 folders, 6 settings"
    pub fn contents_summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(n) = self.apps {
            parts.push(plural(n, "app"));
        }
        if let Some(n) = self.games {
            parts.push(plural(n, "game"));
        }
        if !self.folders.is_empty() {
            parts.push(plural(self.folders.len(), "folder"));
        }
        if let Some(n) = self.settings {
            parts.push(plural(n, "setting"));
        }
        if parts.is_empty() {
            "empty".into()
        } else {
            parts.join(", ")
        }
    }

    /// Total size of saves and folders.
    pub fn total_bytes(&self) -> u64 {
        self.saves_bytes.unwrap_or(0) + self.folders_bytes.unwrap_or(0)
    }
}

/// "1 app" / "3 apps"
pub fn plural(n: usize, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// "2 days ago", "just now"
pub fn ago(when: chrono::DateTime<chrono::FixedOffset>) -> String {
    let secs = (chrono::Local::now().fixed_offset() - when)
        .num_seconds()
        .max(0);
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} ago", plural((secs / 60) as usize, "minute")),
        3600..86400 => format!("{} ago", plural((secs / 3600) as usize, "hour")),
        _ => format!("{} ago", plural((secs / 86400) as usize, "day")),
    }
}

/// A backup found on disk.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundBackup {
    pub dir: BackupDir,
    pub manifest: Manifest,
}

/// Looks for `X:\NewGamePlus\manifest.toml` on every drive, plus the folder the
/// exe runs from (when it's started from inside a backup).
pub fn find_backups() -> Vec<FoundBackup> {
    let mut candidates: Vec<BackupDir> = ('A'..='Z')
        .map(|l| BackupDir::on_drive(&format!("{l}:")))
        .collect();
    if let Some(exe) = crate::paths::exe_dir() {
        candidates.insert(0, BackupDir::new(exe.clone()));
        candidates.insert(1, BackupDir::new(exe.join(FOLDER)));
    }
    let mut found: Vec<FoundBackup> = Vec::new();
    for dir in candidates {
        if found.iter().any(|f| same_path(f.dir.root(), dir.root())) {
            continue;
        }
        if let Ok(manifest) = dir.read_manifest() {
            found.push(FoundBackup { dir, manifest });
        }
    }
    found.sort_by(|a, b| b.manifest.updated.cmp(&a.manifest.updated));
    found
}

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Checks that a backup location is allowed (not the Windows drive).
pub fn check_location(dir: &BackupDir) -> Result<()> {
    if crate::paths::is_on_windows_drive(dir.root()) {
        return Err(Error::msg(format!(
            "The backup can't go on {}: that's the drive Windows is on, and a reset wipes it. \
             Pick another drive or a USB stick.",
            crate::paths::windows_drive()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_matches_plan() {
        let b = BackupDir::on_drive("D:");
        assert_eq!(b.root(), Path::new(r"D:\NewGamePlus"));
        assert_eq!(
            b.winget_json(),
            Path::new(r"D:\NewGamePlus\apps\winget.json")
        );
        assert_eq!(b.tools_dir(), Path::new(r"D:\NewGamePlus\tools"));
        assert_eq!(
            BackupDir::on_drive(r"E:\").root(),
            Path::new(r"E:\NewGamePlus")
        );
    }

    #[test]
    fn manifest_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let b = BackupDir::new(dir.path());
        assert!(!b.exists());
        let mut m = Manifest::new_for_this_pc();
        m.apps = Some(42);
        m.games = Some(1);
        m.folders = vec!["Documents".into(), "Pictures".into()];
        b.write_manifest(&m).unwrap();
        assert!(b.exists());
        let back = b.read_manifest().unwrap();
        assert_eq!(back, m);
        assert_eq!(back.contents_summary(), "42 apps, 1 game, 2 folders");
    }

    #[test]
    fn windows_drive_is_refused() {
        let windows = crate::paths::windows_drive();
        assert!(check_location(&BackupDir::on_drive(&windows)).is_err());
        let other = if windows == "Z:" { "Y:" } else { "Z:" };
        assert!(check_location(&BackupDir::on_drive(other)).is_ok());
    }
}
