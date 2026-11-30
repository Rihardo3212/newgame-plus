//! PC Health (PLAN.md 5.7): a snapshot of what runs on this PC, what is new
//! since the last snapshot, reversible fixes for it, and cleanup of temp
//! files and shader caches.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::backup_dir::plural;
use crate::error::{Error, Result};
use crate::host::StartMode;
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::process;
use crate::registry::Hive;

const HEALTH_DATA: &str = include_str!("../../../data/health.toml");

// ---------------------------------------------------------------------------
// Settings from data/health.toml

#[derive(Debug, Clone, Deserialize)]
pub struct CleanupTarget {
    pub id: String,
    pub name: String,
    pub paths: Vec<String>,
    #[serde(default)]
    pub min_age_hours: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HealthData {
    pub low_disk_gb: u64,
    pub low_disk_percent: u64,
    pub protected_services: Vec<String>,
    pub cleanup: Vec<CleanupTarget>,
}

impl HealthData {
    pub fn parse(text: &str) -> Result<HealthData> {
        let d: HealthData = toml::from_str(text).map_err(|e| Error::parse("health.toml", e))?;
        for t in &d.cleanup {
            for p in &t.paths {
                if !(p.starts_with("%TEMP%") || p.starts_with("%LOCALAPPDATA%\\")) {
                    return Err(Error::parse(
                        "health.toml",
                        format!("{}: {p} must be inside %TEMP% or %LOCALAPPDATA%", t.id),
                    ));
                }
            }
        }
        Ok(d)
    }

    pub fn is_protected_service(&self, name: &str) -> bool {
        self.protected_services
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name))
    }
}

pub fn data() -> &'static HealthData {
    static DATA: OnceLock<HealthData> = OnceLock::new();
    DATA.get_or_init(|| HealthData::parse(HEALTH_DATA).expect("data/health.toml is valid"))
}

// ---------------------------------------------------------------------------
// Snapshot

/// Something that starts with Windows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartupItem {
    /// "HKCU Run", "HKLM Run", "HKLM Run (32-bit)", "Startup folder",
    /// "Startup folder (all users)".
    pub location: String,
    pub name: String,
    #[serde(default)]
    pub command: String,
}

impl StartupItem {
    pub fn key(&self) -> String {
        format!("{}|{}", self.location, self.name).to_lowercase()
    }

    /// Registry entries can be turned off (and back on); shortcuts in a
    /// Startup folder are the user's files, so NewGame+ only opens the folder.
    pub fn can_disable(&self) -> bool {
        run_key(&self.location).is_some()
    }
}

