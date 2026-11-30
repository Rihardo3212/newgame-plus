//! Builds the list of steps for a backup or a restore, from the profile and
//! the user's choices. Used by both the app and the command line.

use std::path::PathBuf;

use crate::backup_dir::{BackupDir, plural};
use crate::error::Result;
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::profile::Profile;

/// What a backup or restore covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Part {
    RestorePoint,
    Apps,
    Saves,
    Folders,
    Settings,
    Drivers,
    Debloat,
    Snapshot,
}

impl Part {
    pub fn key(self) -> &'static str {
        match self {
            Part::RestorePoint => "restore-point",
            Part::Apps => "apps",
            Part::Saves => "saves",
            Part::Folders => "folders",
            Part::Settings => "settings",
            Part::Drivers => "drivers",
            Part::Debloat => "debloat",
            Part::Snapshot => "snapshot",
        }
    }

    pub fn from_key(key: &str) -> Option<Part> {
        [
            Part::RestorePoint,
            Part::Apps,
            Part::Saves,
            Part::Folders,
            Part::Settings,
            Part::Drivers,
            Part::Debloat,
            Part::Snapshot,
        ]
        .into_iter()
        .find(|p| p.key().eq_ignore_ascii_case(key.trim()))
    }

    /// Parts that exist in this version of the app.
    pub fn available(self) -> bool {
        matches!(
            self,
            Part::Apps
                | Part::Saves
                | Part::Folders
                | Part::Settings
                | Part::Drivers
                | Part::Debloat
                | Part::Snapshot
        )
    }
}

/// Last step of every backup: writes the profile and manifest, and copies
/// `ngplus.exe` into the backup so it can be started from there after the reset.
pub struct FinishBackup {
    backup: BackupDir,
    profile: Profile,
}

impl FinishBackup {
    pub fn new(backup: BackupDir, profile: Profile) -> Self {
        FinishBackup { backup, profile }
    }

    fn exe_target(&self) -> PathBuf {
        self.backup.root().join("ngplus.exe")
    }
}

