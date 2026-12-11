//! Game saves, backed up and restored by [Ludusavi](https://github.com/mtkennerly/ludusavi).
//!
//! Ludusavi isn't bundled. It is found next to `ngplus.exe`, in the backup's
//! `tools\` folder, on PATH or in winget's folders, and downloaded with winget
//! when it is missing. NewGame+ runs it with `--api` and reads the JSON.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, Preview, PreviewItem, Step, StepContext, StepReport};
use crate::paths::format_bytes;
use crate::process;

const TOOLS_DATA: &str = include_str!("../../../data/tools.toml");

/// Where Ludusavi comes from (`data/tools.toml`).
#[derive(Debug, Clone, Deserialize)]
pub struct LudusaviInfo {
    pub winget_id: String,
    pub exe: String,
    pub homepage: String,
}

pub fn ludusavi_info() -> LudusaviInfo {
    #[derive(Deserialize)]
    struct Tools {
        ludusavi: LudusaviInfo,
    }
    toml::from_str::<Tools>(TOOLS_DATA)
        .expect("data/tools.toml is valid")
        .ludusavi
}

// ---------------------------------------------------------------------------
// Finding and installing Ludusavi

/// Looks for `ludusavi.exe`: next to `ngplus.exe`, in the backup's `tools\`,
/// on PATH, then in winget's folders.
pub fn find_ludusavi(backup: Option<&BackupDir>) -> Option<PathBuf> {
    let exe = ludusavi_info().exe;
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(dir) = crate::paths::exe_dir() {
        candidates.push(dir.join(&exe));
    }
    if let Some(b) = backup {
        candidates.push(b.tools_dir().join(&exe));
    }
    if let Some(path) = std::env::var_os("PATH") {
        candidates.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let winget = PathBuf::from(local).join("Microsoft").join("WinGet");
        candidates.push(winget.join("Links").join(&exe));
        candidates.extend(winget_package_dirs(&winget.join("Packages")).map(|d| d.join(&exe)));
    }
    candidates.into_iter().find(|p| p.is_file())
}

/// `...\WinGet\Packages\mtkennerly.ludusavi_*` folders.
fn winget_package_dirs(packages: &Path) -> impl Iterator<Item = PathBuf> {
    let prefix = format!("{}_", ludusavi_info().winget_id.to_lowercase());
    std::fs::read_dir(packages)
        .into_iter()
        .flatten()
        .flatten()
        .filter(move |e| {
            e.file_name()
                .to_string_lossy()
                .to_lowercase()
                .starts_with(&prefix)
        })
        .map(|e| e.path())
}

/// Downloads Ludusavi with winget and returns where it ended up.
pub fn install_ludusavi(cancel: &AtomicBool, mut on_line: impl FnMut(&str)) -> Result<PathBuf> {
    crate::apps::winget_version()?;
    let info = ludusavi_info();
    let mut cmd = crate::apps::winget_command();
    cmd.args([
        "install",
        "--id",
        &info.winget_id,
        "--exact",
        "--source",
        "winget",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
        "--silent",
    ]);
    let out = process::run_streaming(cmd, cancel, |line| on_line(line))?;
    find_ludusavi(None).ok_or_else(|| Error::Command {
        program: "winget install ludusavi".into(),
        message: match out.code {
            Some(0) => "installed, but ludusavi.exe was not found".into(),
            Some(code) => format!("exit code 0x{:08X}", code as u32),
            None => "stopped unexpectedly".into(),
        },
    })
}