/// The Run key behind a startup location.
pub fn run_key(location: &str) -> Option<(Hive, &'static str)> {
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";
    match location {
        "HKCU Run" => Some((Hive::CurrentUser, RUN)),
        "HKLM Run" => Some((Hive::LocalMachine, RUN)),
        "HKLM Run (32-bit)" => Some((Hive::LocalMachine, RUN32)),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    #[serde(default)]
    pub display: String,
    /// "Auto", "Manual", "Disabled", "Boot", "System" (WMI StartMode).
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub running: bool,
}

impl ServiceInfo {
    pub fn starts_automatically(&self) -> bool {
        self.start.eq_ignore_ascii_case("Auto")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskInfo {
    /// Full path, e.g. `\MyVendor Update Task`.
    pub path: String,
    /// "Ready", "Running", "Disabled" ...
    #[serde(default)]
    pub state: String,
}

impl TaskInfo {
    pub fn enabled(&self) -> bool {
        !self.state.eq_ignore_ascii_case("Disabled")
    }

    pub fn name(&self) -> &str {
        self.path.rsplit('\\').next().unwrap_or(&self.path)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Program {
    pub name: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub version: String,
}

impl Program {
    fn key(&self) -> String {
        format!("{}|{}", self.name, self.publisher).to_lowercase()
    }
}

/// What runs on this PC at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Snapshot {
    /// RFC 3339.
    pub taken: String,
    pub startup: Vec<StartupItem>,
    pub services: Vec<ServiceInfo>,
    /// Scheduled tasks outside `\Microsoft\`.
    pub tasks: Vec<TaskInfo>,
    pub programs: Vec<Program>,
    /// Store app package names.
    pub apps: Vec<String>,
    pub disk_free: u64,
    pub disk_total: u64,
}

impl Snapshot {
    pub fn taken_at(&self) -> Option<chrono::DateTime<chrono::FixedOffset>> {
        chrono::DateTime::parse_from_rfc3339(&self.taken).ok()
    }

    pub fn low_disk(&self) -> bool {
        let d = data();
        self.disk_total > 0
            && (self.disk_free < d.low_disk_gb * 1_000_000_000
                || self.disk_free * 100 < self.disk_total * d.low_disk_percent)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawSnapshot {
    #[serde(deserialize_with = "process::one_or_many")]
    startup: Vec<StartupItem>,
    #[serde(deserialize_with = "process::one_or_many")]
    services: Vec<RawService>,
    #[serde(deserialize_with = "process::one_or_many")]
    tasks: Vec<RawTask>,
    #[serde(deserialize_with = "process::one_or_many")]
    programs: Vec<RawProgram>,
    #[serde(deserialize_with = "process::one_or_many")]
    apps: Vec<String>,
    free: Option<u64>,
    total: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawService {
    name: String,
    display_name: Option<String>,
    start_mode: Option<String>,
    state: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawTask {
    task_path: String,
    task_name: String,
    state: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
struct RawProgram {
    display_name: Option<String>,
    publisher: Option<String>,
    display_version: Option<String>,
}

fn parse_snapshot(json: &str, taken: String) -> Result<Snapshot> {
    let raw: RawSnapshot =
        serde_json::from_str(json).map_err(|e| Error::parse("PC Health scan", e))?;
    let mut programs: Vec<Program> = raw
        .programs
        .into_iter()
        .filter_map(|p| {
            let name = p.display_name?.trim().to_string();
            (!name.is_empty()).then(|| Program {
                name,
                publisher: p.publisher.unwrap_or_default().trim().to_string(),
                version: p.display_version.unwrap_or_default().trim().to_string(),
            })
        })
        .collect();
    let mut seen = BTreeSet::new();
    programs.retain(|p| seen.insert(p.key()));
    Ok(Snapshot {
        taken,
        startup: raw
            .startup
            .into_iter()
            .filter(|s| !s.name.is_empty() && !s.name.eq_ignore_ascii_case("desktop"))
            .collect(),
        services: raw
            .services
            .into_iter()
            .filter(|s| !s.name.is_empty())
            .map(|s| ServiceInfo {
                display: s.display_name.unwrap_or_else(|| s.name.clone()),
                start: s.start_mode.unwrap_or_default(),
                running: s.state.as_deref() == Some("Running"),
                name: s.name,
            })
            .collect(),
        tasks: raw
            .tasks
            .into_iter()
            .filter(|t| !t.task_name.is_empty())
            .map(|t| TaskInfo {
                path: format!("{}{}", t.task_path, t.task_name),
                state: t.state.unwrap_or_default(),
            })
            .collect(),
        programs,
        apps: raw.apps,
        disk_free: raw.free.unwrap_or(0),
        disk_total: raw.total.unwrap_or(0),
    })
}

/// Reads what runs on this PC. Read-only; takes a few seconds.
pub fn capture() -> Result<Snapshot> {
    let script = r#"$ErrorActionPreference = 'SilentlyContinue'
function Get-RunValues($path, $loc) {
  $k = Get-Item -LiteralPath $path
  if ($k) { foreach ($n in $k.GetValueNames()) { if ($n) {
    [pscustomobject]@{ location = $loc; name = $n; command = [string]$k.GetValue($n, $null, 'DoNotExpandEnvironmentNames') } } } }
}
function Get-StartupFolder($folder, $loc) {
  if ($folder) { Get-ChildItem -LiteralPath $folder -File | Where-Object Name -ne 'desktop.ini' | ForEach-Object {
    [pscustomobject]@{ location = $loc; name = $_.BaseName; command = $_.FullName } } }
}
$startup = @(
  Get-RunValues 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' 'HKCU Run'
  Get-RunValues 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Run' 'HKLM Run'
  Get-RunValues 'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run' 'HKLM Run (32-bit)'
  Get-StartupFolder ([Environment]::GetFolderPath('Startup')) 'Startup folder'
  Get-StartupFolder ([Environment]::GetFolderPath('CommonStartup')) 'Startup folder (all users)'
)
$services = @(Get-CimInstance Win32_Service | Select-Object Name, DisplayName, StartMode, State)
$tasks = @(Get-ScheduledTask | Where-Object { $_.TaskPath -notlike '\Microsoft\*' } |
  Select-Object TaskPath, TaskName, @{ n = 'State'; e = { [string]$_.State } })
$programs = @(Get-ItemProperty 'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' |
  Where-Object { $_.DisplayName -and $_.SystemComponent -ne 1 -and -not $_.ParentKeyName } |
  Select-Object DisplayName, Publisher, DisplayVersion)
$apps = @(Get-AppxPackage | Where-Object { -not $_.IsFramework } | ForEach-Object { $_.Name })
$disk = Get-CimInstance Win32_LogicalDisk -Filter "DeviceID='$env:SystemDrive'"
[pscustomobject]@{ startup = $startup; services = $services; tasks = $tasks; programs = $programs;
  apps = $apps; free = [uint64]$disk.FreeSpace; total = [uint64]$disk.Size } | ConvertTo-Json -Compress -Depth 4"#;
    let out = process::powershell(script)?;
    parse_snapshot(out.stdout.trim(), chrono::Local::now().to_rfc3339())
}

/// `%LOCALAPPDATA%\NewGamePlus\snapshots`
pub fn snapshots_dir() -> Result<PathBuf> {
    crate::paths::local_data_dir()
        .map(|d| d.join("snapshots"))
        .map_err(|e| Error::msg(e.to_string()))
}

pub fn save(dir: &Path, snapshot: &Snapshot) -> Result<PathBuf> {
    crate::error::create_dir_all(dir)?;
    let stamp = snapshot
        .taken_at()
        .map(|t| t.format("%Y-%m-%d_%H%M%S").to_string())
        .unwrap_or_else(|| "snapshot".into());
    let path = dir.join(format!("{stamp}.json"));
    let text = serde_json::to_string_pretty(snapshot).map_err(|e| Error::msg(e.to_string()))?;
    crate::error::write_string(&path, &text)?;
    Ok(path)
}

fn snapshot_files(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect()
        })
        .unwrap_or_default();
    // Names are timestamps, so this is oldest first.
    files.sort();
    files
}

fn load_snapshot(path: &Path) -> Option<Snapshot> {
    crate::error::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
}

/// The newest snapshot in `dir`: what "new" is measured against.
pub fn latest(dir: &Path) -> Option<Snapshot> {
    snapshot_files(dir)
        .iter()
        .rev()
        .find_map(|p| load_snapshot(p))
}

/// The oldest snapshot in `dir`: usually the fresh install.
pub fn oldest(dir: &Path) -> Option<Snapshot> {
    snapshot_files(dir).iter().find_map(|p| load_snapshot(p))
}

/// The newest snapshot on this PC.
pub fn baseline() -> Option<Snapshot> {
    latest(&snapshots_dir().ok()?)
}

// ---------------------------------------------------------------------------
// What changed

/// What is new since the baseline snapshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Drift {
    pub startup: Vec<StartupItem>,
    /// New services that start automatically.
    pub services: Vec<ServiceInfo>,
    /// New scheduled tasks that are enabled.
    pub tasks: Vec<TaskInfo>,
    pub programs: Vec<Program>,
}

impl Drift {
    pub fn count(&self) -> usize {
        self.startup.len() + self.services.len() + self.tasks.len() + self.programs.len()
    }
}

impl Drift {
    /// Every one-click fix PC Health offers for these items: registry
    /// startup entries, services that aren't protected, and tasks. Startup
    /// folder shortcuts and programs have none (they are only opened).
    pub fn fixes(&self) -> Vec<Fix> {
        let startup =
            self.startup
                .iter()
                .filter(|s| s.can_disable())
                .map(|s| Fix::DisableStartup {
                    location: s.location.clone(),
                    name: s.name.clone(),
                });
        let services = self
            .services
            .iter()
            .filter(|s| !data().is_protected_service(&s.name))
            .map(|s| Fix::ServiceManual {
                name: s.name.clone(),
            });
        let tasks = self.tasks.iter().map(|t| Fix::DisableTask {
            path: t.path.clone(),
        });
        startup.chain(services).chain(tasks).collect()
    }
}

pub fn drift(base: &Snapshot, now: &Snapshot) -> Drift {
    let startup: BTreeSet<String> = base.startup.iter().map(StartupItem::key).collect();
    let services: BTreeSet<String> = base
        .services
        .iter()
        .map(|s| s.name.to_lowercase())
        .collect();
    let tasks: BTreeSet<String> = base.tasks.iter().map(|t| t.path.to_lowercase()).collect();
    let programs: BTreeSet<String> = base.programs.iter().map(Program::key).collect();
    Drift {
        startup: now
            .startup
            .iter()
            .filter(|s| !startup.contains(&s.key()))
            .cloned()
            .collect(),
        services: now
            .services
            .iter()
            .filter(|s| s.starts_automatically() && !services.contains(&s.name.to_lowercase()))
            .cloned()
            .collect(),
        tasks: now
            .tasks
            .iter()
            .filter(|t| {
                t.enabled()
                    && !tasks.contains(&t.path.to_lowercase())
                    && !crate::schedule::is_our_task(&t.path)
            })
            .cloned()
            .collect(),
        programs: now
            .programs
            .iter()
            .filter(|p| !programs.contains(&p.key()))
            .cloned()
            .collect(),
    }
}

/// Apps NewGame+ removed that are installed again (usually by Windows Update).
pub fn apps_back(
    now: &Snapshot,
    journal: &crate::debloat::AppsJournal,
) -> Vec<crate::debloat::RemovedApp> {
    journal
        .removed
        .iter()
        .filter(|r| now.apps.iter().any(|a| a.eq_ignore_ascii_case(&r.id)))
        .cloned()
        .collect()
}

/// Optimizations NewGame+ applied that are off again.
pub fn tweaks_reset(
    host: &crate::host::Host,
    journal: &crate::tweaks::Journal,
) -> Vec<&'static crate::tweaks::Tweak> {
    crate::optimize::applied_optimizations(journal)
        .iter()
        .filter_map(|id| crate::tweaks::find(id))
        .filter(|t| t.state(host).ok() == Some(crate::tweaks::TweakState::Off))
        .collect()
}

/// Everything the PC Health screen shows.
#[derive(Debug, Clone, Default)]
pub struct HealthReport {
    pub now: Snapshot,
    /// When the baseline was taken; `None` if there is no snapshot yet.
    pub baseline_taken: Option<String>,
    /// What's new since the baseline (empty without one).
    pub drift: Drift,
    pub apps_back: Vec<crate::debloat::RemovedApp>,
    /// (id, title) of optimizations Windows turned off again.
    pub tweaks_reset: Vec<(String, String)>,
    pub changes: Vec<HealthChange>,
}

impl HealthReport {
    pub fn has_baseline(&self) -> bool {
        self.baseline_taken.is_some()
    }

    /// Things that need a look: new items, apps back, optimizations reset.
    pub fn issue_count(&self) -> usize {
        self.drift.count() + self.apps_back.len() + self.tweaks_reset.len()
    }
}

/// Scans this PC and compares it with the newest snapshot. Read-only.
pub fn report() -> Result<HealthReport> {
    let now = capture()?;
    let base = baseline();
    let apps_journal = crate::debloat::AppsJournal::default_path()
        .and_then(|p| crate::debloat::AppsJournal::load(&p))
        .unwrap_or_default();
    let tweaks_journal = crate::tweaks::Journal::default_path()
        .and_then(|p| crate::tweaks::Journal::load(&p))
        .unwrap_or_default();
    let host = crate::host::Host::real();
    let changes = HealthJournal::default_path()
        .and_then(|p| HealthJournal::load(&p))
        .unwrap_or_default()
        .changes;
    Ok(HealthReport {
        drift: base.as_ref().map(|b| drift(b, &now)).unwrap_or_default(),
        baseline_taken: base.map(|b| b.taken),
        apps_back: apps_back(&now, &apps_journal),
        tweaks_reset: tweaks_reset(&host, &tweaks_journal)
            .into_iter()
            .map(|t| (t.id.clone(), t.name.clone()))
            .collect(),
        changes,
        now,
    })
}

// ---------------------------------------------------------------------------
// Fixes and their undo

/// A registry value exactly as it was: its type and raw bytes (hex).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawValue {
    pub kind: u32,
    pub data: String,
}

/// Something PC Health can turn off.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Fix {
    /// Moves a Run value out of the registry (kept in the journal).
    DisableStartup {
        location: String,
        name: String,
    },
    /// Automatic → Manual: it still starts when something needs it.
    ServiceManual {
        name: String,
    },
    DisableTask {
        path: String,
    },
}

/// How to put a fix back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Undo {
    RunValue {
        location: String,
        name: String,
        value: RawValue,
    },
    Service {
        name: String,
        start: StartMode,
    },
    Task {
        path: String,
    },
}

fn valid_task_path(path: &str) -> bool {
    path.starts_with('\\')
        && !path.to_lowercase().starts_with(r"\microsoft\")
        && !path.contains(['"', '\0', '\n'])
}

impl Fix {
    pub fn describe(&self) -> String {
        match self {
            Fix::DisableStartup { name, .. } => format!("{name} won't start with Windows"),
            Fix::ServiceManual { name } => format!("{name}: Automatic → Manual"),
            Fix::DisableTask { path } => format!("{path}: disabled"),
        }
    }

    pub fn needs_admin(&self) -> bool {
        match self {
            Fix::DisableStartup { location, .. } => {
                run_key(location).is_some_and(|(h, _)| h.needs_admin())
            }
            Fix::ServiceManual { .. } => true,
            // Tasks the user made can be changed without admin; others are
            // retried with admin.
            Fix::DisableTask { .. } => false,
        }
    }

    /// Refuses anything outside what PC Health may touch. Also checked by
    /// the elevated helper.
    pub fn check(&self) -> Result<()> {
        match self {
            Fix::DisableStartup { location, name } => {
                if run_key(location).is_none() || name.is_empty() {
                    return Err(Error::msg(format!("{location} entries can't be changed")));
                }
            }
            Fix::ServiceManual { name } => {
                if !crate::host::valid_service_name(name) {
                    return Err(Error::msg(format!("not a service name: {name}")));
                }
                if data().is_protected_service(name) {
                    return Err(Error::msg(format!(
                        "{name} keeps Windows safe; never changed"
                    )));
                }
            }
            Fix::DisableTask { path } => {
                if !valid_task_path(path) {
                    return Err(Error::msg(format!("{path} can't be changed")));
                }
            }
        }
        Ok(())
    }

    pub fn apply(&self, sys: &mut dyn HealthSys) -> Result<Undo> {
        self.check()?;
        match self {
            Fix::DisableStartup { location, name } => {
                let (hive, key) = run_key(location).expect("checked");
                let value = sys.take_run_value(hive, key, name)?;
                Ok(Undo::RunValue {
                    location: location.clone(),
                    name: name.clone(),
                    value,
                })
            }
            Fix::ServiceManual { name } => {
                let before = sys
                    .service_start(name)?
                    .ok_or_else(|| Error::msg(format!("no service {name}")))?;
                if before == StartMode::Driver {
                    return Err(Error::msg("drivers are never changed"));
                }
                sys.set_service_start(name, StartMode::Manual)?;
                Ok(Undo::Service {
                    name: name.clone(),
                    start: before,
                })
            }
            Fix::DisableTask { path } => {
                sys.set_task_enabled(path, false)?;
                Ok(Undo::Task { path: path.clone() })
            }
        }
    }
}

impl Undo {
    pub fn needs_admin(&self) -> bool {
        match self {
            Undo::RunValue { location, .. } => {
                run_key(location).is_some_and(|(h, _)| h.needs_admin())
            }
            Undo::Service { .. } => true,
            Undo::Task { .. } => false,
        }
    }

    pub fn check(&self) -> Result<()> {
        match self {
            Undo::RunValue { location, name, .. } => Fix::DisableStartup {
                location: location.clone(),
                name: name.clone(),
            }
            .check(),
            Undo::Service { name, start } => {
                if *start == StartMode::Driver {
                    return Err(Error::msg("drivers are never changed"));
                }
                Fix::ServiceManual { name: name.clone() }.check()
            }
            Undo::Task { path } => Fix::DisableTask { path: path.clone() }.check(),
        }
    }

    pub fn apply(&self, sys: &mut dyn HealthSys) -> Result<()> {
        self.check()?;
        match self {
            Undo::RunValue {
                location,
                name,
                value,
            } => {
                let (hive, key) = run_key(location).expect("checked");
                sys.put_run_value(hive, key, name, value)
            }
            Undo::Service { name, start } => sys.set_service_start(name, *start),
            Undo::Task { path } => sys.set_task_enabled(path, true),
        }
    }
}

/// The parts of Windows fixes change, behind a trait so tests use a fake.
pub trait HealthSys: Send {
    /// Reads a registry value raw, then deletes it.
    fn take_run_value(&mut self, hive: Hive, key: &str, name: &str) -> Result<RawValue>;
    fn put_run_value(&mut self, hive: Hive, key: &str, name: &str, value: &RawValue) -> Result<()>;
    fn service_start(&self, name: &str) -> Result<Option<StartMode>>;
    fn set_service_start(&mut self, name: &str, mode: StartMode) -> Result<()>;
    fn set_task_enabled(&mut self, path: &str, enabled: bool) -> Result<()>;
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Result<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return Err(Error::msg("bad saved value"));
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).map_err(|_| Error::msg("bad saved value")))
        .collect()
}

/// This PC.
#[derive(Debug, Default)]
pub struct WinHealthSys;

#[cfg(windows)]
impl HealthSys for WinHealthSys {
    fn take_run_value(&mut self, hive: Hive, key: &str, name: &str) -> Result<RawValue> {
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE};
        let root = RegKey::predef(match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        });
        let k = root
            .open_subkey_with_flags(key, KEY_READ | KEY_WRITE)
            .map_err(|e| Error::msg(format!("can't open {hive}\\{key}: {e}")))?;
        let raw = k
            .get_raw_value(name)
            .map_err(|e| Error::msg(format!("can't read {name}: {e}")))?;
        let value = RawValue {
            kind: raw.vtype as u32,
            data: to_hex(&raw.bytes),
        };
        k.delete_value(name)
            .map_err(|e| Error::msg(format!("can't remove {name}: {e}")))?;
        Ok(value)
    }

    fn put_run_value(&mut self, hive: Hive, key: &str, name: &str, value: &RawValue) -> Result<()> {
        use winreg::enums::{
            HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, REG_EXPAND_SZ, REG_SZ, RegType,
        };
        use winreg::{RegKey, RegValue};
        let vtype: RegType = match value.kind {
            k if k == REG_SZ as u32 => REG_SZ,
            k if k == REG_EXPAND_SZ as u32 => REG_EXPAND_SZ,
            other => return Err(Error::msg(format!("unexpected value type {other}"))),
        };
        let root = RegKey::predef(match hive {
            Hive::CurrentUser => HKEY_CURRENT_USER,
            Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        });
        let (k, _) = root
            .create_subkey(key)
            .map_err(|e| Error::msg(format!("can't open {hive}\\{key}: {e}")))?;
        k.set_raw_value(
            name,
            &RegValue {
                bytes: from_hex(&value.data)?.into(),
                vtype,
            },
        )
        .map_err(|e| Error::msg(format!("can't write {name}: {e}")))
    }

    fn service_start(&self, name: &str) -> Result<Option<StartMode>> {
        crate::host::Services::start_mode(&crate::host::WinServices, name)
    }

    fn set_service_start(&mut self, name: &str, mode: StartMode) -> Result<()> {
        crate::host::Services::set_start_mode(&mut crate::host::WinServices, name, mode)
    }

    fn set_task_enabled(&mut self, path: &str, enabled: bool) -> Result<()> {
        if !valid_task_path(path) {
            return Err(Error::msg(format!("{path} can't be changed")));
        }
        let mut cmd = process::command("schtasks");
        cmd.args([
            "/Change",
            "/TN",
            path,
            if enabled { "/ENABLE" } else { "/DISABLE" },
        ]);
        let out = process::run(cmd)?;
        if out.success() {
            Ok(())
        } else {
            Err(Error::Command {
                program: "schtasks".into(),
                message: process::first_line(&out.stderr)
                    .or(process::first_line(&out.stdout))
                    .unwrap_or("could not change the task")
                    .into(),
            })
        }
    }
}

