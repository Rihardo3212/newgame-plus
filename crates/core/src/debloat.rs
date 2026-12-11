//! Removing preinstalled apps (Debloat & Optimize, PLAN.md 5.5), with a
//! journal so every removal can be undone by reinstalling from the Store.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::backup_dir::plural;
use crate::error::{Error, Result};
use crate::job::{ItemKind, ManualItem, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::process;
use crate::tweaks::Preset;

const DEBLOAT_DATA: &str = include_str!("../../../data/debloat.toml");

/// A preinstalled app from `data/debloat.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DebloatApp {
    /// Appx package name.
    pub id: String,
    pub name: String,
    pub preset: Preset,
    /// Microsoft Store product ID, for reinstalling.
    #[serde(default)]
    pub store_id: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Protected {
    #[serde(default)]
    apps: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct DebloatCatalog {
    #[serde(rename = "app")]
    pub apps: Vec<DebloatApp>,
    #[serde(default)]
    protected: Protected,
}

impl DebloatCatalog {
    pub fn parse(text: &str) -> Result<DebloatCatalog> {
        let c: DebloatCatalog =
            toml::from_str(text).map_err(|e| Error::parse("debloat.toml", e))?;
        let mut ids = BTreeSet::new();
        for a in &c.apps {
            if !valid_package_name(&a.id) {
                return Err(Error::parse("debloat.toml", format!("bad id {}", a.id)));
            }
            if !ids.insert(a.id.to_lowercase()) {
                return Err(Error::parse(
                    "debloat.toml",
                    format!("duplicate id {}", a.id),
                ));
            }
            if c.is_protected(&a.id) {
                return Err(Error::parse(
                    "debloat.toml",
                    format!("{} is on the protected list", a.id),
                ));
            }
            if a.preset == Preset::Light {
                return Err(Error::parse(
                    "debloat.toml",
                    format!("{}: Light never removes apps", a.id),
                ));
            }
        }
        Ok(c)
    }

    /// Whether a package must never be removed. `*` matches anything.
    pub fn is_protected(&self, package: &str) -> bool {
        let package = package.to_lowercase();
        self.protected.apps.iter().any(|p| {
            let p = p.to_lowercase();
            match p.strip_suffix('*') {
                Some(prefix) => package.starts_with(prefix),
                None => package == p,
            }
        })
    }

    pub fn find(&self, id: &str) -> Option<&DebloatApp> {
        self.apps.iter().find(|a| a.id.eq_ignore_ascii_case(id))
    }

    /// Apps a preset removes, minus `keep` (patterns, like the protected list).
    pub fn for_preset(&self, preset: Preset, keep: &[String]) -> Vec<String> {
        self.apps
            .iter()
            .filter(|a| preset.includes(a.preset))
            .filter(|a| !matches_any(keep, &a.id))
            .map(|a| a.id.clone())
            .collect()
    }
}

fn matches_any(patterns: &[String], package: &str) -> bool {
    let package = package.to_lowercase();
    patterns.iter().any(|p| {
        let p = p.trim().to_lowercase();
        match p.strip_suffix('*') {
            Some(prefix) => package.starts_with(prefix),
            None => package == p,
        }
    })
}

/// The built-in catalog.
pub fn catalog() -> &'static DebloatCatalog {
    static CATALOG: OnceLock<DebloatCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| DebloatCatalog::parse(DEBLOAT_DATA).expect("data/debloat.toml is valid"))
}

/// Appx package names: letters, digits, `.`, `-` and `_` (so they are safe
/// inside a PowerShell command).
pub fn valid_package_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

fn valid_store_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_alphanumeric())
}

// ---------------------------------------------------------------------------
// The Appx system, behind a trait

/// A package installed for the current user.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct InstalledPackage {
    #[serde(rename = "Name")]
    pub name: String,
    #[serde(rename = "NonRemovable", default)]
    pub non_removable: bool,
}

pub trait Appx: Send {
    /// Packages installed for the current user (frameworks left out).
    fn installed(&self) -> Result<Vec<InstalledPackage>>;
    /// Removes a package for the current user.
    fn remove(&mut self, package: &str) -> Result<()>;
    /// Removes the provisioned copy, so new user accounts don't get it.
    /// Needs admin. `Ok(false)`: there was none.
    fn remove_provisioned(&mut self, package: &str) -> Result<bool>;
    /// Installs a Store app with winget.
    fn reinstall(&mut self, store_id: &str, cancel: &AtomicBool) -> Result<()>;
    /// winget is there, so [`Appx::reinstall`] can work.
    fn can_reinstall(&self) -> bool {
        true
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }
}

