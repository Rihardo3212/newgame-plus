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
use crate::host::{Host, StartMode};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::registry::{Hive, RegData, Registry};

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
    /// Other values that already count as on (e.g. a stricter level).
    #[serde(default)]
    pub also_on: Vec<RegData>,
}

impl TweakValue {
    fn is_on(&self, now: Option<&RegData>) -> bool {
        now.is_some_and(|d| *d == self.on || self.also_on.contains(d))
    }
}

/// What a tweak changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TweakKind {
    /// Registry values (`values`).
    #[default]
    Registry,
    /// Switches the power plan (`power_plan`).
    Power,
    /// Changes a service's start mode (`service`).
    Service,
}

/// The smallest Debloat & Optimize preset a tweak or app belongs to.
/// Light ⊂ Recommended ⊂ Custom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Light,
    Recommended,
    /// Offered in Custom only, never ticked by a preset.
    Custom,
}

impl Preset {
    pub fn from_name(name: &str) -> Option<Preset> {
        match name.trim().to_lowercase().as_str() {
            "light" => Some(Preset::Light),
            "recommended" => Some(Preset::Recommended),
            "custom" => Some(Preset::Custom),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Preset::Light => "Light",
            Preset::Recommended => "Recommended",
            Preset::Custom => "Custom",
        }
    }

    /// Whether something marked `member` is ticked by this preset.
    /// Custom starts from Recommended.
    pub fn includes(self, member: Preset) -> bool {
        match self {
            Preset::Light => member == Preset::Light,
            Preset::Recommended | Preset::Custom => member <= Preset::Recommended,
        }
    }
}

/// A service start mode a tweak sets.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ServiceSetting {
    pub name: String,
    pub start: StartMode,
}

/// A setting from the catalog.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Tweak {
    pub id: String,
    pub name: String,
    pub description: String,
    pub category: String,
    #[serde(default)]
    pub kind: TweakKind,
    #[serde(default)]
    pub restart: Restart,
    #[serde(default)]
    pub min_build: Option<u32>,
    #[serde(default)]
    pub max_build: Option<u32>,
    pub verified: String,
    #[serde(default)]
    pub values: Vec<TweakValue>,
    /// GUID of the plan to switch to (kind = "power").
    #[serde(default)]
    pub power_plan: Option<String>,
    /// kind = "service".
    #[serde(default)]
    pub service: Option<ServiceSetting>,
    /// Part of Debloat & Optimize. `None`: a personal setting (carried over
    /// by Before / After reset).
    #[serde(default)]
    pub preset: Option<Preset>,
    /// `false`: skipped on laptops.
    #[serde(default = "yes")]
    pub laptop_ok: bool,
    /// Shown in the preview when the tweak has a catch.
    #[serde(default)]
    pub warning: Option<String>,
}