#[cfg(not(windows))]
impl HealthSys for WinHealthSys {
    fn take_run_value(&mut self, _: Hive, _: &str, _: &str) -> Result<RawValue> {
        Err(Error::msg("Windows only"))
    }
    fn put_run_value(&mut self, _: Hive, _: &str, _: &str, _: &RawValue) -> Result<()> {
        Err(Error::msg("Windows only"))
    }
    fn service_start(&self, _: &str) -> Result<Option<StartMode>> {
        Ok(None)
    }
    fn set_service_start(&mut self, _: &str, _: StartMode) -> Result<()> {
        Err(Error::msg("Windows only"))
    }
    fn set_task_enabled(&mut self, _: &str, _: bool) -> Result<()> {
        Err(Error::msg("Windows only"))
    }
}

/// In memory, for tests.
#[derive(Debug, Clone, Default)]
pub struct FakeHealthSys {
    /// (hive, lowercase key, lowercase name) → value
    pub run: std::collections::BTreeMap<(String, String, String), RawValue>,
    pub services: std::collections::BTreeMap<String, StartMode>,
    pub disabled_tasks: BTreeSet<String>,
    pub tasks: BTreeSet<String>,
}

impl FakeHealthSys {
    fn slot(hive: Hive, key: &str, name: &str) -> (String, String, String) {
        (hive.to_string(), key.to_lowercase(), name.to_lowercase())
    }