/// The real thing, through PowerShell and winget.
#[derive(Debug, Default)]
pub struct WinAppx;

impl Appx for WinAppx {
    fn installed(&self) -> Result<Vec<InstalledPackage>> {
        process::powershell_json(
            "Get-AppxPackage | Where-Object { -not $_.IsFramework } | Select-Object Name, NonRemovable",
        )
    }

    fn remove(&mut self, package: &str) -> Result<()> {
        if !valid_package_name(package) {
            return Err(Error::msg(format!("not a package name: {package}")));
        }
        process::powershell(&format!(
            "$ErrorActionPreference = 'Stop'; Get-AppxPackage -Name {} | Remove-AppxPackage",
            process::ps_quote(package)
        ))
        .map(|_| ())
    }

    fn remove_provisioned(&mut self, package: &str) -> Result<bool> {
        if !valid_package_name(package) {
            return Err(Error::msg(format!("not a package name: {package}")));
        }
        let out = process::powershell(&format!(
            "$ErrorActionPreference = 'Stop'
             $p = Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq {}
             if ($p) {{ $p | Remove-AppxProvisionedPackage -Online | Out-Null; 'removed' }} else {{ 'none' }}",
            process::ps_quote(package)
        ))?;
        Ok(out.stdout.contains("removed"))
    }

    fn can_reinstall(&self) -> bool {
        crate::apps::winget_version().is_ok()
    }

    fn reinstall(&mut self, store_id: &str, cancel: &AtomicBool) -> Result<()> {
        if !valid_store_id(store_id) {
            return Err(Error::msg(format!("not a Store ID: {store_id}")));
        }
        let mut cmd = crate::apps::winget_command();
        cmd.args([
            "install",
            "--id",
            store_id,
            "--exact",
            "--source",
            "msstore",
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--disable-interactivity",
        ]);
        let mut last = String::new();
        // The Store's install queue can get stuck (seen on a fresh install:
        // winget waited on it for over 15 minutes with nothing downloading).
        // A changing download percentage counts as progress.
        let out = process::run_streaming_idle(cmd, cancel, STORE_IDLE_LIMIT, |line| {
            if line.chars().any(|c| c.is_alphabetic()) && !line.contains('█') && !line.contains('▒')
            {
                last = line.to_string();
            }
        })
        .map_err(|e| match e {
            Error::Command { message, .. } if message.contains("no progress") => Error::msg(format!(
                "the Microsoft Store didn't finish it ({message}). It stays on the list; undo again later."
            )),
            e => e,
        })?;
        match out.code {
            Some(0) => Ok(()),
            Some(code) if crate::apps::ALREADY_INSTALLED.contains(&code) => Ok(()),
            Some(code) => Err(Error::msg(if last.is_empty() {
                format!("winget exit code 0x{:08X}", code as u32)
            } else {
                last
            })),
            None => Err(Error::msg("winget stopped unexpectedly")),
        }
    }
}

/// In-memory packages, for tests.
#[derive(Debug, Clone, Default)]
pub struct FakeAppx {
    pub installed: Vec<String>,
    pub provisioned: Vec<String>,
    /// Store IDs "installed" by [`Appx::reinstall`].
    pub reinstalled: Vec<String>,
    /// Acts as if winget were missing.
    pub no_winget: bool,
}

impl FakeAppx {
    pub fn with(mut self, package: &str) -> Self {
        self.installed.push(package.into());
        self.provisioned.push(package.into());
        self
    }
}