// ---------------------------------------------------------------------------
// Ludusavi's `--api` output

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiOutput {
    #[serde(default)]
    games: BTreeMap<String, ApiGame>,
    #[serde(default)]
    errors: Option<ApiErrors>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiGame {
    #[serde(default)]
    decision: String,
    #[serde(default)]
    change: String,
    #[serde(default)]
    files: BTreeMap<String, ApiEntry>,
    #[serde(default)]
    registry: BTreeMap<String, ApiEntry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiEntry {
    #[serde(default)]
    change: String,
    #[serde(default)]
    bytes: u64,
    #[serde(default)]
    failed: bool,
    #[serde(default)]
    ignored: bool,
    #[serde(default)]
    error: Option<ApiMessage>,
}

#[derive(Debug, Default, Deserialize)]
struct ApiMessage {
    #[serde(default)]
    message: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiErrors {
    #[serde(default)]
    some_games_failed: Option<bool>,
    #[serde(default)]
    cloud_sync_failed: Option<serde_json::Value>,
    #[serde(default)]
    cloud_conflict: Option<serde_json::Value>,
}

/// How a game's saves compare (backup vs. this PC).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    New,
    Different,
    Same,
    Removed,
    Unknown,
}

impl Change {
    fn parse(s: &str) -> Change {
        match s {
            "New" => Change::New,
            "Different" => Change::Different,
            "Same" => Change::Same,
            "Removed" => Change::Removed,
            _ => Change::Unknown,
        }
    }
}

/// A game's change, worked out from its files: Ludusavi calls a game
/// "Different" when a file is merely missing, which is really "New".
fn game_change(g: &ApiGame) -> Change {
    let entries: Vec<Change> = g
        .files
        .values()
        .chain(g.registry.values())
        .filter(|e| !e.ignored)
        .map(|e| Change::parse(&e.change))
        .collect();
    if entries.is_empty() {
        Change::parse(&g.change)
    } else if entries.contains(&Change::Different) {
        Change::Different
    } else if entries.iter().all(|c| *c == Change::Same) {
        Change::Same
    } else {
        Change::New
    }
}

/// One game in a Ludusavi result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameSave {
    pub name: String,
    pub bytes: u64,
    pub files: usize,
    pub registry: usize,
    pub change: Change,
    /// Ludusavi skipped it (disabled in its settings).
    pub ignored: bool,
    /// Error messages for files that failed.
    pub errors: Vec<String>,
}

impl GameSave {
    pub fn describe(&self) -> String {
        let mut parts = vec![format_bytes(self.bytes)];
        if self.files > 0 {
            parts.push(plural(self.files, "file"));
        }
        if self.registry > 0 {
            parts.push(plural(self.registry, "registry key"));
        }
        parts.join(" · ")
    }
}

/// A parsed Ludusavi run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SavesScan {
    pub games: Vec<GameSave>,
    pub warnings: Vec<String>,
}

impl SavesScan {
    /// Games that will actually be processed.
    pub fn active(&self) -> impl Iterator<Item = &GameSave> {
        self.games.iter().filter(|g| !g.ignored)
    }
    pub fn total_bytes(&self) -> u64 {
        self.active().map(|g| g.bytes).sum()
    }
    pub fn count(&self) -> usize {
        self.active().count()
    }
    pub fn failed(&self) -> Vec<&GameSave> {
        self.games.iter().filter(|g| !g.errors.is_empty()).collect()
    }
    /// Game names, for the UI.
    pub fn names(&self) -> Vec<String> {
        self.active().map(|g| g.name.clone()).collect()
    }
}

/// Parses the JSON that `ludusavi backup|restore --api` prints.
pub fn parse_api(json: &str) -> Result<SavesScan> {
    let out: ApiOutput =
        serde_json::from_str(json).map_err(|e| Error::parse("Ludusavi output", e))?;
    let mut games: Vec<GameSave> = out
        .games
        .into_iter()
        .map(|(name, g)| {
            let active_files = g.files.values().filter(|f| !f.ignored);
            let errors: Vec<String> = g
                .files
                .iter()
                .chain(g.registry.iter())
                .filter(|(_, e)| e.failed)
                .map(|(path, e)| match &e.error {
                    Some(m) if !m.message.is_empty() => format!("{path}: {}", m.message),
                    _ => format!("{path}: failed"),
                })
                .collect();
            GameSave {
                bytes: active_files.clone().map(|f| f.bytes).sum(),
                files: active_files.count(),
                registry: g.registry.values().filter(|r| !r.ignored).count(),
                change: game_change(&g),
                ignored: g.decision == "Ignored",
                errors,
                name,
            }
        })
        .collect();
    games.sort_by_key(|g| g.name.to_lowercase());

    let mut warnings = Vec::new();
    if let Some(errors) = out.errors {
        if errors.cloud_sync_failed.is_some() || errors.cloud_conflict.is_some() {
            warnings.push("Ludusavi's cloud sync didn't run. Local saves are fine.".into());
        }
        if errors.some_games_failed == Some(true) && !games.iter().any(|g| !g.errors.is_empty()) {
            warnings.push("Ludusavi reported that some games failed.".into());
        }
    }
    Ok(SavesScan { games, warnings })
}