impl Step for FinishBackup {
    fn title(&self) -> String {
        "Finish backup".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        Ok(Preview {
            summary: "Copy NewGame+ into the backup".into(),
            items: vec![
                PreviewItem::new(
                    ItemKind::Add,
                    "ngplus.exe",
                    format!("copied to {}", self.exe_target().display()),
                ),
                PreviewItem::new(
                    ItemKind::Add,
                    "Profile",
                    format!("\"{}\"", self.profile.name),
                ),
            ],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        self.profile.save(&self.backup.profile())?;
        let mut manifest = self.backup.manifest_or_new();
        manifest.touch();
        self.backup.write_manifest(&manifest)?;

        let target = self.exe_target();
        match std::env::current_exe() {
            Ok(exe) if !same_file(&exe, &target) => match std::fs::copy(&exe, &target) {
                Ok(_) => ctx.log(format!("copied ngplus.exe to {}", target.display())),
                Err(e) => ctx.log(format!("could not copy ngplus.exe: {e}")),
            },
            _ => {}
        }

        let mut settings = crate::settings::Settings::load();
        settings.last_backup = Some(self.backup.root().display().to_string());
        if let Err(e) = settings.save() {
            ctx.log(format!("could not save settings: {e}"));
        }
        Ok(StepReport::new(format!(
            "Backup ready in {}",
            self.backup.root().display()
        )))
    }
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Options for [`backup_steps`].
#[derive(Debug, Clone)]
pub struct BackupOptions {
    pub backup: BackupDir,
    pub profile: Profile,
    pub parts: Vec<Part>,
}

/// Steps for "Before reset", in order.
pub fn backup_steps(opts: &BackupOptions) -> Vec<Box<dyn Step>> {
    let mut steps: Vec<Box<dyn Step>> = Vec::new();
    if opts.parts.contains(&Part::Apps) {
        steps.push(Box::new(crate::apps::AppsBackup::new(
            opts.backup.clone(),
            opts.profile.apps.skip.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) && opts.profile.saves.enabled {
        steps.push(Box::new(crate::saves::SavesBackup::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) {
        steps.push(Box::new(crate::launchers::LaunchersBackup::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Folders) && !opts.profile.folders.is_empty() {
        steps.push(Box::new(crate::folders::FoldersBackup::new(
            opts.backup.clone(),
            opts.profile.folders.clone(),
        )));
    }
    if opts.parts.contains(&Part::Settings) {
        steps.push(Box::new(crate::tweaks::SettingsBackup::new(
            opts.backup.clone(),
        )));
    }
    steps.push(Box::new(FinishBackup::new(
        opts.backup.clone(),
        opts.profile.clone(),
    )));
    steps
}

/// Options for [`restore_steps`].
#[derive(Debug, Clone)]
pub struct RestoreOptions {
    pub backup: BackupDir,
    pub profile: Profile,
    pub parts: Vec<Part>,
    /// winget IDs to leave out (unticked by the user).
    pub skip_apps: Vec<String>,
    /// Folder names to leave out.
    pub skip_folders: Vec<String>,
    /// What to do with files that already exist and differ.
    pub conflict: crate::folders::Conflict,
    /// Debloat & Optimize choices; `None` uses the profile's preset.
    pub optimize: Option<crate::optimize::OptimizeChoice>,
}

impl RestoreOptions {
    pub fn new(backup: BackupDir, profile: Profile, parts: Vec<Part>) -> Self {
        RestoreOptions {
            backup,
            profile,
            parts,
            skip_apps: Vec::new(),
            skip_folders: Vec::new(),
            conflict: Default::default(),
            optimize: None,
        }
    }
}

/// Steps for "After reset": apps → saves → folders → settings → driver
/// suggestions → restore point → debloat. The restore point sits right before Debloat & Optimize
/// (the only part that changes Windows itself), so if it fails only that part
/// is skipped.
pub fn restore_steps(opts: &RestoreOptions) -> Result<Vec<Box<dyn Step>>> {
    let mut steps: Vec<Box<dyn Step>> = Vec::new();
    if opts.parts.contains(&Part::Apps) {
        let saved = crate::apps::read_saved(&opts.backup)?;
        let mut skip = opts.profile.apps.skip.clone();
        skip.extend(opts.skip_apps.iter().cloned());
        let list = crate::apps::plan_install(&saved.apps, &opts.profile.apps.extra, &skip);
        steps.push(Box::new(crate::apps::AppsRestore::new(list, saved.manual)));
    }
    if opts.parts.contains(&Part::Saves) && crate::saves::SavesRestore::has_saves(&opts.backup) {
        steps.push(Box::new(crate::saves::SavesRestore::new(
            opts.backup.clone(),
        )));
    }
    if opts.parts.contains(&Part::Saves) && crate::launchers::has_data(&opts.backup) {
        steps.push(Box::new(crate::launchers::LaunchersRestore::new(
            opts.backup.clone(),
        )?));
    }
    if opts.parts.contains(&Part::Folders)
        && let Ok(saved) = crate::folders::read_saved(&opts.backup)
    {
        let folders: Vec<_> = saved
            .folders
            .into_iter()
            .filter(|f| {
                !opts
                    .skip_folders
                    .iter()
                    .any(|s| s.eq_ignore_ascii_case(&f.name))
            })
            .collect();
        if !folders.is_empty() {
            steps.push(Box::new(crate::folders::FoldersRestore::new(
                opts.backup.clone(),
                folders,
                opts.conflict,
            )));
        }
    }
    if opts.parts.contains(&Part::Settings) {
        let ids =
            crate::tweaks::SettingsRestore::wanted_ids(&opts.backup, &opts.profile.tweaks.enable);
        if !ids.is_empty() {
            steps.push(Box::new(crate::tweaks::SettingsRestore::new(ids)?));
        }
    }
    if opts.parts.contains(&Part::Drivers) {
        steps.push(Box::new(crate::drivers::DriverApps::new()));
        steps.push(Box::new(crate::drivers::DriverSuggestions::new()));
    }
    if opts.parts.contains(&Part::Debloat) {
        let choice = match &opts.optimize {
            Some(c) => c.clone(),
            None => crate::optimize::OptimizeChoice::from_profile(&opts.profile.optimize),
        };
        steps.extend(choice.steps()?);
    }
    // Last: what the PC looks like freshly set up, for PC Health.
    if opts.parts.contains(&Part::Snapshot) {
        steps.push(Box::new(crate::health::SnapshotStep));
    }
    Ok(steps)
}

/// Total of a set of previews, e.g. for a summary line.
pub fn describe_parts(parts: &[Part]) -> String {
    plural(parts.len(), "part")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn part_keys_roundtrip() {
        for p in [Part::Apps, Part::Saves, Part::Debloat, Part::RestorePoint] {
            assert_eq!(Part::from_key(p.key()), Some(p));
        }
        assert_eq!(Part::from_key(" APPS "), Some(Part::Apps));
        assert_eq!(Part::from_key("nope"), None);
    }

    #[test]
    fn backup_always_ends_with_finish_step() {
        let opts = BackupOptions {
            backup: BackupDir::on_drive("Z:"),
            profile: Profile::built_in_default(),
            parts: vec![Part::Apps],
        };
        let steps = backup_steps(&opts);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].title(), "Save app list");
        assert_eq!(steps.last().unwrap().title(), "Finish backup");
    }

    #[test]
    fn restore_reads_saved_apps() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path());
        let saved = crate::apps::SavedApps {
            apps: vec![crate::apps::SavedApp {
                id: "Git.Git".into(),
                name: "Git".into(),
                source: "winget".into(),
            }],
            manual: vec![],
        };
        crate::error::write_toml(backup.apps_dir().join("apps.toml"), &saved).unwrap();
        let steps = restore_steps(&RestoreOptions::new(
            backup,
            Profile::built_in_default(),
            vec![Part::Apps],
        ))
        .unwrap();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].title(), "Reinstall apps");
    }
}