impl Appx for FakeAppx {
    fn installed(&self) -> Result<Vec<InstalledPackage>> {
        Ok(self
            .installed
            .iter()
            .map(|n| InstalledPackage {
                name: n.clone(),
                non_removable: false,
            })
            .collect())
    }
    fn remove(&mut self, package: &str) -> Result<()> {
        let before = self.installed.len();
        self.installed.retain(|p| !p.eq_ignore_ascii_case(package));
        if before == self.installed.len() {
            return Err(Error::msg(format!("{package} isn't installed")));
        }
        Ok(())
    }
    fn remove_provisioned(&mut self, package: &str) -> Result<bool> {
        let before = self.provisioned.len();
        self.provisioned
            .retain(|p| !p.eq_ignore_ascii_case(package));
        Ok(before != self.provisioned.len())
    }
    fn can_reinstall(&self) -> bool {
        !self.no_winget
    }
    fn reinstall(&mut self, store_id: &str, _cancel: &AtomicBool) -> Result<()> {
        self.reinstalled.push(store_id.into());
        if let Some(app) = catalog()
            .apps
            .iter()
            .find(|a| a.store_id.as_deref() == Some(store_id))
        {
            self.installed.push(app.id.clone());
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
pub struct RemovedApp {
    pub id: String,
    pub name: String,
    pub removed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub store_id: Option<String>,
}

/// Apps NewGame+ removed: `%LOCALAPPDATA%\NewGamePlus\apps-removed.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppsJournal {
    #[serde(default)]
    pub removed: Vec<RemovedApp>,
}

impl AppsJournal {
    pub fn default_path() -> Result<PathBuf> {
        crate::paths::local_data_dir()
            .map(|d| d.join("apps-removed.toml"))
            .map_err(|e| Error::msg(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<AppsJournal> {
        if path.is_file() {
            crate::error::read_toml(path)
        } else {
            Ok(AppsJournal::default())
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            crate::error::create_dir_all(parent)?;
        }
        crate::error::write_toml(path, self)
    }

    fn record(&mut self, app: &DebloatApp) {
        if !self
            .removed
            .iter()
            .any(|r| r.id.eq_ignore_ascii_case(&app.id))
        {
            self.removed.push(RemovedApp {
                id: app.id.clone(),
                name: app.name.clone(),
                removed: chrono::Local::now().to_rfc3339(),
                store_id: app.store_id.clone(),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Remove step

#[derive(Debug, Clone, PartialEq, Eq)]
enum RemovePlan {
    Remove(DebloatApp),
    NotInstalled(DebloatApp),
    Protected(String),
    Unknown(String),
}

/// Removes the chosen preinstalled apps.
pub struct RemoveApps {
    ids: Vec<String>,
    appx: Box<dyn Appx>,
    journal_path: PathBuf,
    installed: Option<Vec<InstalledPackage>>,
}

impl RemoveApps {
    pub fn new(ids: Vec<String>) -> Result<Self> {
        Ok(Self::with(
            ids,
            Box::new(WinAppx),
            AppsJournal::default_path()?,
        ))
    }

    pub fn with(ids: Vec<String>, appx: Box<dyn Appx>, journal_path: PathBuf) -> Self {
        let mut seen = BTreeSet::new();
        let ids = ids
            .into_iter()
            .filter(|id| seen.insert(id.to_lowercase()))
            .collect();
        RemoveApps {
            ids,
            appx,
            journal_path,
            installed: None,
        }
    }

    pub fn appx(&self) -> &dyn Appx {
        self.appx.as_ref()
    }

    fn plan(&mut self) -> Result<Vec<RemovePlan>> {
        if self.installed.is_none() {
            self.installed = Some(self.appx.installed()?);
        }
        let installed = self.installed.as_deref().unwrap_or_default();
        let cat = catalog();
        Ok(self
            .ids
            .iter()
            .map(|id| {
                if cat.is_protected(id) {
                    return RemovePlan::Protected(id.clone());
                }
                let Some(app) = cat.find(id) else {
                    return RemovePlan::Unknown(id.clone());
                };
                match installed.iter().find(|p| p.name.eq_ignore_ascii_case(id)) {
                    Some(p) if !p.non_removable => RemovePlan::Remove(app.clone()),
                    _ => RemovePlan::NotInstalled(app.clone()),
                }
            })
            .collect())
    }
}

impl Step for RemoveApps {
    fn title(&self) -> String {
        "Remove apps".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let plan = self.plan()?;
        let mut count = 0;
        let items = plan
            .iter()
            .map(|p| match p {
                RemovePlan::Remove(a) => {
                    count += 1;
                    let undo = if a.store_id.is_some() {
                        "undo reinstalls it from the Microsoft Store"
                    } else {
                        "not in the Store; undo can't bring it back"
                    };
                    PreviewItem::new(
                        ItemKind::Remove,
                        &a.name,
                        format!("for you and new user accounts · {undo}"),
                    )
                    .admin(true)
                }
                RemovePlan::NotInstalled(a) => {
                    PreviewItem::new(ItemKind::Info, &a.name, "not installed")
                }
                RemovePlan::Protected(id) => {
                    PreviewItem::new(ItemKind::Warning, id, "protected; never removed")
                }
                RemovePlan::Unknown(id) => PreviewItem::new(
                    ItemKind::Warning,
                    id,
                    "not on NewGame+'s list of removable apps; skipped",
                ),
            })
            .collect();
        Ok(Preview {
            summary: format!("Remove {}", plural(count, "app")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let plan = self.plan()?;
        let mut journal = AppsJournal::load(&self.journal_path)?;
        let to_remove: Vec<&DebloatApp> = plan
            .iter()
            .filter_map(|p| match p {
                RemovePlan::Remove(a) => Some(a),
                _ => None,
            })
            .collect();
        let total = to_remove.len().max(1);
        let mut removed = Vec::new();
        let mut warnings = Vec::new();
        for (i, app) in to_remove.iter().enumerate() {
            ctx.check_cancelled()?;
            ctx.progress(
                i as f32 / total as f32 * 0.8,
                format!("Removing {}…", app.name),
            );
            match self.appx.remove(&app.id) {
                Ok(()) => {
                    ctx.log(format!("removed {} for the current user", app.id));
                    journal.record(app);
                    journal.save(&self.journal_path)?;
                    removed.push(app.id.clone());
                }
                Err(e) => {
                    ctx.log(format!("could not remove {}: {e}", app.id));
                    warnings.push(format!("{}: {e}", app.name));
                }
            }
        }
        if !removed.is_empty() {
            ctx.progress(0.85, "Removing the copies for new user accounts…");
            let result = if crate::elevate::is_elevated() {
                let mut fails = Vec::new();
                for id in &removed {
                    if let Err(e) = self.appx.remove_provisioned(id) {
                        fails.push(format!("{id}: {e}"));
                    }
                }
                Ok(fails)
            } else {
                let actions = removed
                    .iter()
                    .map(|id| crate::elevate::Action::RemoveProvisionedApp { id: id.clone() })
                    .collect();
                crate::tweaks::Journal::default_path()
                    .and_then(|j| crate::elevate::run_elevated(actions, &j))
                    .map(|r| {
                        r.results
                            .into_iter()
                            .filter(|r| !r.ok)
                            .map(|r| format!("{}: {}", r.action, r.message))
                            .collect()
                    })
            };
            match result {
                Ok(fails) => warnings.extend(fails),
                Err(e) => warnings.push(format!(
                    "Removed for you, but new user accounts may still get these apps: {e}"
                )),
            }
        }
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!("{} removed", plural(removed.len(), "app")));
        report.warnings = warnings;
        Ok(report)
    }
}

// ---------------------------------------------------------------------------
// Reinstall (undo) step

/// How long a Store reinstall may show no progress before it is stopped.
const STORE_IDLE_LIMIT: std::time::Duration = std::time::Duration::from_secs(20 * 60);

/// Right after Windows is installed, App Installer (winget) can take a while
/// to show up; until then nothing can be reinstalled.
const NO_WINGET: &str = "winget isn't ready yet. Update App Installer from the Microsoft Store \
     (or wait a few minutes after a fresh install), then undo again; the apps stay on the list.";

/// Puts removed apps back from the Microsoft Store.
pub struct ReinstallApps {
    /// `None`: everything in the journal.
    ids: Option<Vec<String>>,
    appx: Box<dyn Appx>,
    journal_path: PathBuf,
}

impl ReinstallApps {
    pub fn new(ids: Option<Vec<String>>) -> Result<Self> {
        Ok(Self::with(
            ids,
            Box::new(WinAppx),
            AppsJournal::default_path()?,
        ))
    }

    pub fn with(ids: Option<Vec<String>>, appx: Box<dyn Appx>, journal_path: PathBuf) -> Self {
        ReinstallApps {
            ids,
            appx,
            journal_path,
        }
    }

    pub fn appx(&self) -> &dyn Appx {
        self.appx.as_ref()
    }

    /// Whether any removed app can be put back.
    pub fn anything_to_undo() -> bool {
        AppsJournal::default_path()
            .and_then(|p| AppsJournal::load(&p))
            .map(|j| !j.removed.is_empty())
            .unwrap_or(false)
    }

    fn plan(&self) -> Result<Vec<RemovedApp>> {
        let journal = AppsJournal::load(&self.journal_path)?;
        Ok(journal
            .removed
            .into_iter()
            .rev()
            .filter(|r| match &self.ids {
                None => true,
                Some(ids) => ids.iter().any(|i| i.eq_ignore_ascii_case(&r.id)),
            })
            .collect())
    }
}

impl Step for ReinstallApps {
    fn title(&self) -> String {
        "Reinstall removed apps".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let plan = self.plan()?;
        let mut items: Vec<PreviewItem> = plan
            .iter()
            .map(|r| match &r.store_id {
                Some(id) => PreviewItem::new(
                    ItemKind::Add,
                    &r.name,
                    format!("from the Microsoft Store ({id})"),
                ),
                None => PreviewItem::new(
                    ItemKind::Manual,
                    &r.name,
                    "not in the Store; reinstall it yourself if you need it",
                ),
            })
            .collect();
        if items.is_empty() {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "Nothing to reinstall",
                "NewGame+ hasn't removed any apps on this PC",
            ));
        }
        let n = plan.iter().filter(|r| r.store_id.is_some()).count();
        if n > 0 && !self.appx.can_reinstall() {
            items.insert(
                0,
                PreviewItem::new(ItemKind::Warning, "winget is missing", NO_WINGET),
            );
        }
        Ok(Preview {
            summary: format!("Reinstall {}", plural(n, "app")),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let plan = self.plan()?;
        let mut journal = AppsJournal::load(&self.journal_path)?;
        let total = plan.len().max(1);
        let mut done = 0;
        let mut report = StepReport::default();
        let winget = plan.iter().all(|r| r.store_id.is_none()) || self.appx.can_reinstall();
        if !winget {
            ctx.log("winget is missing; nothing reinstalled");
            report.warnings.push(NO_WINGET.into());
            report.summary = "0 apps reinstalled".into();
            return Ok(report);
        }
        for (i, r) in plan.iter().enumerate() {
            ctx.check_cancelled()?;
            ctx.progress(i as f32 / total as f32, format!("Reinstalling {}…", r.name));
            let result = match &r.store_id {
                Some(id) => self.appx.reinstall(id, ctx.cancel_flag()),
                None => {
                    report.manual.push(ManualItem {
                        name: r.name.clone(),
                        detail: "Not in the Microsoft Store any more".into(),
                        url: None,
                    });
                    Ok(())
                }
            };
            match result {
                Ok(()) => {
                    if r.store_id.is_some() {
                        done += 1;
                        ctx.log(format!("reinstalled {}", r.id));
                    }
                    journal.removed.retain(|x| x.id != r.id);
                    journal.save(&self.journal_path)?;
                }
                Err(e) => report.warnings.push(format!("{}: {e}", r.name)),
            }
        }
        ctx.progress(1.0, "Done");
        report.summary = format!("{} reinstalled", plural(done, "app"));
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        step.run(&ctx).unwrap()
    }

    fn fake(step: &dyn Appx) -> &FakeAppx {
        step.as_any().and_then(|a| a.downcast_ref()).unwrap()
    }

    #[test]
    fn built_in_catalog_is_valid_and_safe() {
        let c = catalog();
        assert!(c.apps.len() >= 10);
        for must in [
            "Microsoft.WindowsStore",
            "Microsoft.DesktopAppInstaller",
            "Microsoft.SecHealthUI",
            "Microsoft.VCLibs.140.00",
            "Microsoft.UI.Xaml.2.8",
            "Microsoft.NET.Native.Framework.2.2",
        ] {
            assert!(c.is_protected(must), "{must} must be protected");
        }
        assert!(!c.is_protected("Microsoft.BingNews"));
        for a in &c.apps {
            if let Some(id) = &a.store_id {
                assert!(valid_store_id(id), "{}", a.id);
            }
        }
    }

    #[test]
    fn protected_apps_are_rejected_in_the_data() {
        let text = r#"
[[app]]
id = "Microsoft.WindowsStore"
name = "Store"
preset = "custom"
[protected]
apps = ["Microsoft.WindowsStore"]
"#;
        assert!(DebloatCatalog::parse(text).is_err());
        let text = "[[app]]\nid = \"a b\"\nname = \"x\"\npreset = \"custom\"\n";
        assert!(DebloatCatalog::parse(text).is_err(), "unsafe name");
    }

    #[test]
    fn presets_and_keep_list() {
        let c = catalog();
        assert!(c.for_preset(Preset::Light, &[]).is_empty());
        let rec = c.for_preset(Preset::Recommended, &[]);
        assert!(rec.contains(&"Microsoft.BingNews".to_string()));
        assert!(!rec.contains(&"MSTeams".to_string()), "custom only");
        let kept = c.for_preset(Preset::Recommended, &["microsoft.bing*".into()]);
        assert!(!kept.iter().any(|i| i.starts_with("Microsoft.Bing")));
        assert!(kept.contains(&"Clipchamp.Clipchamp".to_string()));
    }

    #[test]
    fn package_names_are_checked() {
        assert!(valid_package_name("Microsoft.BingNews"));
        assert!(valid_package_name("7EE7776C.LinkedInforWindows"));
        assert!(!valid_package_name("x'; Remove-Item"));
        assert!(!valid_package_name(""));
    }

    #[test]
    fn remove_then_reinstall() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("apps.toml");
        let appx = FakeAppx::default()
            .with("Microsoft.BingNews")
            .with("Microsoft.WindowsMaps");
        let mut step = RemoveApps::with(
            vec![
                "Microsoft.BingNews".into(),
                "Microsoft.WindowsMaps".into(),
                "Clipchamp.Clipchamp".into(),
                "Microsoft.WindowsStore".into(),
                "Some.Thing".into(),
            ],
            Box::new(appx),
            journal.clone(),
        );
        let preview = step.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(
            kinds,
            [
                ItemKind::Remove,
                ItemKind::Remove,
                ItemKind::Info,
                ItemKind::Warning,
                ItemKind::Warning
            ]
        );
        assert_eq!(preview.summary, "Remove 2 apps");
        assert!(preview.items[1].detail.contains("can't bring it back"));

        // The test process isn't elevated, so the provisioned copies go
        // through the elevated helper, which isn't there: a warning, not a
        // failure. The user copies are gone and recorded.
        let mut step = RemoveApps::with(
            vec!["Microsoft.BingNews".into(), "Microsoft.WindowsMaps".into()],
            Box::new(
                FakeAppx::default()
                    .with("Microsoft.BingNews")
                    .with("Microsoft.WindowsMaps"),
            ),
            journal.clone(),
        );
        let report = remove_without_elevation(&mut step);
        assert_eq!(report, "2 apps removed");
        assert!(fake(step.appx()).installed.is_empty());
        let saved = AppsJournal::load(&journal).unwrap();
        assert_eq!(saved.removed.len(), 2);

        // Without winget: a warning, nothing reinstalled, the list is kept.
        let no_winget = FakeAppx {
            no_winget: true,
            ..FakeAppx::default()
        };
        let mut undo = ReinstallApps::with(None, Box::new(no_winget), journal.clone());
        let preview = undo.preview().unwrap();
        assert_eq!(preview.items[0].kind, ItemKind::Warning);
        let report = ctx_run(&mut undo);
        assert_eq!(report.summary, "0 apps reinstalled");
        assert!(report.warnings[0].contains("winget"));
        assert!(fake(undo.appx()).reinstalled.is_empty());
        let kept = AppsJournal::load(&journal).unwrap();
        assert_eq!(kept.removed.len(), 2, "nothing is taken off the list");

        let mut undo = ReinstallApps::with(None, Box::new(FakeAppx::default()), journal.clone());
        let preview = undo.preview().unwrap();
        let kinds: Vec<ItemKind> = preview.items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, [ItemKind::Manual, ItemKind::Add], "newest first");
        assert_eq!(preview.summary, "Reinstall 1 app");
        let report = ctx_run(&mut undo);
        assert_eq!(report.summary, "1 app reinstalled");
        assert_eq!(report.manual.len(), 1, "Maps is listed to do by hand");
        assert_eq!(fake(undo.appx()).reinstalled, ["9WZDNCRFHVFW"]);
        assert!(AppsJournal::load(&journal).unwrap().removed.is_empty());
    }

    /// Runs the user part of a removal; the elevated part is left out because
    /// a test must never show a UAC prompt.
    fn remove_without_elevation(step: &mut RemoveApps) -> String {
        let plan = step.plan().unwrap();
        let mut journal = AppsJournal::load(&step.journal_path).unwrap();
        let mut n = 0;
        for p in plan {
            if let RemovePlan::Remove(a) = p {
                step.appx.remove(&a.id).unwrap();
                journal.record(&a);
                n += 1;
            }
        }
        journal.save(&step.journal_path).unwrap();
        format!("{} removed", plural(n, "app"))
    }

    #[test]
    fn lists_this_pcs_packages_read_only() {
        let list = WinAppx.installed().unwrap();
        assert!(
            list.iter()
                .any(|p| p.name == "Microsoft.WindowsStore" || !p.name.is_empty())
        );
    }
}