// ---------------------------------------------------------------------------
// Running Ludusavi

/// Which Ludusavi settings folder to use. People who already use Ludusavi
/// keep their own settings (custom games, extra folders). Everyone else gets
/// a private one in NewGame+'s data folder, so nothing is added to their
/// profile. `NGPLUS_LUDUSAVI_CONFIG` overrides both (for tests).
fn config_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NGPLUS_LUDUSAVI_CONFIG") {
        return Some(PathBuf::from(dir));
    }
    let own = std::env::var_os("APPDATA")
        .map(|d| PathBuf::from(d).join("ludusavi").join("config.yaml"))
        .is_some_and(|p| p.is_file());
    if own {
        return None;
    }
    crate::paths::local_data_dir()
        .ok()
        .map(|d| d.join("ludusavi"))
}

/// `backup` or `restore`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Backup,
    Restore,
}

fn ludusavi_command(
    exe: &Path,
    mode: Mode,
    saves_dir: &Path,
    preview: bool,
) -> std::process::Command {
    let mut cmd = process::command(&exe.to_string_lossy());
    if let Some(dir) = config_dir() {
        cmd.arg("--config").arg(dir);
    }
    // Don't fail when offline (right after a reset); use the cached manifest.
    cmd.arg("--try-manifest-update");
    cmd.arg(match mode {
        Mode::Backup => "backup",
        Mode::Restore => "restore",
    });
    if preview {
        cmd.arg("--preview");
    } else {
        cmd.arg("--force");
    }
    cmd.arg("--path").arg(saves_dir);
    cmd.args(["--api", "--no-cloud-sync"]);
    if mode == Mode::Backup && !preview {
        // One plain-folder copy per game, replaced on each backup.
        cmd.args([
            "--format",
            "simple",
            "--full-limit",
            "1",
            "--differential-limit",
            "0",
        ]);
    }
    cmd
}

fn run_ludusavi(cmd: std::process::Command, cancel: &AtomicBool) -> Result<SavesScan> {
    let out = process::run_streaming(cmd, cancel, |_| {})?;
    // The JSON is on stdout; run_streaming also returns everything it read.
    match parse_api(&out.stdout) {
        Ok(scan) => Ok(scan),
        Err(e) if out.success() => Err(e),
        Err(_) => Err(Error::Command {
            program: "ludusavi".into(),
            message: process::first_line(&out.stderr)
                .or(process::first_line(&out.stdout))
                .unwrap_or("failed without a message")
                .into(),
        }),
    }
}

/// Size of everything under `dir` (0 if missing).
pub fn dir_size(dir: &Path) -> u64 {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| e.metadata().ok())
        .map(|m| m.len())
        .sum()
}

/// Runs Ludusavi for real and reports progress by watching `watch_dir` grow
/// towards `expected` bytes.
fn run_with_progress(
    cmd: std::process::Command,
    ctx: &StepContext,
    watch_dir: Option<&Path>,
    expected: u64,
    verb: &str,
) -> Result<SavesScan> {
    let done = AtomicBool::new(false);
    let cancel = ctx.cancel_flag();
    std::thread::scope(|scope| {
        let worker = scope.spawn(|| {
            let result = run_ludusavi(cmd, cancel);
            done.store(true, Ordering::Relaxed);
            result
        });
        let start = watch_dir.map(dir_size).unwrap_or(0);
        while !done.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(500));
            match watch_dir {
                Some(dir) if expected > 0 => {
                    let now = dir_size(dir).saturating_sub(start);
                    let fraction = (now as f32 / expected as f32).min(0.95);
                    ctx.progress(
                        0.1 + fraction * 0.85,
                        format!(
                            "{verb} game saves… {} of {}",
                            format_bytes(now),
                            format_bytes(expected)
                        ),
                    );
                }
                _ => ctx.progress(0.5, format!("{verb} game saves…")),
            }
        }
        worker
            .join()
            .unwrap_or_else(|_| Err(Error::msg("Ludusavi crashed")))
    })
}