    pub fn with_run(mut self, location: &str, name: &str, command: &str) -> Self {
        let (hive, key) = run_key(location).expect("a Run location");
        self.run.insert(
            Self::slot(hive, key, name),
            RawValue {
                kind: 1,
                data: to_hex(command.as_bytes()),
            },
        );
        self
    }

    pub fn has_run(&self, location: &str, name: &str) -> bool {
        let (hive, key) = run_key(location).expect("a Run location");
        self.run.contains_key(&Self::slot(hive, key, name))
    }
}

impl HealthSys for FakeHealthSys {
    fn take_run_value(&mut self, hive: Hive, key: &str, name: &str) -> Result<RawValue> {
        self.run
            .remove(&Self::slot(hive, key, name))
            .ok_or_else(|| Error::msg(format!("{name} isn't there")))
    }
    fn put_run_value(&mut self, hive: Hive, key: &str, name: &str, v: &RawValue) -> Result<()> {
        self.run.insert(Self::slot(hive, key, name), v.clone());
        Ok(())
    }
    fn service_start(&self, name: &str) -> Result<Option<StartMode>> {
        Ok(self.services.get(&name.to_lowercase()).copied())
    }
    fn set_service_start(&mut self, name: &str, mode: StartMode) -> Result<()> {
        match self.services.get_mut(&name.to_lowercase()) {
            Some(m) => {
                *m = mode;
                Ok(())
            }
            None => Err(Error::msg(format!("no service {name}"))),
        }
    }
    fn set_task_enabled(&mut self, path: &str, enabled: bool) -> Result<()> {
        if !self.tasks.contains(path) {
            return Err(Error::msg(format!("no task {path}")));
        }
        if enabled {
            self.disabled_tasks.remove(path);
        } else {
            self.disabled_tasks.insert(path.to_string());
        }
        Ok(())
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
}

// ---------------------------------------------------------------------------
// Journal

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthChange {
    pub id: String,
    /// "Epic Games Launcher won't start with Windows"
    pub what: String,
    pub when: String,
    pub undo: Undo,
}

/// `%LOCALAPPDATA%\NewGamePlus\health-changes.toml`
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthJournal {
    #[serde(default)]
    pub changes: Vec<HealthChange>,
}

impl HealthJournal {
    pub fn default_path() -> Result<PathBuf> {
        crate::paths::local_data_dir()
            .map(|d| d.join("health-changes.toml"))
            .map_err(|e| Error::msg(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<HealthJournal> {
        if path.is_file() {
            crate::error::read_toml(path)
        } else {
            Ok(HealthJournal::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            crate::error::create_dir_all(parent)?;
        }
        crate::error::write_toml(path, self)
    }

    fn record(&mut self, what: String, undo: Undo) {
        let now = chrono::Local::now();
        let id = format!("{}-{}", now.format("%Y%m%d%H%M%S"), self.changes.len() + 1);
        self.changes.push(HealthChange {
            id,
            what,
            when: now.to_rfc3339(),
            undo,
        });
    }
}

// ---------------------------------------------------------------------------
// Steps

/// Turns off the chosen startup entries, services and tasks.
pub struct HealthFixStep {
    fixes: Vec<Fix>,
    sys: Box<dyn HealthSys>,
    journal_path: PathBuf,
    /// Tests: never ask for admin.
    no_elevation: bool,
}

impl HealthFixStep {
    pub fn new(fixes: Vec<Fix>) -> Result<Self> {
        Ok(HealthFixStep {
            fixes,
            sys: Box::new(WinHealthSys),
            journal_path: HealthJournal::default_path()?,
            no_elevation: false,
        })
    }

    pub fn with(fixes: Vec<Fix>, sys: Box<dyn HealthSys>, journal_path: PathBuf) -> Self {
        HealthFixStep {
            fixes,
            sys,
            journal_path,
            no_elevation: true,
        }
    }

    pub fn sys(&self) -> &dyn HealthSys {
        self.sys.as_ref()
    }
}

impl Step for HealthFixStep {
    fn title(&self) -> String {
        "Turn off what crept in".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let items = self
            .fixes
            .iter()
            .map(|f| match f.check() {
                Ok(()) => PreviewItem::new(
                    ItemKind::Change,
                    match f {
                        Fix::DisableStartup { name, .. } => name.clone(),
                        Fix::ServiceManual { name } => name.clone(),
                        Fix::DisableTask { path } => path.clone(),
                    },
                    format!("{} · can be undone from PC Health", f.describe()),
                )
                .admin(f.needs_admin()),
                Err(e) => PreviewItem::new(ItemKind::Warning, f.describe(), e.to_string()),
            })
            .collect();
        Ok(Preview {
            summary: format!("Change {}", plural(self.fixes.len(), "thing")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let mut journal = HealthJournal::load(&self.journal_path)?;
        let mut done = 0;
        let mut warnings = Vec::new();
        let mut admin = Vec::new();
        let elevated = !self.no_elevation && crate::elevate::is_elevated();
        for fix in &self.fixes {
            ctx.check_cancelled()?;
            if fix.needs_admin() && !elevated {
                admin.push(fix.clone());
                continue;
            }
            match fix.apply(self.sys.as_mut()) {
                Ok(undo) => {
                    ctx.log(format!("PC Health: {}", fix.describe()));
                    journal.record(fix.describe(), undo);
                    journal.save(&self.journal_path)?;
                    done += 1;
                }
                // A task that belongs to another account needs admin.
                Err(_) if matches!(fix, Fix::DisableTask { .. }) && !elevated => {
                    admin.push(fix.clone())
                }
                Err(e) => warnings.push(format!("{}: {e}", fix.describe())),
            }
        }
        if !admin.is_empty() {
            if self.no_elevation {
                warnings.extend(
                    admin
                        .iter()
                        .map(|f| format!("{}: needs admin", f.describe())),
                );
            } else {
                ctx.progress(0.8, "Asking Windows for admin permission…");
                let actions = admin
                    .iter()
                    .map(|f| crate::elevate::Action::HealthFix { fix: f.clone() })
                    .collect();
                match crate::tweaks::Journal::default_path()
                    .and_then(|j| crate::elevate::run_elevated(actions, &j))
                {
                    Ok(result) => {
                        for (fix, r) in admin.iter().zip(result.results) {
                            match (r.ok, serde_json::from_str::<Undo>(&r.message)) {
                                (true, Ok(undo)) => {
                                    journal.record(fix.describe(), undo);
                                    done += 1;
                                }
                                _ => warnings.push(format!("{}: {}", fix.describe(), r.message)),
                            }
                        }
                        journal.save(&self.journal_path)?;
                    }
                    Err(e) => warnings.push(format!("Admin changes were skipped: {e}")),
                }
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!("{} changed", plural(done, "thing")));
        report.warnings = warnings;
        Ok(report)
    }
}

/// Puts PC Health changes back.
pub struct HealthUndoStep {
    /// `None`: all of them.
    ids: Option<Vec<String>>,
    sys: Box<dyn HealthSys>,
    journal_path: PathBuf,
    no_elevation: bool,
}

impl HealthUndoStep {
    pub fn new(ids: Option<Vec<String>>) -> Result<Self> {
        Ok(HealthUndoStep {
            ids,
            sys: Box::new(WinHealthSys),
            journal_path: HealthJournal::default_path()?,
            no_elevation: false,
        })
    }

    pub fn with(ids: Option<Vec<String>>, sys: Box<dyn HealthSys>, journal_path: PathBuf) -> Self {
        HealthUndoStep {
            ids,
            sys,
            journal_path,
            no_elevation: true,
        }
    }

    pub fn sys(&self) -> &dyn HealthSys {
        self.sys.as_ref()
    }

    fn plan(&self) -> Result<Vec<HealthChange>> {
        let journal = HealthJournal::load(&self.journal_path)?;
        Ok(journal
            .changes
            .into_iter()
            .rev()
            .filter(|c| self.ids.as_ref().is_none_or(|ids| ids.contains(&c.id)))
            .collect())
    }
}

impl Step for HealthUndoStep {
    fn title(&self) -> String {
        "Undo PC Health changes".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let plan = self.plan()?;
        let mut items: Vec<PreviewItem> = plan
            .iter()
            .map(|c| {
                PreviewItem::new(ItemKind::Change, &c.what, "back to how it was")
                    .admin(c.undo.needs_admin())
            })
            .collect();
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "Nothing to undo",
                "PC Health hasn't changed anything",
            ));
        }
        Ok(Preview {
            summary: format!("Undo {}", plural(plan.len(), "change")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let plan = self.plan()?;
        let mut journal = HealthJournal::load(&self.journal_path)?;
        let elevated = !self.no_elevation && crate::elevate::is_elevated();
        let mut done = 0;
        let mut warnings = Vec::new();
        let mut admin = Vec::new();
        for change in &plan {
            ctx.check_cancelled()?;
            if change.undo.needs_admin() && !elevated {
                admin.push(change.clone());
                continue;
            }
            match change.undo.apply(self.sys.as_mut()) {
                Ok(()) => {
                    journal.changes.retain(|c| c.id != change.id);
                    journal.save(&self.journal_path)?;
                    ctx.log(format!("PC Health undo: {}", change.what));
                    done += 1;
                }
                Err(_) if matches!(change.undo, Undo::Task { .. }) && !elevated => {
                    admin.push(change.clone())
                }
                Err(e) => warnings.push(format!("{}: {e}", change.what)),
            }
        }
        if !admin.is_empty() {
            if self.no_elevation {
                warnings.extend(admin.iter().map(|c| format!("{}: needs admin", c.what)));
            } else {
                let actions = admin
                    .iter()
                    .map(|c| crate::elevate::Action::HealthUndo {
                        undo: c.undo.clone(),
                    })
                    .collect();
                match crate::tweaks::Journal::default_path()
                    .and_then(|j| crate::elevate::run_elevated(actions, &j))
                {
                    Ok(result) => {
                        for (change, r) in admin.iter().zip(result.results) {
                            if r.ok {
                                journal.changes.retain(|c| c.id != change.id);
                                done += 1;
                            } else {
                                warnings.push(format!("{}: {}", change.what, r.message));
                            }
                        }
                        journal.save(&self.journal_path)?;
                    }
                    Err(e) => warnings.push(format!("Admin changes were skipped: {e}")),
                }
            }
        }
        let mut report = StepReport::new(format!("{} undone", plural(done, "change")));
        report.warnings = warnings;
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Cleanup

/// Files a cleanup target would delete.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CleanupSize {
    pub files: usize,
    pub bytes: u64,
    /// Files that couldn't be deleted (in use); only set by a cleanup run.
    pub skipped: usize,
}

fn expand_target(path: &str) -> Option<PathBuf> {
    let expanded = crate::paths::expand_env(path);
    if expanded.contains('%') || expanded.len() < 4 {
        return None;
    }
    let p = PathBuf::from(expanded);
    // Only inside the user's temp or local app data, never their root.
    let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?);
    let allowed = [std::env::temp_dir(), local];
    allowed
        .iter()
        .any(|root| p.starts_with(root) && (p != *root || path == "%TEMP%"))
        .then_some(p)
}

fn old_enough(meta: &std::fs::Metadata, min_age: Duration) -> bool {
    if min_age.is_zero() {
        return true;
    }
    meta.modified()
        .ok()
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age >= min_age)
}

/// Files in `root` (not following links) older than `min_age`.
fn files_in(root: &Path, min_age: Duration) -> Vec<(PathBuf, u64)> {
    walkdir::WalkDir::new(root)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            old_enough(&meta, min_age).then(|| (e.into_path(), meta.len()))
        })
        .collect()
}

pub fn measure(target: &CleanupTarget) -> CleanupSize {
    measure_paths(
        target,
        &target
            .paths
            .iter()
            .filter_map(|p| expand_target(p))
            .collect::<Vec<_>>(),
    )
}

fn measure_paths(target: &CleanupTarget, roots: &[PathBuf]) -> CleanupSize {
    let min_age = Duration::from_secs(target.min_age_hours * 3600);
    let mut size = CleanupSize::default();
    for root in roots {
        for (_, len) in files_in(root, min_age) {
            size.files += 1;
            size.bytes += len;
        }
    }
    size
}

/// Deletes the files (skipping ones in use), then empty folders below each
/// root. The roots themselves stay.
fn clean_paths(target: &CleanupTarget, roots: &[PathBuf]) -> CleanupSize {
    let min_age = Duration::from_secs(target.min_age_hours * 3600);
    let mut freed = CleanupSize::default();
    for root in roots {
        for (path, len) in files_in(root, min_age) {
            if std::fs::remove_file(&path).is_ok() {
                freed.files += 1;
                freed.bytes += len;
            } else {
                freed.skipped += 1;
            }
        }
        let dirs: Vec<PathBuf> = walkdir::WalkDir::new(root)
            .follow_links(false)
            .contents_first(true)
            .min_depth(1)
            .into_iter()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_type().is_dir())
            .map(|e| e.into_path())
            .collect();
        for dir in dirs {
            // Only succeeds when empty.
            let _ = std::fs::remove_dir(dir);
        }
    }
    freed
}

/// Clears temp files and shader caches.
pub struct CleanupStep {
    targets: Vec<(CleanupTarget, Vec<PathBuf>)>,
}

impl CleanupStep {
    /// Targets by id from `data/health.toml`.
    pub fn new(ids: &[String]) -> Self {
        let targets = data()
            .cleanup
            .iter()
            .filter(|t| ids.iter().any(|i| i.eq_ignore_ascii_case(&t.id)))
            .map(|t| {
                let roots = t.paths.iter().filter_map(|p| expand_target(p)).collect();
                (t.clone(), roots)
            })
            .collect();
        CleanupStep { targets }
    }

    /// For tests: explicit folders.
    pub fn with_roots(target: CleanupTarget, roots: Vec<PathBuf>) -> Self {
        CleanupStep {
            targets: vec![(target, roots)],
        }
    }
}

impl Step for CleanupStep {
    fn title(&self) -> String {
        "Clean up".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let mut total = 0;
        let items = self
            .targets
            .iter()
            .map(|(t, roots)| {
                let size = measure_paths(t, roots);
                total += size.bytes;
                let age = if t.min_age_hours > 0 {
                    format!(", older than {} h", t.min_age_hours)
                } else {
                    String::new()
                };
                PreviewItem::new(
                    ItemKind::Remove,
                    &t.name,
                    format!(
                        "{} in {}{age} · files in use are skipped",
                        format_bytes(size.bytes),
                        plural(size.files, "file")
                    ),
                )
            })
            .collect();
        Ok(Preview {
            summary: format!("Free about {}", format_bytes(total)),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let mut total = CleanupSize::default();
        let n = self.targets.len().max(1);
        for (i, (t, roots)) in self.targets.iter().enumerate() {
            ctx.check_cancelled()?;
            ctx.progress(i as f32 / n as f32, format!("Clearing {}…", t.name));
            let freed = clean_paths(t, roots);
            ctx.log(format!(
                "cleanup {}: {} files, {}, {} in use (skipped)",
                t.id,
                freed.files,
                format_bytes(freed.bytes),
                freed.skipped
            ));
            total.files += freed.files;
            total.bytes += freed.bytes;
            total.skipped += freed.skipped;
        }
        ctx.progress(1.0, "Done");
        let mut summary = format!(
            "Freed {} ({})",
            format_bytes(total.bytes),
            plural(total.files, "file")
        );
        if total.skipped > 0 {
            summary.push_str(&format!(
                " · {} in use, left alone",
                plural(total.skipped, "file")
            ));
        }
        Ok(StepReport::new(summary))
    }
}

/// Saves a snapshot: the new "fresh start" PC Health compares against.
#[derive(Debug, Default)]
pub struct SnapshotStep;

impl Step for SnapshotStep {
    fn title(&self) -> String {
        "Take a health snapshot".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        Ok(Preview {
            summary: "Remember what runs on this PC now".into(),
            items: vec![PreviewItem::new(
                ItemKind::Add,
                "Health snapshot",
                "startup apps, services, tasks and programs; PC Health shows what's new later",
            )],
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        ctx.progress(0.2, "Looking at what runs on this PC…");
        let snapshot = capture()?;
        let path = save(&snapshots_dir()?, &snapshot)?;
        ctx.log(format!("snapshot saved to {}", path.display()));
        Ok(StepReport::new(format!(
            "Snapshot saved: {}, {}, {}",
            plural(snapshot.startup.len(), "startup app"),
            plural(
                snapshot
                    .services
                    .iter()
                    .filter(|s| s.starts_automatically())
                    .count(),
                "automatic service"
            ),
            plural(snapshot.programs.len(), "program")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        step.run(&ctx).unwrap()
    }

    // Synthetic scan output in the shape PowerShell 5.1 prints.
    const SCAN: &str = r#"{"startup":[
        {"location":"HKCU Run","name":"ExampleLauncher","command":"\"C:\\Example\\launcher.exe\" -silent"},
        {"location":"Startup folder","name":"desktop","command":"x"}],
      "services":{"Name":"ExampleSvc","DisplayName":"Example Service","StartMode":"Auto","State":"Running"},
      "tasks":[{"TaskPath":"\\","TaskName":"Example Updater","State":"Ready"}],
      "programs":[{"DisplayName":"Example App","Publisher":"Example Inc.","DisplayVersion":"1.0"},
                  {"DisplayName":"Example App","Publisher":"Example Inc.","DisplayVersion":"1.0"},
                  {"DisplayName":null}],
      "apps":"Microsoft.BingNews","free":15000000000,"total":500000000000}"#;

    #[test]
    fn parses_a_scan() {
        let s = parse_snapshot(SCAN, "2026-11-29T10:00:00+00:00".into()).unwrap();
        assert_eq!(s.startup.len(), 1, "desktop.ini-style names are left out");
        assert!(s.startup[0].can_disable());
        assert_eq!(s.services[0].display, "Example Service");
        assert!(s.services[0].running);
        assert_eq!(s.tasks[0].path, r"\Example Updater");
        assert_eq!(s.tasks[0].name(), "Example Updater");
        assert_eq!(s.programs.len(), 1, "duplicates merged");
        assert_eq!(s.apps, ["Microsoft.BingNews"]);
        assert!(s.low_disk(), "15 GB free is below 20 GB");
    }

    #[test]
    fn drift_finds_what_is_new() {
        let now = parse_snapshot(SCAN, "2026-11-29T10:00:00+00:00".into()).unwrap();
        let base = Snapshot::default();
        let d = drift(&base, &now);
        assert_eq!(d.count(), 4);
        assert_eq!(drift(&now, &now).count(), 0);

        let mut later = now.clone();
        later.services[0].start = "Manual".into();
        later.tasks[0].state = "Disabled".into();
        let d = drift(&base, &later);
        assert!(d.services.is_empty(), "only automatic services count");
        assert!(d.tasks.is_empty(), "disabled tasks don't count");
    }

    #[test]
    fn apps_that_came_back() {
        let now = parse_snapshot(SCAN, String::new()).unwrap();
        let journal = crate::debloat::AppsJournal {
            removed: vec![
                crate::debloat::RemovedApp {
                    id: "Microsoft.BingNews".into(),
                    name: "Microsoft News".into(),
                    removed: String::new(),
                    store_id: None,
                },
                crate::debloat::RemovedApp {
                    id: "Clipchamp.Clipchamp".into(),
                    name: "Clipchamp".into(),
                    removed: String::new(),
                    store_id: None,
                },
            ],
        };
        let back = apps_back(&now, &journal);
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].name, "Microsoft News");
    }

    #[test]
    fn snapshots_save_and_load_newest() {
        let dir = tempfile::tempdir().unwrap();
        assert!(latest(dir.path()).is_none());
        let mut a = parse_snapshot(SCAN, "2026-11-01T10:00:00+00:00".into()).unwrap();
        save(dir.path(), &a).unwrap();
        a.taken = "2026-11-20T10:00:00+00:00".into();
        a.programs.clear();
        save(dir.path(), &a).unwrap();
        assert_eq!(latest(dir.path()).unwrap(), a);
        assert_eq!(
            oldest(dir.path()).unwrap().taken,
            "2026-11-01T10:00:00+00:00"
        );
    }

    #[test]
    fn drift_fixes_skip_shortcuts_and_protected_services() {
        let svc = |name: &str| ServiceInfo {
            name: name.into(),
            display: name.into(),
            start: "Auto".into(),
            running: true,
        };
        let d = Drift {
            startup: vec![
                StartupItem {
                    location: "HKCU Run".into(),
                    name: "ExampleRun".into(),
                    command: "notepad.exe".into(),
                },
                StartupItem {
                    location: "Startup folder".into(),
                    name: "Example.lnk".into(),
                    command: r"C:\Startup\Example.lnk".into(),
                },
            ],
            services: vec![svc("ExampleSvc"), svc("wuauserv")],
            tasks: vec![TaskInfo {
                path: r"\ExampleTask".into(),
                state: "Ready".into(),
            }],
            programs: vec![],
        };
        assert_eq!(
            d.fixes(),
            vec![
                Fix::DisableStartup {
                    location: "HKCU Run".into(),
                    name: "ExampleRun".into()
                },
                Fix::ServiceManual {
                    name: "ExampleSvc".into()
                },
                Fix::DisableTask {
                    path: r"\ExampleTask".into()
                },
            ]
        );
    }

    #[test]
    fn fixes_refuse_protected_things() {
        assert!(
            Fix::ServiceManual {
                name: "wuauserv".into()
            }
            .check()
            .is_err()
        );
        assert!(
            Fix::ServiceManual {
                name: "WinDefend".into()
            }
            .check()
            .is_err()
        );
        assert!(
            Fix::ServiceManual {
                name: "ExampleSvc".into()
            }
            .check()
            .is_ok()
        );
        assert!(
            Fix::DisableTask {
                path: r"\Microsoft\Windows\X".into()
            }
            .check()
            .is_err()
        );
        assert!(
            Fix::DisableTask {
                path: "NoSlash".into()
            }
            .check()
            .is_err()
        );
        assert!(
            Fix::DisableStartup {
                location: "Startup folder".into(),
                name: "x".into()
            }
            .check()
            .is_err(),
            "shortcuts are the user's files"
        );
        assert!(data().cleanup.iter().all(|t| !t.paths.is_empty()));
    }

    #[test]
    fn fix_and_undo_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("h.toml");
        let mut sys = FakeHealthSys::default().with_run("HKCU Run", "ExampleLauncher", "x.exe");
        sys.services
            .insert("examplesvc".into(), StartMode::Automatic);
        sys.tasks.insert(r"\Example Updater".into());
        let fixes = vec![
            Fix::DisableStartup {
                location: "HKCU Run".into(),
                name: "ExampleLauncher".into(),
            },
            Fix::ServiceManual {
                name: "ExampleSvc".into(),
            },
            Fix::DisableTask {
                path: r"\Example Updater".into(),
            },
        ];
        let mut step = HealthFixStep::with(fixes, Box::new(sys), journal.clone());
        let preview = step.preview().unwrap();
        assert_eq!(preview.items.len(), 3);
        assert!(preview.items[1].needs_admin);
        let report = ctx_run(&mut step);
        // The service needs admin, which tests never ask for.
        assert_eq!(report.summary, "2 things changed");
        assert_eq!(report.warnings.len(), 1);
        let fake: &FakeHealthSys = step.sys().as_any().unwrap().downcast_ref().unwrap();
        assert!(!fake.has_run("HKCU Run", "ExampleLauncher"));
        assert!(fake.disabled_tasks.contains(r"\Example Updater"));
        let saved = HealthJournal::load(&journal).unwrap();
        assert_eq!(saved.changes.len(), 2);

        let mut undo = HealthUndoStep::with(None, Box::new(fake.clone()), journal.clone());
        assert_eq!(undo.preview().unwrap().summary, "Undo 2 changes");
        let report = ctx_run(&mut undo);
        assert_eq!(report.summary, "2 changes undone");
        let fake: &FakeHealthSys = undo.sys().as_any().unwrap().downcast_ref().unwrap();
        assert!(fake.has_run("HKCU Run", "ExampleLauncher"));
        assert!(fake.disabled_tasks.is_empty());
        assert!(HealthJournal::load(&journal).unwrap().changes.is_empty());
    }

    #[test]
    fn service_fix_with_fake_and_undo_types() {
        let mut sys = FakeHealthSys::default();
        sys.services
            .insert("examplesvc".into(), StartMode::AutomaticDelayed);
        let undo = Fix::ServiceManual {
            name: "ExampleSvc".into(),
        }
        .apply(&mut sys)
        .unwrap();
        assert_eq!(sys.services["examplesvc"], StartMode::Manual);
        let text = serde_json::to_string(&undo).unwrap();
        let back: Undo = serde_json::from_str(&text).unwrap();
        back.apply(&mut sys).unwrap();
        assert_eq!(sys.services["examplesvc"], StartMode::AutomaticDelayed);
        assert_eq!(from_hex(&to_hex(b"abc")).unwrap(), b"abc");
    }

    #[test]
    fn cleanup_deletes_old_files_only_inside_the_folder() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(cache.join("sub")).unwrap();
        std::fs::write(cache.join("a.bin"), vec![0u8; 100]).unwrap();
        std::fs::write(cache.join("sub").join("b.bin"), vec![0u8; 50]).unwrap();
        let outside = dir.path().join("keep.txt");
        std::fs::write(&outside, "keep").unwrap();
        let target = CleanupTarget {
            id: "test".into(),
            name: "Test cache".into(),
            paths: vec![],
            min_age_hours: 0,
        };
        let mut step = CleanupStep::with_roots(target.clone(), vec![cache.clone()]);
        let preview = step.preview().unwrap();
        assert!(preview.items[0].detail.contains("2 files"));
        let report = ctx_run(&mut step);
        assert!(report.summary.contains("2 files"));
        assert!(cache.is_dir(), "the folder itself stays");
        assert!(!cache.join("sub").exists(), "empty subfolders go");
        assert!(outside.is_file());

        // Recent files are kept when there's a minimum age.
        std::fs::write(cache.join("new.bin"), "x").unwrap();
        let old_only = CleanupTarget {
            min_age_hours: 24,
            ..target
        };
        assert_eq!(
            measure_paths(&old_only, std::slice::from_ref(&cache)).files,
            0
        );
    }

    #[test]
    fn cleanup_reports_files_in_use() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("free.bin"), "x").unwrap();
        let locked_path = cache.join("locked.bin");
        std::fs::write(&locked_path, "y").unwrap();
        // No FILE_SHARE_DELETE: deleting fails while this handle is open.
        let _locked = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked_path)
            .unwrap();
        let target = CleanupTarget {
            id: "test".into(),
            name: "Test cache".into(),
            paths: vec![],
            min_age_hours: 0,
        };
        let mut step = CleanupStep::with_roots(target, vec![cache.clone()]);
        let report = ctx_run(&mut step);
        assert!(
            report.summary.contains("1 file in use"),
            "{}",
            report.summary
        );
        assert!(locked_path.is_file());
        assert!(!cache.join("free.bin").exists());
    }

    #[test]
    fn cleanup_paths_stay_inside_safe_roots() {
        assert!(expand_target("%TEMP%").is_some());
        assert!(
            expand_target("%LOCALAPPDATA%").is_none(),
            "never the whole folder"
        );
        assert!(expand_target(r"%NOSUCHVAR%\x").is_none());
        assert!(expand_target(r"C:\Windows").is_none());
        assert!(HealthData::parse(
            "low_disk_gb = 1\nlow_disk_percent = 1\nprotected_services = []\n[[cleanup]]\nid = \"x\"\nname = \"x\"\npaths = ['C:\\Windows']\n"
        )
        .is_err());
    }

    #[test]
    fn scans_this_pc_read_only() {
        let s = capture().unwrap();
        assert!(!s.services.is_empty());
        assert!(s.disk_total > 0);
    }
}
