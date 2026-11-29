//! Windows settings ("tweaks"): the catalog in `data/tweaks.toml`, detecting
//! which ones are on, applying them and undoing them exactly.
//!
//! Every apply first records what was there before in a journal
//! (`%LOCALAPPDATA%\NewGamePlus\tweaks-applied.toml`). Undo puts those values
//! back and removes registry keys the tweak created.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::registry::{Hive, RegData, Registry, WinRegistry};

const TWEAKS_DATA: &str = include_str!("../../../data/tweaks.toml");

/// When a change shows up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Restart {
    #[default]
    None,
    Explorer,
    Reboot,
}

/// One registry value a tweak sets.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TweakValue {
    pub hive: Hive,
    pub key: String,
    pub name: String,
    pub on: RegData,
    /// The Windows default. `None`: turning off removes the value.
    #[serde(default)]
    pub off: Option<RegData>,
}

/// A setting from the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tweak {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    #[serde(default)]
    pub restart: Restart,
    #[serde(default)]
    pub min_build: Option<u32>,
    #[serde(default)]
    pub max_build: Option<u32>,
    pub verified: String,
    pub values: Vec<TweakValue>,
}

/// Whether a tweak is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TweakState {
    On,
    Off,
    /// Some of its values are set, some aren't.
    Partly,
}

impl Tweak {
    pub fn applies_to(&self, build: u32) -> bool {
        self.min_build.is_none_or(|m| build >= m) && self.max_build.is_none_or(|m| build <= m)
    }

    pub fn needs_admin(&self) -> bool {
        self.values.iter().any(|v| v.hive.needs_admin())
    }

    pub fn state(&self, reg: &dyn Registry) -> Result<TweakState> {
        let mut on = 0;
        for v in &self.values {
            if reg.get(v.hive, &v.key, &v.name)?.as_ref() == Some(&v.on) {
                on += 1;
            }
        }
        Ok(match on {
            0 => TweakState::Off,
            n if n == self.values.len() => TweakState::On,
            _ => TweakState::Partly,
        })
    }

    /// "HKCU\...\Advanced: HideFileExt 1 → 0" lines for the preview.
    pub fn describe_change(&self, reg: &dyn Registry) -> String {
        self.values
            .iter()
            .map(|v| {
                let now = match reg.get(v.hive, &v.key, &v.name) {
                    Ok(Some(d)) => d.to_string(),
                    Ok(None) => "not set".into(),
                    Err(_) => "?".into(),
                };
                let name = if v.name.is_empty() {
                    "(default)"
                } else {
                    &v.name
                };
                format!("{name} {now} → {}", v.on)
            })
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// Parses a catalog file.
pub fn parse_catalog(text: &str) -> Result<Vec<Tweak>> {
    #[derive(Deserialize)]
    struct Catalog {
        tweak: Vec<Tweak>,
    }
    let catalog: Catalog = toml::from_str(text).map_err(|e| Error::parse("tweaks.toml", e))?;
    let mut ids = BTreeSet::new();
    for t in &catalog.tweak {
        if !ids.insert(t.id.as_str()) {
            return Err(Error::parse(
                "tweaks.toml",
                format!("duplicate id {}", t.id),
            ));
        }
        if t.values.is_empty() {
            return Err(Error::parse(
                "tweaks.toml",
                format!("{} has no values", t.id),
            ));
        }
    }
    Ok(catalog.tweak)
}

/// The catalog: `tweaks.toml` next to `ngplus.exe` if there is a valid one,
/// otherwise the copy built into the exe.
pub fn catalog() -> &'static [Tweak] {
    static CATALOG: OnceLock<Vec<Tweak>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        if let Some(path) = crate::paths::exe_dir().map(|d| d.join("tweaks.toml"))
            && path.is_file()
        {
            match crate::error::read_to_string(&path).and_then(|t| parse_catalog(&t)) {
                Ok(list) => {
                    tracing::info!(path = %path.display(), "using tweaks.toml next to the exe");
                    return list;
                }
                Err(e) => tracing::warn!(%e, "ignoring tweaks.toml next to the exe"),
            }
        }
        parse_catalog(TWEAKS_DATA).expect("built-in data/tweaks.toml is valid")
    })
}