fn ensure_ludusavi(exe: &mut Option<PathBuf>, ctx: &StepContext) -> Result<PathBuf> {
    if let Some(path) = exe.as_ref().filter(|p| p.is_file()) {
        return Ok(path.clone());
    }
    ctx.progress(0.02, "Downloading Ludusavi with winget…");
    ctx.log("Ludusavi not found, installing it with winget");
    let path = install_ludusavi(ctx.cancel_flag(), |_| {})?;
    ctx.log(format!("Ludusavi ready at {}", path.display()));
    *exe = Some(path.clone());
    Ok(path)
}

fn ludusavi_missing_items() -> Vec<PreviewItem> {
    let info = ludusavi_info();
    vec![
        PreviewItem::new(
            ItemKind::Add,
            "Ludusavi",
            format!(
                "free game save tool, downloaded with winget ({})",
                info.winget_id
            ),
        ),
        PreviewItem::new(
            ItemKind::Info,
            "Games",
            "found when the backup starts, after Ludusavi is downloaded",
        ),
    ]
}

// ---------------------------------------------------------------------------
// Backup step

/// Before reset: backs up game saves to `<backup>\saves`.
pub struct SavesBackup {
    backup: BackupDir,
    exe: Option<PathBuf>,
    scan: Option<SavesScan>,
    /// Game names the user unticked.
    left_out: Vec<String>,
}

impl SavesBackup {
    pub fn new(backup: BackupDir) -> Self {
        let exe = find_ludusavi(Some(&backup));
        SavesBackup {
            backup,
            exe,
            scan: None,
            left_out: Vec::new(),
        }
    }

    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// Leaves these games out of the backup (keeps the scan).
    pub fn set_left_out(&mut self, names: Vec<String>) {
        self.left_out = names;
    }

    fn is_left_out(&self, name: &str) -> bool {
        self.left_out.iter().any(|n| n.eq_ignore_ascii_case(name))
    }

    /// The scanned games that are still ticked. `None` = all of them (or
    /// nothing was scanned), so Ludusavi backs up everything it finds.
    fn chosen_games(&self) -> Option<Vec<String>> {
        let scan = self.scan.as_ref()?;
        if !scan.active().any(|g| self.is_left_out(&g.name)) {
            return None;
        }
        Some(
            scan.active()
                .filter(|g| !self.is_left_out(&g.name))
                .map(|g| g.name.clone())
                .collect(),
        )
    }

    /// Whether Ludusavi is already on this PC.
    pub fn has_ludusavi(&self) -> bool {
        self.exe.is_some()
    }

    /// What Ludusavi found in the last preview.
    pub fn scan(&self) -> Option<&SavesScan> {
        self.scan.as_ref()
    }
}