fn yes() -> bool {
    true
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
        match self.kind {
            TweakKind::Registry => self
                .values
                .iter()
                .any(|v| crate::registry::key_needs_admin(v.hive, &v.key)),
            TweakKind::Power => false,
            TweakKind::Service => true,
        }
    }

    /// Applying it writes to the user's own registry (HKCU).
    pub fn touches_current_user(&self) -> bool {
        self.kind == TweakKind::Registry && self.values.iter().any(|v| v.hive == Hive::CurrentUser)
    }

    fn plan_guid(&self) -> &str {
        self.power_plan.as_deref().unwrap_or_default()
    }

    pub fn state(&self, host: &Host) -> Result<TweakState> {
        let on = match self.kind {
            TweakKind::Registry => {
                let mut on = 0;
                for v in &self.values {
                    if v.is_on(host.reg.get(v.hive, &v.key, &v.name)?.as_ref()) {
                        on += 1;
                    }
                }
                return Ok(match on {
                    0 => TweakState::Off,
                    n if n == self.values.len() => TweakState::On,
                    _ => TweakState::Partly,
                });
            }
            TweakKind::Power => host.power.active()?.eq_ignore_ascii_case(self.plan_guid()),
            TweakKind::Service => match &self.service {
                Some(s) => host.services.start_mode(&s.name)? == Some(s.start),
                None => false,
            },
        };
        Ok(if on { TweakState::On } else { TweakState::Off })
    }

    /// Why this tweak can't be used on this PC, if it can't (besides the
    /// Windows build, see [`Tweak::applies_to`]).
    pub fn unavailable(&self, host: &Host) -> Option<String> {
        if !self.laptop_ok && host.is_laptop {
            return Some("left alone on laptops, to save battery".into());
        }
        match self.kind {
            TweakKind::Registry => None,
            TweakKind::Power => {
                let found = host
                    .power
                    .list()
                    .map(|l| {
                        l.iter()
                            .any(|p| p.guid.eq_ignore_ascii_case(self.plan_guid()))
                    })
                    .unwrap_or(false);
                (!found).then(|| "this PC doesn't offer that power plan".into())
            }
            TweakKind::Service => {
                let name = self.service.as_ref().map(|s| s.name.as_str()).unwrap_or("");
                match host.services.start_mode(name) {
                    Ok(Some(StartMode::Driver)) => Some("a driver; never changed".into()),
                    Ok(Some(_)) => None,
                    _ => Some(format!("the {name} service isn't on this PC")),
                }
            }
        }
    }

    /// What changes, for the preview: "HideFileExt 1 → 0",
    /// "Balanced → High performance", "DiagTrack: Automatic → Disabled".
    pub fn describe_change(&self, host: &Host) -> String {
        match self.kind {
            TweakKind::Registry => self
                .values
                .iter()
                .map(|v| {
                    let now = match host.reg.get(v.hive, &v.key, &v.name) {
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
                .join(", "),
            TweakKind::Power => {
                let now = host
                    .power
                    .active()
                    .map(|g| host.power.name_of(&g))
                    .unwrap_or_else(|_| "?".into());
                format!("{now} → {}", host.power.name_of(self.plan_guid()))
            }
            TweakKind::Service => match &self.service {
                Some(s) => {
                    let now = match host.services.start_mode(&s.name) {
                        Ok(Some(m)) => m.to_string(),
                        _ => "?".into(),
                    };
                    format!("{}: {now} → {}", s.name, s.start)
                }
                None => String::new(),
            },
        }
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
        let problem = match t.kind {
            TweakKind::Registry if t.values.is_empty() => Some("has no values"),
            TweakKind::Power if !t.power_plan.as_deref().is_some_and(crate::host::is_guid) => {
                Some("needs a power_plan GUID")
            }
            TweakKind::Service
                if !t
                    .service
                    .as_ref()
                    .is_some_and(|s| !s.name.is_empty() && s.start != StartMode::Driver) =>
            {
                Some("needs a service name and start mode")
            }
            _ => None,
        };
        if let Some(problem) = problem {
            return Err(Error::parse("tweaks.toml", format!("{} {problem}", t.id)));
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
    #[serde(default)]
    pub previous: Vec<PreviousValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created_keys: Vec<CreatedKey>,
    /// Power plan that was active before (kind = "power").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_power: Option<String>,
    /// Service and its start mode before (kind = "service").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_service: Option<PreviousService>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviousService {
    pub name: String,
    pub start: StartMode,
}

impl AppliedTweak {
    /// Undoing it needs admin rights.
    pub fn needs_admin(&self) -> bool {
        self.previous
            .iter()
            .any(|p| crate::registry::key_needs_admin(p.hive, &p.key))
            || self.previous_service.is_some()
    }

    /// Undoing it writes to the user's own registry (HKCU).
    pub fn touches_current_user(&self) -> bool {
        self.previous.iter().any(|p| p.hive == Hive::CurrentUser)
    }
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
pub fn apply(host: &mut Host, journal: &mut Journal, tweak: &Tweak) -> Result<()> {
    let new_entry = journal.get(&tweak.id).is_none();
    if new_entry {
        journal.applied.push(record_before(host, tweak)?);
    }
    let result = match tweak.kind {
        TweakKind::Registry => set_values(host.reg.as_mut(), tweak),
        TweakKind::Power => host.power.set_active(tweak.plan_guid()),
        TweakKind::Service => match &tweak.service {
            Some(s) => host.services.set_start_mode(&s.name, s.start),
            None => Ok(()),
        },
    };
    if result.is_err() && new_entry {
        // Nothing (or everything put back) was changed: forget the record.
        journal.applied.retain(|a| a.id != tweak.id);
    }
    result
}

/// What is there now, so undo can put it back.
fn record_before(host: &Host, tweak: &Tweak) -> Result<AppliedTweak> {
    let mut entry = AppliedTweak {
        id: tweak.id.clone(),
        applied: chrono::Local::now().to_rfc3339(),
        previous: Vec::new(),
        created_keys: Vec::new(),
        previous_power: None,
        previous_service: None,
    };
    match tweak.kind {
        TweakKind::Registry => {
            for v in &tweak.values {
                entry.previous.push(PreviousValue {
                    hive: v.hive,
                    key: v.key.clone(),
                    name: v.name.clone(),
                    data: host.reg.get(v.hive, &v.key, &v.name)?,
                });
                for k in key_and_parents(&v.key) {
                    let known = entry
                        .created_keys
                        .iter()
                        .any(|c| c.hive == v.hive && c.key.eq_ignore_ascii_case(&k));
                    if !known && !host.reg.key_exists(v.hive, &k)? {
                        entry.created_keys.push(CreatedKey {
                            hive: v.hive,
                            key: k,
                        });
                    }
                }
            }
        }
        TweakKind::Power => entry.previous_power = Some(host.power.active()?),
        TweakKind::Service => {
            if let Some(s) = &tweak.service {
                let start = host.services.start_mode(&s.name)?.ok_or_else(|| {
                    Error::msg(format!("the {} service isn't on this PC", s.name))
                })?;
                if start == StartMode::Driver {
                    return Err(Error::msg(format!("{} is a driver; never changed", s.name)));
                }
                entry.previous_service = Some(PreviousService {
                    name: s.name.clone(),
                    start,
                });
            }
        }
    }
    Ok(entry)
}

/// Sets every value; on an error puts back the ones already set.
fn set_values(reg: &mut dyn Registry, tweak: &Tweak) -> Result<()> {
    let mut before = Vec::new();
    for v in &tweak.values {
        before.push(PreviousValue {
            hive: v.hive,
            key: v.key.clone(),
            name: v.name.clone(),
            data: reg.get(v.hive, &v.key, &v.name)?,
        });
    }
    for (i, v) in tweak.values.iter().enumerate() {
        if let Err(e) = reg.set(v.hive, &v.key, &v.name, &v.on) {
            for prev in before.iter().take(i) {
                let _ = restore_value(reg, prev);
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
pub fn undo(host: &mut Host, journal: &mut Journal, id: &str) -> Result<bool> {
    let Some(entry) = journal.get(id).cloned() else {
        return Ok(false);
    };
    for prev in &entry.previous {
        restore_value(host.reg.as_mut(), prev)?;
    }
    // Deepest keys first.
    let mut created = entry.created_keys.clone();
    created.sort_by_key(|c| std::cmp::Reverse(c.key.len()));
    for c in &created {
        host.reg.delete_key_if_empty(c.hive, &c.key)?;
    }
    if let Some(plan) = &entry.previous_power {
        host.power.set_active(plan)?;
    }
    if let Some(s) = &entry.previous_service {
        host.services.set_start_mode(&s.name, s.start)?;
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

/// Personal settings (not Debloat & Optimize ones) that are on and apply
/// to `build`.
pub fn detect_on(host: &Host, build: u32) -> Vec<&'static Tweak> {
    catalog()
        .iter()
        .filter(|t| t.preset.is_none() && t.applies_to(build))
        .filter(|t| matches!(t.state(host), Ok(TweakState::On)))
        .collect()
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: notes which settings are on, to turn them on again later.
pub struct SettingsBackup {
    backup: BackupDir,
    found: Option<Vec<String>>,
    /// Setting IDs the user unticked.
    left_out: Vec<String>,
}

impl SettingsBackup {
    pub fn new(backup: BackupDir) -> Self {
        SettingsBackup {
            backup,
            found: None,
            left_out: Vec::new(),
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// Leaves these setting IDs out of the backup (keeps the scan).
    pub fn set_left_out(&mut self, ids: Vec<String>) {
        self.left_out = ids;
    }

    /// The settings found (after a preview), as (ID, name).
    pub fn choices(&self) -> Vec<(String, String)> {
        self.found
            .iter()
            .flatten()
            .filter_map(|id| find(id))
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect()
    }

    fn is_left_out(&self, id: &str) -> bool {
        self.left_out.iter().any(|l| l.eq_ignore_ascii_case(id))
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
            detect_on(&Host::real(), current_build())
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
        let all = self.scan().to_vec();
        let (found, dropped): (Vec<String>, Vec<String>) =
            all.into_iter().partition(|id| !self.is_left_out(id));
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
        items.extend(dropped.iter().filter_map(|id| find(id)).map(|t| {
            PreviewItem::new(
                ItemKind::Warning,
                &t.name,
                "left out; it won't be turned on again after the reset",
            )
        }));
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "No settings to carry over",
                "none of the settings NewGame+ knows are turned on here",
            ));
        }
        let mut summary = format!("{} to carry over", plural(found.len(), "setting"));
        if !dropped.is_empty() {
            summary.push_str(&format!(" · {} left out", dropped.len()));
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let found: Vec<String> = self
            .scan()
            .to_vec()
            .into_iter()
            .filter(|id| !self.is_left_out(id))
            .collect();
        if !self.left_out.is_empty() {
            ctx.log(format!("left out by choice: {}", self.left_out.join(", ")));
        }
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
    host: Host,
    journal_path: PathBuf,
    build: u32,
    title: String,
}

/// What the preview decided for one tweak.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    Apply(&'static Tweak),
    AlreadyOn(&'static Tweak),
    WrongBuild(&'static Tweak),
    Unavailable(&'static Tweak, String),
    Unknown(String),
}

impl SettingsRestore {
    /// `ids` in order, duplicates removed.
    pub fn new(ids: Vec<String>) -> Result<Self> {
        Ok(Self::with_host(
            ids,
            Host::real(),
            Journal::default_path()?,
            current_build(),
        ))
    }

    pub fn with_host(ids: Vec<String>, host: Host, journal_path: PathBuf, build: u32) -> Self {
        let mut seen = BTreeSet::new();
        let ids = ids
            .into_iter()
            .filter(|id| seen.insert(id.to_lowercase()))
            .collect();
        SettingsRestore {
            ids,
            host,
            journal_path,
            build,
            title: "Apply settings".into(),
        }
    }

    /// The step's title, e.g. "Apply optimizations".
    pub fn titled(mut self, title: &str) -> Self {
        self.title = title.into();
        self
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
                Some(t) => match t.unavailable(&self.host) {
                    Some(why) => Plan::Unavailable(t, why),
                    None if t.state(&self.host).ok() == Some(TweakState::On) => Plan::AlreadyOn(t),
                    None => Plan::Apply(t),
                },
            })
            .collect()
    }
}

impl Step for SettingsRestore {
    fn title(&self) -> String {
        self.title.clone()
    }

    fn preview(&mut self) -> Result<Preview> {
        let plan = self.plan();
        let mut to_apply = 0;
        let mut items = Vec::new();
        for p in &plan {
            items.push(match p {
                Plan::Apply(t) => {
                    to_apply += 1;
                    PreviewItem::new(ItemKind::Change, &t.name, t.describe_change(&self.host))
                        .admin(t.needs_admin())
                }
                Plan::AlreadyOn(t) => PreviewItem::new(ItemKind::Info, &t.name, "already on"),
                Plan::WrongBuild(t) => PreviewItem::new(
                    ItemKind::Info,
                    &t.name,
                    "not for this Windows version; skipped",
                ),
                Plan::Unavailable(t, why) => PreviewItem::new(ItemKind::Info, &t.name, why),
                Plan::Unknown(id) => PreviewItem::new(
                    ItemKind::Warning,
                    id,
                    "this version of NewGame+ doesn't know this setting; skipped",
                ),
            });
            if let Plan::Apply(t) = p
                && let Some(w) = &t.warning
            {
                items.push(PreviewItem::new(ItemKind::Warning, &t.name, w));
            }
        }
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
            match apply(&mut self.host, &mut journal, t) {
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
            ctx.progress(0.9, "Applying the settings that need admin…");
            let actions = admin
                .iter()
                .map(|t| crate::elevate::Action::ApplyTweak { id: t.id.clone() })
                .collect();
            match crate::elevate::run_elevated(actions, &self.journal_path) {
                Ok(result) => {
                    // Results come back in the order they were asked for.
                    for (t, r) in admin.iter().zip(result.results) {
                        if r.ok {
                            done += 1;
                            ctx.log(format!("applied {} (admin)", t.id));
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
    host: Host,
    journal_path: PathBuf,
    title: String,
}

impl SettingsUndo {
    pub fn new(ids: Option<Vec<String>>) -> Result<Self> {
        Ok(Self::with_host(ids, Host::real(), Journal::default_path()?))
    }

    pub fn with_host(ids: Option<Vec<String>>, host: Host, journal_path: PathBuf) -> Self {
        SettingsUndo {
            ids,
            host,
            journal_path,
            title: "Undo settings".into(),
        }
    }

    pub fn titled(mut self, title: &str) -> Self {
        self.title = title.into();
        self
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

fn entry_name(entry: &AppliedTweak) -> String {
    find(&entry.id)
        .map(|t| t.name.clone())
        .unwrap_or_else(|| entry.id.clone())
}

impl Step for SettingsUndo {
    fn title(&self) -> String {
        self.title.clone()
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
                .admin(e.needs_admin())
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
            if entry.needs_admin() && !crate::elevate::is_elevated() {
                admin.push(entry.id.clone());
                continue;
            }
            match undo(&mut self.host, &mut journal, &entry.id) {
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
            ctx.progress(0.9, "Undoing the settings that need admin…");
            let actions = admin
                .iter()
                .map(|id| crate::elevate::Action::UndoTweak { id: id.clone() })
                .collect();
            match crate::elevate::run_elevated(actions, &self.journal_path) {
                Ok(result) => {
                    // Results come back in the order they were asked for.
                    for (id, r) in admin.iter().zip(result.results) {
                        if r.ok {
                            done += 1;
                            ctx.log(format!("undid {id} (admin)"));
                            if let Some(t) = find(id) {
                                restart = restart.max_with(t.restart);
                            }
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

    fn host(reg: FakeRegistry) -> Host {
        Host::with_registry(reg)
    }

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        step.run(&ctx).unwrap()
    }

    #[test]
    fn apply_and_undo_restore_exact_values() {
        let t = find("show_file_extensions").unwrap();
        let reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(1));
        let before = reg.clone();
        let mut h = host(reg);
        let mut journal = Journal::default();

        assert_eq!(t.state(&h).unwrap(), TweakState::Off);
        apply(&mut h, &mut journal, t).unwrap();
        assert_eq!(t.state(&h).unwrap(), TweakState::On);
        assert_eq!(journal.ids(), ["show_file_extensions"]);

        assert!(undo(&mut h, &mut journal, "show_file_extensions").unwrap());
        assert_eq!(h.fake_reg(), &before);
        assert!(journal.applied.is_empty());
        assert!(!undo(&mut h, &mut journal, "show_file_extensions").unwrap());
    }

    #[test]
    fn undo_removes_values_and_keys_that_did_not_exist() {
        let t = find("classic_context_menu").unwrap();
        let reg = FakeRegistry::new().with(
            Hive::CurrentUser,
            r"Software\Classes\CLSID",
            "",
            RegData::String("x".into()),
        );
        let before = reg.clone();
        let mut h = host(reg);
        let mut journal = Journal::default();
        apply(&mut h, &mut journal, t).unwrap();
        assert_eq!(t.state(&h).unwrap(), TweakState::On);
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
        undo(&mut h, &mut journal, &t.id).unwrap();
        assert_eq!(
            h.fake_reg(),
            &before,
            "both new keys are gone, CLSID itself stays"
        );
    }

    #[test]
    fn applying_twice_keeps_the_original_values() {
        let t = find("taskbar_left").unwrap();
        let mut h =
            host(FakeRegistry::new().with(Hive::CurrentUser, ADV, "TaskbarAl", RegData::Dword(1)));
        let mut journal = Journal::default();
        apply(&mut h, &mut journal, t).unwrap();
        apply(&mut h, &mut journal, t).unwrap();
        assert_eq!(journal.applied.len(), 1);
        undo(&mut h, &mut journal, &t.id).unwrap();
        assert_eq!(
            h.reg.get(Hive::CurrentUser, ADV, "TaskbarAl").unwrap(),
            Some(RegData::Dword(1))
        );
    }

    #[test]
    fn partly_on_and_build_limits() {
        let t = find("dark_mode").unwrap();
        let h = host(FakeRegistry::new().with(
            Hive::CurrentUser,
            r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "AppsUseLightTheme",
            RegData::Dword(0),
        ));
        assert_eq!(t.state(&h).unwrap(), TweakState::Partly);
        assert!(t.applies_to(26100));
        assert!(!t.applies_to(19045), "Windows 10 build");
    }

    #[test]
    fn detects_personal_settings_to_carry_over() {
        let h = host(
            FakeRegistry::new()
                .with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(0))
                .with(Hive::CurrentUser, ADV, "TaskbarAl", RegData::Dword(1))
                // An optimization that is on: not carried over as a setting.
                .with(
                    Hive::CurrentUser,
                    r"Software\Policies\Microsoft\Windows\CloudContent",
                    "DisableTailoredExperiencesWithDiagnosticData",
                    RegData::Dword(1),
                ),
        );
        let ids: Vec<&str> = detect_on(&h, 26100).iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["show_file_extensions"]);
    }

    #[test]
    fn journal_roundtrips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("j.toml");
        let mut h = Host::fake();
        let mut journal = Journal::default();
        apply(
            &mut h,
            &mut journal,
            find("explorer_opens_this_pc").unwrap(),
        )
        .unwrap();
        apply(&mut h, &mut journal, find("high_performance").unwrap()).unwrap();
        journal.save(&path).unwrap();
        let loaded = Journal::load(&path).unwrap();
        assert_eq!(loaded, journal);
        assert_eq!(
            loaded.applied[0].previous[0].data, None,
            "value didn't exist"
        );
        assert_eq!(
            loaded.applied[1].previous_power.as_deref(),
            Some(crate::host::BALANCED)
        );
    }

    #[test]
    fn power_plan_apply_and_undo() {
        let t = find("high_performance").unwrap();
        let mut h = Host::fake();
        let mut journal = Journal::default();
        assert_eq!(t.state(&h).unwrap(), TweakState::Off);
        assert_eq!(t.describe_change(&h), "Balanced → High performance");
        apply(&mut h, &mut journal, t).unwrap();
        assert_eq!(h.fake_power().active, crate::host::HIGH_PERFORMANCE);
        undo(&mut h, &mut journal, &t.id).unwrap();
        assert_eq!(h.fake_power().active, crate::host::BALANCED);
    }

    #[test]
    fn power_plan_is_skipped_on_laptops_and_when_missing() {
        let t = find("high_performance").unwrap();
        let mut h = Host::fake();
        h.is_laptop = true;
        assert!(t.unavailable(&h).unwrap().contains("laptops"));
        let mut h = Host::fake();
        h.power = Box::new(crate::host::FakePower {
            plans: vec![crate::host::PowerPlan {
                guid: crate::host::BALANCED.into(),
                name: "Balanced".into(),
            }],
            active: crate::host::BALANCED.into(),
        });
        assert!(
            t.unavailable(&h).is_some(),
            "Modern Standby PCs only have Balanced"
        );
    }

    #[test]
    fn service_apply_and_undo() {
        let t = find("diagtrack_off").unwrap();
        let mut h = Host::fake();
        assert!(t.unavailable(&h).is_some(), "no such service yet");
        h.services =
            Box::new(crate::host::FakeServices::default().with("DiagTrack", StartMode::Automatic));
        assert!(t.unavailable(&h).is_none());
        assert!(t.needs_admin());
        assert_eq!(t.describe_change(&h), "DiagTrack: Automatic → Disabled");
        let mut journal = Journal::default();
        apply(&mut h, &mut journal, t).unwrap();
        assert_eq!(
            h.services.start_mode("DiagTrack").unwrap(),
            Some(StartMode::Disabled)
        );
        assert!(journal.applied[0].needs_admin());
        undo(&mut h, &mut journal, &t.id).unwrap();
        assert_eq!(
            h.services.start_mode("diagtrack").unwrap(),
            Some(StartMode::Automatic)
        );
    }

    #[test]
    fn presets_nest() {
        assert!(Preset::Light.includes(Preset::Light));
        assert!(!Preset::Light.includes(Preset::Recommended));
        assert!(Preset::Recommended.includes(Preset::Light));
        assert!(!Preset::Recommended.includes(Preset::Custom));
        assert!(Preset::Custom.includes(Preset::Recommended));
        assert!(
            !Preset::Custom.includes(Preset::Custom),
            "custom-only stays unticked"
        );
        assert_eq!(Preset::from_name(" Recommended"), Some(Preset::Recommended));
    }

    #[test]
    fn restore_step_preview_and_run_with_fake() {
        let dir = tempfile::tempdir().unwrap();
        let journal_path = dir.path().join("j.toml");
        let reg =
            FakeRegistry::new().with(Hive::CurrentUser, ADV, "HideFileExt", RegData::Dword(0));
        let mut step = SettingsRestore::with_host(
            vec![
                "show_file_extensions".into(),
                "taskbar_left".into(),
                "no_such_tweak".into(),
                "taskbar_left".into(),
            ],
            host(reg),
            journal_path.clone(),
            26100,
        );
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, [ItemKind::Info, ItemKind::Change, ItemKind::Warning]);
        assert!(preview.items[1].detail.contains("not set → 0"));

        let report = ctx_run(&mut step);
        assert_eq!(report.summary, "1 setting turned on");
        assert_eq!(
            Journal::load(&journal_path).unwrap().ids(),
            ["taskbar_left"]
        );
    }

    #[test]
    fn restore_step_shows_warnings_and_skips_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        let mut h = Host::fake();
        h.is_laptop = true;
        let mut step = SettingsRestore::with_host(
            vec!["high_performance".into(), "recall_off".into()],
            h,
            dir.path().join("j.toml"),
            26100,
        )
        .titled("Apply optimizations");
        assert_eq!(step.title(), "Apply optimizations");
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [ItemKind::Info, ItemKind::Change, ItemKind::Warning],
            "laptop skip, Recall change plus its warning"
        );
    }

    #[test]
    fn undo_step_previews_and_empties_the_journal() {
        let dir = tempfile::tempdir().unwrap();
        let journal_path = dir.path().join("j.toml");
        let mut h = host(FakeRegistry::new().with(
            Hive::CurrentUser,
            ADV,
            "HideFileExt",
            RegData::Dword(1),
        ));
        let mut journal = Journal::default();
        apply(&mut h, &mut journal, find("show_file_extensions").unwrap()).unwrap();
        journal.save(&journal_path).unwrap();

        let mut step = SettingsUndo::with_host(
            Some(vec!["SHOW_FILE_EXTENSIONS".into(), "dark_mode".into()]),
            h,
            journal_path.clone(),
        );
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, [ItemKind::Change, ItemKind::Info]);
        assert_eq!(preview.summary, "Undo 1 setting");

        let report = ctx_run(&mut step);
        assert_eq!(report.summary, "1 setting undone");
        assert!(Journal::load(&journal_path).unwrap().applied.is_empty());

        // Undo all with an empty journal: a harmless preview.
        let mut step = SettingsUndo::with_host(None, Host::fake(), journal_path);
        assert_eq!(step.preview().unwrap().items[0].label, "Nothing to undo");
    }
}