pub fn find(id: &str) -> Option<&'static Tweak> {
    catalog().iter().find(|t| t.id.eq_ignore_ascii_case(id))
}

/// The running Windows build (0 if unknown).
pub fn current_build() -> u32 {
    crate::system::windows_version().build
}

// ---------------------------------------------------------------------------
// Undo journal

/// A value as it was before a tweak changed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousValue {
    pub hive: Hive,
    pub key: String,
    pub name: String,
    /// `None`: the value didn't exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<RegData>,
}

/// A registry key that didn't exist before the tweak.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreatedKey {
    pub hive: Hive,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppliedTweak {
    pub id: String,
    pub applied: String,
    pub previous: Vec<PreviousValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_keys: Vec<CreatedKey>,
}

/// What was changed, so it can be undone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    #[serde(default)]
    pub applied: Vec<AppliedTweak>,
}

impl Journal {
    /// `%LOCALAPPDATA%\NewGamePlus\tweaks-applied.toml`
    pub fn default_path() -> Result<PathBuf> {
        crate::paths::local_data_dir()
            .map(|d| d.join("tweaks-applied.toml"))
            .map_err(|e| Error::msg(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Journal> {
        if path.is_file() {
            crate::error::read_toml(path)
        } else {
            Ok(Journal::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            crate::error::create_dir_all(parent)?;
        }
        crate::error::write_toml(path, self)
    }

    pub fn get(&self, id: &str) -> Option<&AppliedTweak> {
        self.applied.iter().find(|a| a.id == id)
    }

    pub fn ids(&self) -> Vec<String> {
        self.applied.iter().map(|a| a.id.clone()).collect()
    }
}

/// `Software\A\B` → `["Software", "Software\A", "Software\A\B"]`
fn key_and_parents(key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut path = String::new();
    for part in key.trim_matches('\\').split('\\') {
        if !path.is_empty() {
            path.push('\\');
        }
        path.push_str(part);
        out.push(path.clone());
    }
    out
}

/// Turns a tweak on, recording the old values first. Applying a tweak that's
/// already in the journal keeps the original record, so undo still goes back
/// to how it was before NewGame+ touched it.
pub fn apply(reg: &mut dyn Registry, journal: &mut Journal, tweak: &Tweak) -> Result<()> {
    if journal.get(&tweak.id).is_none() {
        let mut previous = Vec::new();
        let mut created = Vec::new();
        for v in &tweak.values {
            previous.push(PreviousValue {
                hive: v.hive,
                key: v.key.clone(),
                name: v.name.clone(),
                data: reg.get(v.hive, &v.key, &v.name)?,
            });
            for k in key_and_parents(&v.key) {
                let known = created
                    .iter()
                    .any(|c: &CreatedKey| c.hive == v.hive && c.key.eq_ignore_ascii_case(&k));
                if !known && !reg.key_exists(v.hive, &k)? {
                    created.push(CreatedKey {
                        hive: v.hive,
                        key: k,
                    });
                }
            }
        }
        journal.applied.push(AppliedTweak {
            id: tweak.id.clone(),
            applied: chrono::Local::now().to_rfc3339(),
            previous,
            created_keys: created,
        });
    }
    for (i, v) in tweak.values.iter().enumerate() {
        if let Err(e) = reg.set(v.hive, &v.key, &v.name, &v.on) {
            // Put back what was already changed, then report.
            if let Some(entry) = journal.get(&tweak.id).cloned() {
                for prev in entry.previous.iter().take(i) {
                    let _ = restore_value(reg, prev);
                }
                journal.applied.retain(|a| a.id != tweak.id);
            }
            return Err(e);
        }
    }
    Ok(())
}

fn restore_value(reg: &mut dyn Registry, prev: &PreviousValue) -> Result<()> {
    match &prev.data {
        Some(d) => reg.set(prev.hive, &prev.key, &prev.name, d),
        None => reg.delete(prev.hive, &prev.key, &prev.name),
    }
}

/// Undoes a tweak from the journal. Returns false when it isn't there.
pub fn undo(reg: &mut dyn Registry, journal: &mut Journal, id: &str) -> Result<bool> {
    let Some(entry) = journal.get(id).cloned() else {
        return Ok(false);
    };
    for prev in &entry.previous {
        restore_value(reg, prev)?;
    }
    // Deepest keys first.
    let mut created = entry.created_keys.clone();
    created.sort_by_key(|c| std::cmp::Reverse(c.key.len()));
    for c in &created {
        reg.delete_key_if_empty(c.hive, &c.key)?;
    }
    journal.applied.retain(|a| a.id != id);
    Ok(true)
}

// ---------------------------------------------------------------------------
// What to carry over

/// `settings\tweaks-wanted.toml` in a backup.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Wanted {
    pub tweaks: Vec<String>,
}

pub fn read_wanted(backup: &BackupDir) -> Result<Wanted> {
    crate::error::read_toml(backup.tweaks_wanted())
}

/// Catalog tweaks that are on in `reg` and apply to `build`.
pub fn detect_on(reg: &dyn Registry, build: u32) -> Vec<&'static Tweak> {
    catalog()
        .iter()
        .filter(|t| t.applies_to(build))
        .filter(|t| matches!(t.state(reg), Ok(TweakState::On)))
        .collect()
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: notes which settings are on, to turn them on again later.
pub struct SettingsBackup {
    backup: BackupDir,
    found: Option<Vec<String>>,
}

impl SettingsBackup {
    pub fn new(backup: BackupDir) -> Self {
        SettingsBackup {
            backup,
            found: None,
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// Names of the settings found (after a preview).
    pub fn found_names(&self) -> Vec<String> {
        self.found
            .iter()
            .flatten()
            .filter_map(|id| find(id))
            .map(|t| t.name.clone())
            .collect()
    }

    fn scan(&mut self) -> &[String] {
        self.found.get_or_insert_with(|| {
            detect_on(&WinRegistry, current_build())
                .into_iter()
                .map(|t| t.id.clone())
                .collect()
        })
    }
}

impl Step for SettingsBackup {
    fn title(&self) -> String {
        "Save settings".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let found = self.scan().to_vec();
        let mut items: Vec<PreviewItem> = found
            .iter()
            .filter_map(|id| find(id))
            .map(|t| {
                PreviewItem::new(
                    ItemKind::Add,
                    &t.name,
                    "on here; turned on again after the reset",
                )
            })
            .collect();
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "No settings to carry over",
                "none of the settings NewGame+ knows are turned on here",
            ));
        }
        Ok(Preview {
            summary: format!("{} to carry over", plural(found.len(), "setting")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let found = self.scan().to_vec();
        crate::error::create_dir_all(self.backup.settings_dir())?;
        crate::error::write_toml(
            self.backup.tweaks_wanted(),
            &Wanted {
                tweaks: found.clone(),
            },
        )?;
        let mut manifest = self.backup.manifest_or_new();
        manifest.settings = Some(found.len());
        manifest.touch();
        self.backup.write_manifest(&manifest)?;
        ctx.log(format!("saved settings: {}", found.join(", ")));
        ctx.progress(1.0, "Done");
        Ok(StepReport::new(format!(
            "{} saved",
            plural(found.len(), "setting")
        )))
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// After reset (and Debloat later): turns settings on, with undo.
pub struct SettingsRestore {
    ids: Vec<String>,
    reg: Box<dyn Registry + Send>,
    journal_path: PathBuf,
    build: u32,
}

/// What the preview decided for one tweak.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    Apply(&'static Tweak),
    AlreadyOn(&'static Tweak),
    WrongBuild(&'static Tweak),
    Unknown(String),
}

impl SettingsRestore {
    /// `ids` in order, duplicates removed.
    pub fn new(ids: Vec<String>) -> Result<Self> {
        Ok(Self::with_registry(
            ids,
            Box::new(WinRegistry),
            Journal::default_path()?,
            current_build(),
        ))
    }

    pub fn with_registry(
        ids: Vec<String>,
        reg: Box<dyn Registry + Send>,
        journal_path: PathBuf,
        build: u32,
    ) -> Self {
        let mut seen = BTreeSet::new();
        let ids = ids
            .into_iter()
            .filter(|id| seen.insert(id.to_lowercase()))
            .collect();
        SettingsRestore {
            ids,
            reg,
            journal_path,
            build,
        }
    }

    /// Wanted settings from the backup plus the profile's `tweaks.enable`.
    pub fn wanted_ids(backup: &BackupDir, profile_enable: &[String]) -> Vec<String> {
        let mut ids = read_wanted(backup).map(|w| w.tweaks).unwrap_or_default();
        ids.extend(profile_enable.iter().cloned());
        ids
    }

    fn plan(&self) -> Vec<Plan> {
        self.ids
            .iter()
            .map(|id| match find(id) {
                None => Plan::Unknown(id.clone()),
                Some(t) if !t.applies_to(self.build) => Plan::WrongBuild(t),
                Some(t) if t.state(self.reg.as_ref()).ok() == Some(TweakState::On) => {
                    Plan::AlreadyOn(t)
                }
                Some(t) => Plan::Apply(t),
            })
            .collect()
    }
}

impl Step for SettingsRestore {
    fn title(&self) -> String {
        "Apply settings".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let plan = self.plan();
        let mut to_apply = 0;
        let items = plan
            .iter()
            .map(|p| match p {
                Plan::Apply(t) => {
                    to_apply += 1;
                    PreviewItem::new(
                        ItemKind::Change,
                        &t.name,
                        t.describe_change(self.reg.as_ref()),
                    )
                    .admin(t.needs_admin())
                }
                Plan::AlreadyOn(t) => PreviewItem::new(ItemKind::Info, &t.name, "already on"),
                Plan::WrongBuild(t) => PreviewItem::new(
                    ItemKind::Info,
                    &t.name,
                    "not for this Windows version; skipped",
                ),
                Plan::Unknown(id) => PreviewItem::new(
                    ItemKind::Warning,
                    id,
                    "this version of NewGame+ doesn't know this setting; skipped",
                ),
            })
            .collect();
        Ok(Preview {
            summary: format!(
                "Turn on {} · each one can be undone",
                plural(to_apply, "setting")
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let plan = self.plan();
        let mut journal = Journal::load(&self.journal_path)?;
        let (mut done, mut restart) = (0, Restart::None);
        let mut admin: Vec<&Tweak> = Vec::new();
        let mut warnings = Vec::new();
        let total = plan.len().max(1);
        for (i, p) in plan.iter().enumerate() {
            ctx.check_cancelled()?;
            let Plan::Apply(t) = p else { continue };
            ctx.progress(i as f32 / total as f32, format!("Turning on {}…", t.name));
            if t.needs_admin() && !crate::elevate::is_elevated() {
                admin.push(t);
                continue;
            }
            match apply(self.reg.as_mut(), &mut journal, t) {
                Ok(()) => {
                    ctx.log(format!("applied {}", t.id));
                    done += 1;
                    restart = restart.max_with(t.restart);
                }
                Err(e) => {
                    ctx.log(format!("{} failed: {e}", t.id));
                    warnings.push(format!("{}: {e}", t.name));
                }
            }
            // Save after each one, so undo works even if something crashes.
            journal.save(&self.journal_path)?;
        }
        if !admin.is_empty() {
            ctx.progress(0.9, "Asking Windows for admin permission…");
            let actions = admin
                .iter()
                .map(|t| crate::elevate::Action::ApplyTweak { id: t.id.clone() })
                .collect();
            match crate::elevate::run_elevated(actions, &self.journal_path) {
                Ok(result) => {
                    for r in result.results {
                        if r.ok {
                            done += 1;
                            ctx.log(format!("applied {} (admin)", r.action));
                        } else {
                            warnings.push(format!("{}: {}", r.action, r.message));
                        }
                    }
                    for t in &admin {
                        restart = restart.max_with(t.restart);
                    }
                }
                Err(e) => warnings.push(format!("Admin settings were skipped: {e}")),
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!("{} turned on", plural(done, "setting")));
        match restart {
            Restart::Explorer => report
                .warnings
                .push("Sign out and back in to see every change.".into()),
            Restart::Reboot => report.reboot_needed = true,
            Restart::None => {}
        }
        report.warnings.extend(warnings);
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Undo step

/// Puts settings back to how they were before NewGame+ changed them.
pub struct SettingsUndo {
    /// `None`: everything in the journal.
    ids: Option<Vec<String>>,
    reg: Box<dyn Registry + Send>,
    journal_path: PathBuf,
}

impl SettingsUndo {
    pub fn new(ids: Option<Vec<String>>) -> Result<Self> {
        Ok(Self::with_registry(
            ids,
            Box::new(WinRegistry),
            Journal::default_path()?,
        ))
    }

    pub fn with_registry(
        ids: Option<Vec<String>>,
        reg: Box<dyn Registry + Send>,
        journal_path: PathBuf,
    ) -> Self {
        SettingsUndo {
            ids,
            reg,
            journal_path,
        }
    }

    /// Whether anything can be undone at all.
    pub fn anything_to_undo() -> bool {
        Journal::default_path()
            .and_then(|p| Journal::load(&p))
            .map(|j| !j.applied.is_empty())
            .unwrap_or(false)
    }

    /// (entries to undo, newest first; ids that aren't in the journal)
    fn plan(&self) -> Result<(Vec<AppliedTweak>, Vec<String>)> {
        let journal = Journal::load(&self.journal_path)?;
        let mut found = Vec::new();
        let mut missing = Vec::new();
        match &self.ids {
            None => found = journal.applied.iter().rev().cloned().collect(),
            Some(ids) => {
                for id in ids {
                    match journal
                        .applied
                        .iter()
                        .find(|a| a.id.eq_ignore_ascii_case(id))
                    {
                        Some(a) if !found.iter().any(|f: &AppliedTweak| f.id == a.id) => {
                            found.push(a.clone())
                        }
                        Some(_) => {}
                        None => missing.push(id.clone()),
                    }
                }
            }
        }
        Ok((found, missing))
    }
}

fn entry_needs_admin(entry: &AppliedTweak) -> bool {
    entry.previous.iter().any(|p| p.hive.needs_admin())
}

fn entry_name(entry: &AppliedTweak) -> String {
    find(&entry.id)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| entry.id.clone())
}

impl Step for SettingsUndo {
    fn title(&self) -> String {
        "Undo settings".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let (found, missing) = self.plan()?;
        let mut items: Vec<PreviewItem> = found
            .iter()
            .map(|e| {
                let when = e.applied.get(..10).unwrap_or(&e.applied);
                PreviewItem::new(
                    ItemKind::Change,
                    entry_name(e),
                    format!("back to how it was before {when}"),
                )
                .admin(entry_needs_admin(e))
            })
            .collect();
        items.extend(missing.iter().map(|id| {
            PreviewItem::new(
                ItemKind::Info,
                id,
                "NewGame+ didn't change this one; nothing to undo",
            )
        }));
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "Nothing to undo",
                "NewGame+ hasn't changed any settings on this PC",
            ));
        }
        Ok(Preview {
            summary: format!("Undo {}", plural(found.len(), "setting")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let (found, _) = self.plan()?;
        let mut journal = Journal::load(&self.journal_path)?;
        let mut done = 0;
        let mut restart = Restart::None;
        let mut admin = Vec::new();
        let mut warnings = Vec::new();
        let total = found.len().max(1);
        for (i, entry) in found.iter().enumerate() {
            ctx.check_cancelled()?;
            ctx.progress(
                i as f32 / total as f32,
                format!("Undoing {}…", entry_name(entry)),
            );
            if entry_needs_admin(entry) && !crate::elevate::is_elevated() {
                admin.push(entry.id.clone());
                continue;
            }
            match undo(self.reg.as_mut(), &mut journal, &entry.id) {
                Ok(_) => {
                    done += 1;
                    ctx.log(format!("undid {}", entry.id));
                    if let Some(t) = find(&entry.id) {
                        restart = restart.max_with(t.restart);
                    }
                }
                Err(e) => warnings.push(format!("{}: {e}", entry_name(entry))),
            }
            journal.save(&self.journal_path)?;
        }
        if !admin.is_empty() {
            ctx.progress(0.9, "Asking Windows for admin permission…");
            let actions = admin
                .iter()
                .map(|id| crate::elevate::Action::UndoTweak { id: id.clone() })
                .collect();
            match crate::elevate::run_elevated(actions, &self.journal_path) {
                Ok(result) => {
                    for r in result.results {
                        if r.ok {
                            done += 1;
                        } else {
                            warnings.push(format!("{}: {}", r.action, r.message));
                        }
                    }
                }
                Err(e) => warnings.push(format!("Admin settings were not undone: {e}")),
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!("{} undone", plural(done, "setting")));
        match restart {
            Restart::Explorer => report
                .warnings
                .push("Sign out and back in to see every change.".into()),
            Restart::Reboot => report.reboot_needed = true,
            Restart::None => {}
        }
        report.warnings.extend(warnings);
        Ok(report)
    }
}

impl Restart {
    fn max_with(self, other: Restart) -> Restart {
        let rank = |r: Restart| match r {
            Restart::None => 0,
            Restart::Explorer => 1,
            Restart::Reboot => 2,
        };
        if rank(other) > rank(self) {
            other
        } else {
            self
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::FakeRegistry;

    const ADV: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced";

    #[test]
    fn built_in_catalog_is_valid() {
        let list = parse_catalog(TWEAKS_DATA).unwrap();
        assert!(list.len() >= 5);
        for t in &list {
            assert!(
                !t.verified.is_empty(),
                "{} must say how it was verified",
                t.id
            );
            assert!(t.min_build.is_some(), "{} needs min_build", t.id);
        }
        // Profiles only use known tweaks.
        for (name, text) in crate::profile::BUILT_IN {
            let p = crate::profile::Profile::from_toml(text).unwrap();
            for id in &p.tweaks.enable {
                assert!(
                    list.iter().any(|t| &t.id == id),
                    "{name} uses unknown tweak {id}"
                );
            }
        }
    }

    #[test]
    fn never_do_list_is_respected() {
        // Keys that must never appear (PLAN.md 5.5 "Never do").
        let forbidden = [
            "WindowsUpdate",
            "Windows Defender",
            "EnableLUA",
            "PagingFiles",
            "FeatureSettingsOverride",
        ];
        for t in parse_catalog(TWEAKS_DATA).unwrap() {
            for v in &t.values {
                for f in forbidden {
                    assert!(
                        !v.key.contains(f) && !v.name.contains(f),
                        "{} touches {f}",
                        t.id
                    );
                }
            }
        }
    }

    #[test]
    fn duplicate_ids_are_rejected() {
        let text = r#"
[[tweak]]
id = "a"
name = "A"
description = ""
category = "x"
verified = "test"
[[tweak.values]]
hive = "HKCU"
key = 'K'
name = "V"
on = 1
[[tweak]]
id = "a"
name = "A again"
description = ""
category = "x"
verified = "test"
[[tweak.values]]
hive = "HKCU"
key = 'K'
name = "V"
on = 1
"#;
        assert!(parse_catalog(text).is_err());
    }

    #[test]
    fn apply_and_undo_restore_exact_values() {
        let t = find("show_file_extensions").unwrap();
        let mut reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(1));
        let before = reg.clone();
        let mut journal = Journal::default();

        assert_eq!(t.state(&reg).unwrap(), TweakState::Off);
        apply(&mut reg, &mut journal, t).unwrap();
        assert_eq!(t.state(&reg).unwrap(), TweakState::On);
        assert_eq!(journal.ids(), ["show_file_extensions"]);

        assert!(undo(&mut reg, &mut journal, "show_file_extensions").unwrap());
        assert_eq!(reg, before);
        assert!(journal.applied.is_empty());
        assert!(!undo(&mut reg, &mut journal, "show_file_extensions").unwrap());
    }

    #[test]
    fn undo_removes_values_and_keys_that_did_not_exist() {
        let t = find("classic_context_menu").unwrap();
        let mut reg = FakeRegistry::new().with(
            Hive::CurrentUser,
            r"Software\Classes\CLSID",
            "",
            RegData::String("x".into()),
        );
        let before = reg.clone();
        let mut journal = Journal::default();
        apply(&mut reg, &mut journal, t).unwrap();
        assert_eq!(t.state(&reg).unwrap(), TweakState::On);
        let created: Vec<&str> = journal.applied[0]
            .created_keys
            .iter()
            .map(|c| c.key.as_str())
            .collect();
        assert_eq!(
            created.len(),
            2,
            "the CLSID key and InprocServer32: {created:?}"
        );
        undo(&mut reg, &mut journal, &t.id).unwrap();
        assert_eq!(reg, before, "both new keys are gone, CLSID itself stays");
    }

    #[test]
    fn applying_twice_keeps_the_original_values() {
        let t = find("taskbar_left").unwrap();
        let mut reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "TaskbarAl", RegData::Dword(1));
        let mut journal = Journal::default();
        apply(&mut reg, &mut journal, t).unwrap();
        apply(&mut reg, &mut journal, t).unwrap();
        assert_eq!(journal.applied.len(), 1);
        undo(&mut reg, &mut journal, &t.id).unwrap();
        assert_eq!(
            reg.get(Hive::CurrentUser, ADV, "TaskbarAl").unwrap(),
            Some(RegData::Dword(1))
        );
    }

    #[test]
    fn partly_on_and_build_limits() {
        let t = find("dark_mode").unwrap();
        let reg = FakeRegistry::new().with(
            Hive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "AppsUseLightTheme",
            RegData::Dword(0),
        );
        assert_eq!(t.state(&reg).unwrap(), TweakState::Partly);
        assert!(t.applies_to(26100));
        assert!(!t.applies_to(19045), "Windows 10 build");
    }

    #[test]
    fn detects_settings_to_carry_over() {
        let reg = FakeRegistry::new()
            .with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(0))
            .with(Hive::CurrentUser, ADV, "TaskbarAl", RegData::Dword(1));
        let ids: Vec<&str> = detect_on(&reg, 26100)
            .iter()
            .map(|t| t.id.as_str())
            .collect();
        assert_eq!(ids, ["show_file_extensions"]);
    }

    #[test]
    fn journal_roundtrips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.toml");
        let mut reg = FakeRegistry::new();
        let mut journal = Journal::default();
        apply(
            &mut reg,
            &mut journal,
            find("explorer_opens_this_pc").unwrap(),
        )
        .unwrap();
        journal.save(&path).unwrap();
        let loaded = Journal::load(&path).unwrap();
        assert_eq!(loaded, journal);
        assert_eq!(
            loaded.applied[0].previous[0].data, None,
            "value didn't exist"
        );
    }

    #[test]
    fn restore_step_preview_and_run_with_fake() {
        let dir = tempfile::tempdir().unwrap();
        let journal_path = dir.path().join("j.toml");
        let reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(0));
        let mut step = SettingsRestore::with_registry(
            vec![
                "show_file_extensions".into(),
                "taskbar_left".into(),
                "no_such_tweak".into(),
                "taskbar_left".into(),
            ],
            Box::new(reg),
            journal_path.clone(),
            26100,
        );
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, [ItemKind::Info, ItemKind::Change, ItemKind::Warning]);
        assert!(preview.items[1].detail.contains("not set → 0"));

        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let report = step.run(&ctx).unwrap();
        assert_eq!(report.summary, "1 setting turned on");
        assert_eq!(
            Journal::load(&journal_path).unwrap().ids(),
            ["taskbar_left"]
        );
    }

    #[test]
    fn undo_step_previews_and_empties_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let journal_path = dir.path().join("j.toml");
        let mut reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(1));
        let mut journal = Journal::default();
        apply(
            &mut reg,
            &mut journal,
            find("show_file_extensions").unwrap(),
        )
        .unwrap();
        journal.save(&journal_path).unwrap();

        let mut step = SettingsUndo::with_registry(
            Some(vec!["SHOW_FILE_EXTENSIONS".into(), "dark_mode".into()]),
            Box::new(reg),
            journal_path.clone(),
        );
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, [ItemKind::Change, ItemKind::Info]);
        assert_eq!(preview.summary, "Undo 1 setting");

        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let report = step.run(&ctx).unwrap();
        assert_eq!(report.summary, "1 setting undone");
        assert!(Journal::load(&journal_path).unwrap().applied.is_empty());

        // Undo all with an empty journal: a harmless preview.
        let mut step =
            SettingsUndo::with_registry(None, Box::new(FakeRegistry::new()), journal_path);
        assert_eq!(step.preview().unwrap().items[0].label, "Nothing to undo");
    }
}