impl Step for SavesBackup {
    fn title(&self) -> String {
        "Back up game saves".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let Some(exe) = self.exe.clone() else {
            return Ok(Preview {
                summary: "Ludusavi is needed to find game saves".into(),
                items: ludusavi_missing_items(),
            });
        };
        if self.scan.is_none() {
            let cmd = ludusavi_command(&exe, Mode::Backup, &self.backup.saves_dir(), true);
            self.scan = Some(run_ludusavi(cmd, &AtomicBool::new(false))?);
        }
        let scan = self.scan.as_ref().expect("just set");
        let (chosen, dropped): (Vec<&GameSave>, Vec<&GameSave>) =
            scan.active().partition(|g| !self.is_left_out(&g.name));
        let mut items: Vec<PreviewItem> = chosen
            .iter()
            .map(|g| PreviewItem::new(ItemKind::Add, &g.name, g.describe()))
            .collect();
        items.extend(dropped.iter().map(|g| {
            PreviewItem::new(
                ItemKind::Warning,
                &g.name,
                "left out; this save is lost in the reset unless the game keeps it online",
            )
        }));
        items.extend(
            scan.warnings
                .iter()
                .map(|w| PreviewItem::new(ItemKind::Warning, "Ludusavi", w)),
        );
        if scan.count() == 0 {
            items.push(PreviewItem::new(
                ItemKind::Info,
                "No game saves found",
                "Ludusavi didn't find saves for any installed game",
            ));
        }
        let mut summary = format!(
            "{} · {}",
            plural(chosen.len(), "game"),
            format_bytes(chosen.iter().map(|g| g.bytes).sum())
        );
        if !dropped.is_empty() {
            summary.push_str(&format!(" · {} left out", dropped.len()));
        }
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let exe = ensure_ludusavi(&mut self.exe, ctx)?;
        ctx.check_cancelled()?;

        // Keep a copy in the backup, so restoring works before winget is ready.
        let tools = self.backup.tools_dir();
        crate::error::create_dir_all(&tools)?;
        let cached = tools.join(ludusavi_info().exe);
        if !same_file(&exe, &cached) {
            std::fs::copy(&exe, &cached)
                .map_err(|e| Error::io("could not copy Ludusavi", &cached, e))?;
            ctx.log(format!("copied Ludusavi to {}", cached.display()));
        }

        let saves = self.backup.saves_dir();
        crate::error::create_dir_all(&saves)?;
        let chosen = self.chosen_games();
        let expected = match (&self.scan, &chosen) {
            (Some(scan), Some(names)) => scan
                .active()
                .filter(|g| names.contains(&g.name))
                .map(|g| g.bytes)
                .sum(),
            (Some(scan), None) => scan.total_bytes(),
            _ => 0,
        };
        if chosen.as_ref().is_some_and(|n| n.is_empty()) {
            ctx.log("every game save was left out; nothing to back up");
            ctx.progress(1.0, "Done");
            return Ok(StepReport::new("No game saves chosen"));
        }
        ctx.progress(0.1, "Backing up game saves…");
        ctx.log(format!("ludusavi backup → {}", saves.display()));
        let mut cmd = ludusavi_command(&exe, Mode::Backup, &saves, false);
        if let Some(names) = &chosen {
            ctx.log(format!("left out by choice: {}", self.left_out.join(", ")));
            // Positional game names: only these are backed up.
            cmd.arg("--").args(names);
        }
        let result = run_with_progress(cmd, ctx, Some(&saves), expected, "Backing up")?;

        let mut manifest = self.backup.manifest_or_new();
        manifest.games = Some(result.count());
        manifest.saves_bytes = Some(result.total_bytes());
        manifest.touch();
        self.backup.write_manifest(&manifest)?;
        write_games_txt(&self.backup, &result)?;

        ctx.log(format!(
            "saved {} ({})",
            plural(result.count(), "game"),
            format_bytes(result.total_bytes())
        ));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} saved · {}",
            plural(result.count(), "game"),
            format_bytes(result.total_bytes())
        ));
        report.warnings = result.warnings.clone();
        for game in result.failed() {
            report.warnings.push(format!(
                "{}: {}",
                game.name,
                game.errors.first().map(String::as_str).unwrap_or("failed")
            ));
        }
        Ok(report)
    }
}

/// `saves\games.txt`: a readable list of what's in the backup.
fn write_games_txt(backup: &BackupDir, scan: &SavesScan) -> Result<()> {
    let mut text = String::from("# Games with saves in this backup (made by Ludusavi).\n\n");
    for g in scan.active() {
        text.push_str(&format!("{}  ({})\n", g.name, format_bytes(g.bytes)));
    }
    crate::error::write_string(backup.saves_dir().join("games.txt"), &text)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// Restore step

/// After reset: puts game saves back where the games expect them.
pub struct SavesRestore {
    backup: BackupDir,
    exe: Option<PathBuf>,
    scan: Option<SavesScan>,
}

impl SavesRestore {
    pub fn new(backup: BackupDir) -> Self {
        let exe = find_ludusavi(Some(&backup));
        SavesRestore {
            backup,
            exe,
            scan: None,
        }
    }

    /// Whether the backup holds game saves.
    pub fn has_saves(backup: &BackupDir) -> bool {
        backup.saves_dir().is_dir()
    }
}

impl Step for SavesRestore {
    fn title(&self) -> String {
        "Restore game saves".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        if !Self::has_saves(&self.backup) {
            return Err(Error::msg("This backup has no game saves."));
        }
        let Some(exe) = self.exe.clone() else {
            return Ok(Preview {
                summary: "Ludusavi is needed to restore game saves".into(),
                items: ludusavi_missing_items(),
            });
        };
        if self.scan.is_none() {
            let cmd = ludusavi_command(&exe, Mode::Restore, &self.backup.saves_dir(), true);
            self.scan = Some(run_ludusavi(cmd, &AtomicBool::new(false))?);
        }
        let scan = self.scan.as_ref().expect("just set");
        let mut items = Vec::new();
        let (mut add, mut replace, mut same) = (0, 0, 0);
        for g in scan.active() {
            match g.change {
                Change::Same => {
                    same += 1;
                    items.push(PreviewItem::new(
                        ItemKind::Info,
                        &g.name,
                        "already up to date",
                    ));
                }
                Change::Different => {
                    replace += 1;
                    items.push(PreviewItem::new(
                        ItemKind::Change,
                        &g.name,
                        format!("replaces the saves on this PC · {}", g.describe()),
                    ));
                }
                _ => {
                    add += 1;
                    items.push(PreviewItem::new(ItemKind::Add, &g.name, g.describe()));
                }
            }
        }
        if replace > 0 {
            items.insert(
                0,
                PreviewItem::new(
                    ItemKind::Warning,
                    "Some saves already exist",
                    format!(
                        "{} on this PC will be replaced by the backup",
                        plural(replace, "game")
                    ),
                ),
            );
        }
        Ok(Preview {
            summary: format!(
                "Restore {} · {} replaced · {} up to date",
                plural(add, "game"),
                replace,
                same
            ),
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        if !Self::has_saves(&self.backup) {
            return Err(Error::msg("This backup has no game saves."));
        }
        let exe = ensure_ludusavi(&mut self.exe, ctx)?;
        ctx.check_cancelled()?;
        ctx.progress(0.1, "Restoring game saves…");
        ctx.log(format!(
            "ludusavi restore ← {}",
            self.backup.saves_dir().display()
        ));
        let cmd = ludusavi_command(&exe, Mode::Restore, &self.backup.saves_dir(), false);
        let result = run_with_progress(cmd, ctx, None, 0, "Restoring")?;
        ctx.log(format!("restored {}", plural(result.count(), "game")));
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} restored · {}",
            plural(result.count(), "game"),
            format_bytes(result.total_bytes())
        ));
        report.warnings = result.warnings.clone();
        for game in result.failed() {
            report.warnings.push(format!(
                "{}: {}",
                game.name,
                game.errors.first().map(String::as_str).unwrap_or("failed")
            ));
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Shape of real `ludusavi backup --preview --api` output (v0.31), with
    // made-up games. Fields with default values are left out, as Ludusavi does.
    const BACKUP_PREVIEW: &str = r#"{
      "overall": {"totalGames": 3, "totalBytes": 3500, "processedGames": 3, "processedBytes": 3500,
                  "changedGames": {"new": 3, "different": 0, "same": 0}},
      "games": {
        "Example Quest": {
          "decision": "Processed", "change": "New",
          "files": {
            "C:/Users/someone/Documents/My Games/Example Quest/save1.sav": {"change": "New", "bytes": 1000},
            "C:/Users/someone/Documents/My Games/Example Quest/options.ini": {"change": "New", "bytes": 500}
          },
          "registry": {}
        },
        "another game": {
          "decision": "Processed", "change": "New",
          "files": {"C:/Users/someone/AppData/Roaming/Another/s.dat": {"change": "New", "bytes": 2000}},
          "registry": {"HKEY_CURRENT_USER/Software/Another": {"change": "New", "values": {}}}
        },
        "Disabled Game": {
          "decision": "Ignored", "change": "New",
          "files": {"C:/x/y.sav": {"change": "New", "bytes": 99, "ignored": true}},
          "registry": {}
        }
      }
    }"#;

    #[test]
    fn parses_backup_preview() {
        let scan = parse_api(BACKUP_PREVIEW).unwrap();
        assert_eq!(scan.games.len(), 3);
        assert_eq!(scan.count(), 2, "ignored games don't count");
        assert_eq!(scan.total_bytes(), 3500);
        assert_eq!(scan.names(), ["another game", "Example Quest"]);
        let quest = &scan.games[2];
        assert_eq!(quest.files, 2);
        assert_eq!(quest.change, Change::New);
        assert_eq!(quest.describe(), "1.5 KB · 2 files");
        assert_eq!(scan.games[0].registry, 1);
        assert!(scan.failed().is_empty());
    }

    #[test]
    fn saves_can_be_left_out() {
        let mut step = SavesBackup {
            backup: BackupDir::new("."),
            exe: Some(PathBuf::from("ludusavi.exe")),
            scan: Some(parse_api(BACKUP_PREVIEW).unwrap()),
            left_out: Vec::new(),
        };
        assert_eq!(step.chosen_games(), None, "nothing left out: back up all");

        step.set_left_out(vec!["EXAMPLE QUEST".into()]);
        assert_eq!(step.chosen_games(), Some(vec!["another game".to_string()]));
        let p = step.preview().unwrap();
        assert!(p.summary.ends_with("1 left out"), "{}", p.summary);
        assert!(
            p.items
                .iter()
                .any(|i| i.kind == ItemKind::Warning && i.label == "Example Quest")
        );

        step.set_left_out(vec!["another game".into(), "Example Quest".into()]);
        assert_eq!(step.chosen_games(), Some(Vec::new()));
    }

    #[test]
    fn parses_failures_and_restore_changes() {
        let json = r#"{
          "errors": {"someGamesFailed": true, "cloudSyncFailed": {}},
          "games": {
            "Broken": {"decision": "Processed", "change": "Different",
              "files": {"C:/a.sav": {"change": "Different", "bytes": 10, "failed": true,
                                     "error": {"message": "Access is denied."}}},
              "registry": {}},
            "Fine": {"decision": "Processed", "change": "Same",
              "files": {"C:/b.sav": {"change": "Same", "bytes": 5}}, "registry": {}}
          }
        }"#;
        let scan = parse_api(json).unwrap();
        let failed = scan.failed();
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].errors, ["C:/a.sav: Access is denied."]);
        assert_eq!(failed[0].change, Change::Different);
        assert_eq!(scan.games[1].change, Change::Same);
        assert_eq!(
            scan.warnings.len(),
            1,
            "cloud warning only; failure is per game"
        );
    }

    #[test]
    fn missing_save_is_new_not_different() {
        // What Ludusavi prints for a restore when the save file is gone.
        let json = r#"{"games": {"Gone": {"decision": "Processed", "change": "Different",
            "files": {"C:/g/slot1.sav": {"change": "New", "bytes": 20}}, "registry": {}}}}"#;
        assert_eq!(parse_api(json).unwrap().games[0].change, Change::New);
    }

    #[test]
    fn empty_and_bad_output() {
        assert_eq!(parse_api(r#"{"games": {}}"#).unwrap().count(), 0);
        assert!(parse_api("Error: something").is_err());
    }

    #[test]
    fn command_line_is_safe() {
        let cmd = ludusavi_command(
            Path::new("ludusavi.exe"),
            Mode::Backup,
            Path::new(r"E:\NewGamePlus\saves"),
            true,
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into()).collect();
        let sub = args.iter().position(|a| a == "backup").unwrap();
        assert_eq!(
            args[sub - 1..sub + 2],
            ["--try-manifest-update", "backup", "--preview"]
        );
        assert!(args.contains(&"--no-cloud-sync".to_string()));
        assert!(
            !args.contains(&"--force".to_string()),
            "preview never forces"
        );

        let cmd = ludusavi_command(
            Path::new("ludusavi.exe"),
            Mode::Restore,
            Path::new(r"E:\NewGamePlus\saves"),
            false,
        );
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into()).collect();
        assert!(args.contains(&"--force".to_string()));
        assert!(
            !args.contains(&"--format".to_string()),
            "format is for backups only"
        );
    }

    #[test]
    fn tools_data_is_valid() {
        let info = ludusavi_info();
        assert_eq!(info.exe, "ludusavi.exe");
        assert!(!info.winget_id.is_empty());
    }

    #[test]
    fn dir_size_counts_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a"), [0u8; 10]).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub").join("b"), [0u8; 5]).unwrap();
        assert_eq!(dir_size(dir.path()), 15);
        assert_eq!(dir_size(&dir.path().join("missing")), 0);
    }
}
