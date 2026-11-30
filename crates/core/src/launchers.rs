//! Game launchers. Games installed on other drives survive a reset, but the
//! launchers forget them. Before reset remembers where they are; After reset
//! re-links Epic games automatically (its install records are plain files)
//! and shows each other launcher's own "find my games" steps
//! (`data/launchers.toml`), so nothing is downloaded twice.
//!
//! Steam's library list is never edited: Steam rewrites it itself, so the
//! user adds the library in Steam with the exact folder shown.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::backup_dir::{BackupDir, plural};
use crate::error::{Error, Result};
use crate::job::{ItemKind, ManualItem, Preview, PreviewItem, Step, StepContext, StepReport};

const LAUNCHERS_DATA: &str = include_str!("../../../data/launchers.toml");

#[derive(Debug, Clone, Deserialize)]
pub struct Launcher {
    pub id: String,
    pub name: String,
    pub winget: String,
    pub steps: String,
    #[serde(default)]
    pub per_folder: bool,
}

#[derive(Deserialize)]
struct LaunchersData {
    launcher: Vec<Launcher>,
}

pub fn launchers() -> &'static [Launcher] {
    static DATA: std::sync::OnceLock<Vec<Launcher>> = std::sync::OnceLock::new();
    DATA.get_or_init(|| {
        toml::from_str::<LaunchersData>(LAUNCHERS_DATA)
            .expect("data/launchers.toml is valid")
            .launcher
    })
}

fn launcher(id: &str) -> Option<&'static Launcher> {
    launchers().iter().find(|l| l.id == id)
}

// ---------------------------------------------------------------------------
// What is saved in the backup (`launchers\launchers.toml`)

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedLaunchers {
    #[serde(default)]
    pub steam: Vec<SteamLibrary>,
    #[serde(default)]
    pub epic: Vec<EpicGame>,
    #[serde(default)]
    pub gog: Vec<GogGame>,
}

impl SavedLaunchers {
    pub fn is_empty(&self) -> bool {
        self.steam.is_empty() && self.epic.is_empty() && self.gog.is_empty()
    }

    pub fn game_count(&self) -> usize {
        self.steam.iter().map(|l| l.games.len()).sum::<usize>() + self.epic.len() + self.gog.len()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SteamLibrary {
    pub path: String,
    /// Game names from the library's `appmanifest_*.acf` files.
    #[serde(default)]
    pub games: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicGame {
    pub name: String,
    pub app_name: String,
    pub install_location: String,
    /// The `.item` file copied into the backup's `launchers\epic` folder.
    pub manifest: String,
    /// The game's `LauncherInstalled.dat` entry, as JSON.
    #[serde(default)]
    pub installed_entry: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GogGame {
    pub name: String,
    pub path: String,
}

fn saved_path(backup: &BackupDir) -> PathBuf {
    backup.launchers_dir().join("launchers.toml")
}

pub fn read_saved(backup: &BackupDir) -> Result<SavedLaunchers> {
    crate::error::read_toml(saved_path(backup))
}

/// True if the backup remembered any game folders.
pub fn has_data(backup: &BackupDir) -> bool {
    read_saved(backup).is_ok_and(|s| !s.is_empty())
}

// ---------------------------------------------------------------------------
// Steam: libraryfolders.vdf and appmanifest_*.acf (Valve KeyValues text)

#[derive(Debug, Clone, PartialEq)]
enum Kv {
    Str(String),
    Map(Vec<(String, Kv)>),
}

impl Kv {
    fn get(&self, key: &str) -> Option<&Kv> {
        match self {
            Kv::Map(entries) => entries
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v),
            Kv::Str(_) => None,
        }
    }

    fn str(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Kv::Str(s) => Some(s),
            Kv::Map(_) => None,
        }
    }

    fn entries(&self) -> &[(String, Kv)] {
        match self {
            Kv::Map(e) => e,
            Kv::Str(_) => &[],
        }
    }
}

/// Parses Valve's KeyValues text format: `"key" "value"` and `"key" { ... }`.
fn parse_kv(text: &str) -> Option<Kv> {
    fn token(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<String> {
        loop {
            match chars.peek()? {
                c if c.is_whitespace() => {
                    chars.next();
                }
                '/' => {
                    // `// comment` to the end of the line
                    for c in chars.by_ref() {
                        if c == '\n' {
                            break;
                        }
                    }
                }
                '{' | '}' => return chars.next().map(String::from),
                '"' => {
                    chars.next();
                    let mut s = String::new();
                    while let Some(c) = chars.next() {
                        match c {
                            '\\' => match chars.next()? {
                                'n' => s.push('\n'),
                                't' => s.push('\t'),
                                c @ ('\\' | '"') => s.push(c),
                                // A hand-edited path like "D:\Games" keeps its backslash.
                                other => {
                                    s.push('\\');
                                    s.push(other);
                                }
                            },
                            '"' => return Some(format!("\"{s}")),
                            c => s.push(c),
                        }
                    }
                    return None;
                }
                _ => {
                    let mut s = String::from("\"");
                    while let Some(&c) = chars.peek() {
                        if c.is_whitespace() || c == '{' || c == '}' || c == '"' {
                            break;
                        }
                        s.push(c);
                        chars.next();
                    }
                    return Some(s);
                }
            }
        }
    }
    fn map(chars: &mut std::iter::Peekable<std::str::Chars>, top: bool) -> Option<Kv> {
        let mut entries = Vec::new();
        loop {
            let Some(t) = token(chars) else {
                return top.then_some(Kv::Map(entries));
            };
            if t == "}" {
                return Some(Kv::Map(entries));
            }
            let key = t.strip_prefix('"')?.to_string();
            let value = token(chars)?;
            if value == "{" {
                entries.push((key, map(chars, false)?));
            } else {
                entries.push((key, Kv::Str(value.strip_prefix('"')?.to_string())));
            }
        }
    }
    map(&mut text.chars().peekable(), true)
}

/// Library folders listed in `libraryfolders.vdf`.
fn steam_library_paths(vdf: &str) -> Vec<String> {
    let Some(root) = parse_kv(vdf) else {
        return Vec::new();
    };
    let Some(folders) = root.get("libraryfolders") else {
        return Vec::new();
    };
    folders
        .entries()
        .iter()
        .filter_map(|(_, f)| f.str("path").map(|p| p.replace('/', "\\")))
        .collect()
}

/// The game name in an `appmanifest_*.acf`.
fn steam_app_name(acf: &str) -> Option<String> {
    parse_kv(acf)?
        .get("AppState")?
        .str("name")
        .map(str::to_string)
}

fn steam_games_in(library: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(library.join("steamapps"))
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_ascii_lowercase();
            n.starts_with("appmanifest_") && n.ends_with(".acf")
        })
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| steam_app_name(&t))
        // Steam's own runtimes are listed like games.
        .filter(|n| !n.starts_with("Steamworks Common") && !n.starts_with("Steam Linux Runtime"))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Steam's folder, from the registry (as Steam writes it), or the default.
fn steam_dir() -> Option<PathBuf> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let from_registry = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(r"Software\Valve\Steam")
        .and_then(|k| k.get_value::<String, _>("SteamPath"))
        .ok()
        .map(|p| PathBuf::from(p.replace('/', "\\")));
    from_registry
        .into_iter()
        .chain(std::env::var_os("ProgramFiles(x86)").map(|p| PathBuf::from(p).join("Steam")))
        .find(|p| p.join("steamapps").is_dir())
}

/// Steam libraries with at least one game.
pub fn steam_libraries(steam: &Path) -> Vec<SteamLibrary> {
    let vdf = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf"))
        .unwrap_or_default();
    let mut paths = steam_library_paths(&vdf);
    if paths.is_empty() {
        paths.push(steam.display().to_string());
    }
    let mut seen = std::collections::BTreeSet::new();
    paths
        .into_iter()
        .filter(|p| seen.insert(p.to_lowercase()))
        .map(|path| {
            let games = steam_games_in(Path::new(&path));
            SteamLibrary { path, games }
        })
        .filter(|l| !l.games.is_empty())
        .collect()
}

// ---------------------------------------------------------------------------
// Epic: Data\Manifests\*.item and UnrealEngineLauncher\LauncherInstalled.dat

/// Where Epic keeps its install records: `%ProgramData%\Epic`.
#[derive(Debug, Clone)]
pub struct EpicPaths {
    pub root: PathBuf,
}

impl EpicPaths {
    pub fn system() -> Option<EpicPaths> {
        std::env::var_os("ProgramData").map(|p| EpicPaths {
            root: PathBuf::from(p).join("Epic"),
        })
    }

    pub fn manifests(&self) -> PathBuf {
        self.root
            .join("EpicGamesLauncher")
            .join("Data")
            .join("Manifests")
    }

    pub fn installed_dat(&self) -> PathBuf {
        self.root
            .join("UnrealEngineLauncher")
            .join("LauncherInstalled.dat")
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct EpicItem {
    #[serde(default)]
    display_name: String,
    #[serde(default)]
    app_name: String,
    #[serde(default)]
    install_location: String,
    #[serde(default, rename = "bIsIncompleteInstall")]
    incomplete: bool,
}

/// Installed Epic games: (file, item) for every complete install.
fn epic_items(paths: &EpicPaths) -> Vec<(PathBuf, EpicItem)> {
    std::fs::read_dir(paths.manifests())
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("item"))
        })
        .filter_map(|p| {
            let item: EpicItem = serde_json::from_str(&std::fs::read_to_string(&p).ok()?).ok()?;
            (!item.incomplete && !item.app_name.is_empty()).then_some((p, item))
        })
        .collect()
}

fn installed_list(paths: &EpicPaths) -> Vec<serde_json::Value> {
    std::fs::read_to_string(paths.installed_dat())
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| {
            v.get("InstallationList")
                .and_then(|l| l.as_array())
                .cloned()
        })
        .unwrap_or_default()
}

fn entry_app_name(entry: &serde_json::Value) -> &str {
    entry.get("AppName").and_then(|a| a.as_str()).unwrap_or("")
}

// ---------------------------------------------------------------------------
// GOG GALAXY: HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\<id> (gameName, path)

fn gog_games() -> Vec<GogGame> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ};
    let Ok(games) = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_with_flags(r"SOFTWARE\WOW6432Node\GOG.com\Games", KEY_READ)
    else {
        return Vec::new();
    };
    games
        .enum_keys()
        .filter_map(|k| k.ok())
        .filter_map(|k| games.open_subkey(k).ok())
        .filter_map(|k| {
            Some(GogGame {
                name: k.get_value::<String, _>("gameName").ok()?,
                path: k.get_value::<String, _>("path").ok()?,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Before reset

/// Remembers game folders (Steam, Epic, GOG) in the backup.
pub struct LaunchersBackup {
    backup: BackupDir,
    steam: Option<PathBuf>,
    epic: Option<EpicPaths>,
    gog: Option<Vec<GogGame>>,
    found: Option<(SavedLaunchers, Vec<(PathBuf, String)>)>,
}

impl LaunchersBackup {
    pub fn new(backup: BackupDir) -> Self {
        LaunchersBackup {
            backup,
            steam: steam_dir(),
            epic: EpicPaths::system(),
            gog: None,
            found: None,
        }
    }

    /// For tests: fixed places instead of this PC's.
    pub fn with(
        backup: BackupDir,
        steam: Option<PathBuf>,
        epic: Option<EpicPaths>,
        gog: Vec<GogGame>,
    ) -> Self {
        LaunchersBackup {
            backup,
            steam,
            epic,
            gog: Some(gog),
            found: None,
        }
    }

    /// The backup folder is picked after the scan.
    pub fn set_backup(&mut self, backup: BackupDir) {
        self.backup = backup;
    }

    /// What was found (scans on first use).
    pub fn found(&mut self) -> SavedLaunchers {
        self.scan().0.clone()
    }

    /// What's on this PC, plus the Epic `.item` files to copy.
    fn scan(&mut self) -> &(SavedLaunchers, Vec<(PathBuf, String)>) {
        if self.found.is_none() {
            let steam = self
                .steam
                .as_deref()
                .map(steam_libraries)
                .unwrap_or_default();
            let mut epic = Vec::new();
            let mut files = Vec::new();
            if let Some(paths) = &self.epic {
                let installed = installed_list(paths);
                for (file, item) in epic_items(paths) {
                    let manifest = file
                        .file_name()
                        .map(|f| f.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let entry = installed
                        .iter()
                        .find(|e| entry_app_name(e).eq_ignore_ascii_case(&item.app_name))
                        .map(|e| e.to_string())
                        .unwrap_or_default();
                    files.push((file, manifest.clone()));
                    epic.push(EpicGame {
                        name: if item.display_name.is_empty() {
                            item.app_name.clone()
                        } else {
                            item.display_name
                        },
                        app_name: item.app_name,
                        install_location: item.install_location,
                        manifest,
                        installed_entry: entry,
                    });
                }
                epic.sort_by_key(|g| g.name.to_lowercase());
            }
            let gog = self.gog.clone().unwrap_or_else(gog_games);
            self.found = Some((SavedLaunchers { steam, epic, gog }, files));
        }
        self.found.as_ref().expect("just set")
    }
}

fn games_detail(games: &[String]) -> String {
    let shown: Vec<&str> = games.iter().take(3).map(String::as_str).collect();
    let more = if games.len() > shown.len() {
        ", …"
    } else {
        ""
    };
    format!(
        "{}: {}{more}",
        plural(games.len(), "game"),
        shown.join(", ")
    )
}

impl Step for LaunchersBackup {
    fn title(&self) -> String {
        "Remember game folders".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let (saved, _) = self.scan().clone();
        let mut items = Vec::new();
        let mut kept = 0;
        let on_windows = |path: &str| crate::paths::is_on_windows_drive(Path::new(path));
        for lib in &saved.steam {
            if on_windows(&lib.path) {
                items.push(PreviewItem::new(
                    ItemKind::Info,
                    format!("Steam: {}", lib.path),
                    format!(
                        "{} · on the Windows drive, so downloaded again after the reset",
                        games_detail(&lib.games)
                    ),
                ));
            } else {
                kept += lib.games.len();
                items.push(PreviewItem::new(
                    ItemKind::Add,
                    format!("Steam library {}", lib.path),
                    format!(
                        "{} · added back in Steam after the reset",
                        games_detail(&lib.games)
                    ),
                ));
            }
        }
        for g in &saved.epic {
            if on_windows(&g.install_location) {
                items.push(PreviewItem::new(
                    ItemKind::Info,
                    format!("Epic: {}", g.name),
                    format!("{} · on the Windows drive", g.install_location),
                ));
            } else {
                kept += 1;
                items.push(PreviewItem::new(
                    ItemKind::Add,
                    format!("Epic: {}", g.name),
                    format!(
                        "{} · re-linked automatically after the reset",
                        g.install_location
                    ),
                ));
            }
        }
        for g in &saved.gog {
            if !on_windows(&g.path) {
                kept += 1;
            }
            items.push(PreviewItem::new(
                if on_windows(&g.path) {
                    ItemKind::Info
                } else {
                    ItemKind::Add
                },
                format!("GOG: {}", g.name),
                g.path.clone(),
            ));
        }
        let summary = if saved.is_empty() {
            "No Steam, Epic or GOG games found".to_string()
        } else {
            format!(
                "{} on other drives won't need downloading again",
                plural(kept, "game")
            )
        };
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let (saved, files) = self.scan().clone();
        let dir = self.backup.launchers_dir();
        if !saved.epic.is_empty() {
            let epic_dir = dir.join("epic");
            crate::error::create_dir_all(&epic_dir)?;
            for (file, name) in &files {
                let target = epic_dir.join(name);
                std::fs::copy(file, &target).map_err(|e| Error::io("could not copy", file, e))?;
            }
            ctx.log(format!(
                "copied {}",
                plural(files.len(), "Epic install record")
            ));
        }
        crate::error::write_toml(saved_path(&self.backup), &saved)?;
        ctx.log(format!(
            "remembered {}, {} and {}",
            plural(saved.steam.len(), "Steam library folder"),
            plural(saved.epic.len(), "Epic game"),
            plural(saved.gog.len(), "GOG game")
        ));
        ctx.progress(1.0, "Done");
        Ok(StepReport::new(format!(
            "Remembered {}",
            plural(saved.game_count(), "installed game")
        )))
    }
}

// ---------------------------------------------------------------------------
// After reset

/// What After reset changed in Epic's records, so it can be undone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EpicJournal {
    /// `.item` files NewGame+ added to Epic's Manifests folder.
    #[serde(default)]
    pub added_manifests: Vec<PathBuf>,
    /// AppNames NewGame+ added to `LauncherInstalled.dat`.
    #[serde(default)]
    pub added_entries: Vec<String>,
}

impl EpicJournal {
    pub fn default_path() -> Result<PathBuf> {
        crate::paths::local_data_dir()
            .map(|d| d.join("launchers-restored.toml"))
            .map_err(|e| Error::msg(e.to_string()))
    }

    pub fn load(path: &Path) -> EpicJournal {
        crate::error::read_toml(path).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.added_manifests.is_empty() && self.added_entries.is_empty()
    }
}

/// Is the Epic Games Launcher running? Its records must not change under it.
fn epic_running() -> bool {
    let mut cmd = crate::process::command("tasklist");
    cmd.args([
        "/FI",
        "IMAGENAME eq EpicGamesLauncher.exe",
        "/NH",
        "/FO",
        "CSV",
    ]);
    crate::process::run(cmd)
        .map(|o| {
            o.stdout
                .to_ascii_lowercase()
                .contains("epicgameslauncher.exe")
        })
        .unwrap_or(false)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum EpicPlan {
    /// Folder is there and Epic doesn't know it yet: add the records.
    Relink,
    /// Epic already lists it.
    Known,
    /// The game folder isn't on this PC (it was on the Windows drive).
    Missing,
}

/// Re-links Epic games and lists what to do in the other launchers.
pub struct LaunchersRestore {
    backup: BackupDir,
    saved: SavedLaunchers,
    epic: Option<EpicPaths>,
    journal_path: Option<PathBuf>,
    is_epic_running: fn() -> bool,
    /// winget IDs in the backup's app list (which launchers were installed).
    winget_ids: Vec<String>,
    /// Drive roots to look on when a game drive got a new letter.
    roots: Vec<String>,
    /// Folders found under a new drive letter: (saved path, path now).
    moved: Vec<(String, String)>,
}

/// Every possible drive root, `A:` to `Z:`.
fn drive_roots() -> Vec<String> {
    ('A'..='Z').map(|c| format!("{c}:")).collect()
}

/// A reinstall can give the games drive a new letter (G: becomes D:). Looks
/// for `path` on the other roots and returns it only if exactly one has it.
fn find_moved(path: &str, roots: &[String]) -> Option<String> {
    let (root, rest) = path.split_at_checked(2)?;
    if !root.ends_with(':') || rest.is_empty() {
        return None;
    }
    let mut found = roots
        .iter()
        .filter(|r| !r.eq_ignore_ascii_case(root))
        .map(|r| format!("{r}{rest}"))
        .filter(|p| Path::new(p).is_dir());
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Replaces the `old` folder prefix with `new` in every string in `v`.
fn repath_json(v: &mut serde_json::Value, old: &str, new: &str) {
    match v {
        serde_json::Value::String(s) => {
            let norm = s.replace('/', "\\");
            let old = old.replace('/', "\\");
            if norm.len() >= old.len()
                && norm.is_char_boundary(old.len())
                && norm[..old.len()].eq_ignore_ascii_case(&old)
                && (norm.len() == old.len() || norm[old.len()..].starts_with('\\'))
            {
                *s = format!("{new}{}", &norm[old.len()..]);
            }
        }
        serde_json::Value::Array(a) => a.iter_mut().for_each(|x| repath_json(x, old, new)),
        serde_json::Value::Object(o) => o.values_mut().for_each(|x| repath_json(x, old, new)),
        _ => {}
    }
}

impl LaunchersRestore {
    pub fn new(backup: BackupDir) -> Result<Self> {
        let saved = read_saved(&backup)?;
        let winget_ids = crate::apps::read_saved(&backup)
            .map(|s| s.apps.into_iter().map(|a| a.id).collect())
            .unwrap_or_default();
        Ok(LaunchersRestore {
            backup,
            saved,
            epic: EpicPaths::system(),
            journal_path: EpicJournal::default_path().ok(),
            is_epic_running: epic_running,
            winget_ids,
            roots: drive_roots(),
            moved: Vec::new(),
        })
    }

    /// For tests: fixed places and no process check.
    pub fn with(backup: BackupDir, epic: EpicPaths, journal: PathBuf) -> Result<Self> {
        Ok(LaunchersRestore {
            saved: read_saved(&backup)?,
            backup,
            epic: Some(epic),
            journal_path: Some(journal),
            is_epic_running: || false,
            winget_ids: Vec::new(),
            roots: Vec::new(),
            moved: Vec::new(),
        })
    }

    /// Points saved folders that aren't where they were to the same folder
    /// under a new drive letter, if there is one.
    fn relocate(&mut self) {
        let roots = &self.roots;
        let mut moved = Vec::new();
        let mut fix = |path: &mut String| {
            if Path::new(path.as_str()).is_dir() {
                return;
            }
            if let Some(new) = find_moved(path, roots) {
                moved.push((std::mem::replace(path, new.clone()), new));
            }
        };
        for g in &mut self.saved.epic {
            fix(&mut g.install_location);
        }
        for lib in &mut self.saved.steam {
            fix(&mut lib.path);
        }
        for g in &mut self.saved.gog {
            fix(&mut g.path);
        }
        self.moved.extend(moved);
    }

    /// The saved path of a folder that moved to `now`.
    fn moved_from(&self, now: &str) -> Option<&str> {
        self.moved
            .iter()
            .find(|(_, n)| n == now)
            .map(|(old, _)| old.as_str())
    }

    fn epic_plan(&self) -> Vec<(EpicGame, EpicPlan)> {
        let known: Vec<String> = self
            .epic
            .as_ref()
            .map(|p| {
                epic_items(p)
                    .into_iter()
                    .map(|(_, i)| i.app_name.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        self.saved
            .epic
            .iter()
            .map(|g| {
                let plan = if known.contains(&g.app_name.to_lowercase()) {
                    EpicPlan::Known
                } else if Path::new(&g.install_location).is_dir() {
                    EpicPlan::Relink
                } else {
                    EpicPlan::Missing
                };
                (g.clone(), plan)
            })
            .collect()
    }

    /// "Do it yourself" steps for Steam, GOG and launchers without folders.
    fn manual(&self, epic_fallback: &[EpicGame]) -> Vec<ManualItem> {
        let mut out = Vec::new();
        let step = |id: &str, path: &str| {
            launcher(id)
                .map(|l| l.steps.replace("{path}", path))
                .unwrap_or_default()
        };
        for lib in &self.saved.steam {
            if Path::new(&lib.path).is_dir() {
                out.push(ManualItem {
                    name: format!("Steam: add {}", lib.path),
                    detail: format!("{}. {}", games_detail(&lib.games), step("steam", &lib.path)),
                    url: None,
                });
            }
        }
        for g in epic_fallback {
            out.push(ManualItem {
                name: format!("Epic: {}", g.name),
                detail: step("epic", &g.install_location),
                url: None,
            });
        }
        for g in &self.saved.gog {
            if Path::new(&g.path).is_dir() {
                out.push(ManualItem {
                    name: format!("GOG: {}", g.name),
                    detail: step("gog", &g.path),
                    url: None,
                });
            }
        }
        for l in launchers().iter().filter(|l| !l.per_folder) {
            if self
                .winget_ids
                .iter()
                .any(|id| id.eq_ignore_ascii_case(&l.winget))
            {
                out.push(ManualItem {
                    name: l.name.clone(),
                    detail: l.steps.clone(),
                    url: None,
                });
            }
        }
        out
    }

    fn relink(&self, games: &[EpicGame], ctx: &StepContext) -> Result<EpicJournal> {
        let Some(paths) = &self.epic else {
            return Err(Error::msg("%ProgramData% is not set"));
        };
        let mut journal = EpicJournal::default();
        let manifests = paths.manifests();
        crate::error::create_dir_all(&manifests)?;
        for g in games {
            let source = self.backup.launchers_dir().join("epic").join(&g.manifest);
            let target = manifests.join(&g.manifest);
            if target.exists() {
                continue;
            }
            if let Some(old) = self.moved_from(&g.install_location) {
                let text = std::fs::read_to_string(&source)
                    .map_err(|e| Error::io("could not read", &source, e))?;
                let mut item: serde_json::Value = serde_json::from_str(&text)
                    .map_err(|e| Error::parse(source.display(), e.to_string()))?;
                repath_json(&mut item, old, &g.install_location);
                let text =
                    serde_json::to_string_pretty(&item).map_err(|e| Error::msg(e.to_string()))?;
                crate::error::write_string(&target, &text)?;
                ctx.log(format!(
                    "Epic: re-linked {} ({}, was {old})",
                    g.name, g.install_location
                ));
            } else {
                std::fs::copy(&source, &target)
                    .map_err(|e| Error::io("could not copy", &source, e))?;
                ctx.log(format!(
                    "Epic: re-linked {} ({})",
                    g.name, g.install_location
                ));
            }
            journal.added_manifests.push(target);
        }

        let dat = paths.installed_dat();
        let mut doc: serde_json::Value = std::fs::read_to_string(&dat)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_else(|| serde_json::json!({ "InstallationList": [] }));
        let Some(list) = doc
            .get_mut("InstallationList")
            .and_then(|l| l.as_array_mut())
        else {
            return Err(Error::parse(dat.display(), "no InstallationList"));
        };
        for g in games {
            let Ok(mut entry) = serde_json::from_str::<serde_json::Value>(&g.installed_entry)
            else {
                continue;
            };
            if let Some(old) = self.moved_from(&g.install_location) {
                repath_json(&mut entry, old, &g.install_location);
            }
            if list
                .iter()
                .any(|e| entry_app_name(e).eq_ignore_ascii_case(&g.app_name))
            {
                continue;
            }
            list.push(entry);
            journal.added_entries.push(g.app_name.clone());
        }
        if !journal.added_entries.is_empty() {
            let text = serde_json::to_string_pretty(&doc).map_err(|e| Error::msg(e.to_string()))?;
            crate::error::write_string(&dat, &text)?;
        }
        Ok(journal)
    }
}

impl Step for LaunchersRestore {
    fn title(&self) -> String {
        "Re-link games".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        self.relocate();
        let mut items = Vec::new();
        let running = (self.is_epic_running)();
        let mut relink = 0;
        for (g, plan) in self.epic_plan() {
            let (kind, detail) = match plan {
                EpicPlan::Relink if running => (
                    ItemKind::Warning,
                    "close the Epic Games Launcher first, or add it by hand afterwards".to_string(),
                ),
                EpicPlan::Relink => {
                    relink += 1;
                    let was = self
                        .moved_from(&g.install_location)
                        .map(|old| format!(" (was {old})"))
                        .unwrap_or_default();
                    (
                        ItemKind::Add,
                        format!(
                            "{}{was} · shows as installed in Epic again",
                            g.install_location
                        ),
                    )
                }
                EpicPlan::Known => (ItemKind::Info, "Epic already lists it".to_string()),
                EpicPlan::Missing => (
                    ItemKind::Info,
                    format!("{} isn't on this PC; download it again", g.install_location),
                ),
            };
            items.push(PreviewItem::new(kind, format!("Epic: {}", g.name), detail));
        }
        let manual = self.manual(&[]);
        for m in &manual {
            items.push(PreviewItem::new(ItemKind::Manual, &m.name, &m.detail));
        }
        for lib in &self.saved.steam {
            if !Path::new(&lib.path).is_dir() {
                items.push(PreviewItem::new(
                    ItemKind::Info,
                    format!("Steam: {}", lib.path),
                    "not on this PC; those games are downloaded again",
                ));
            }
        }
        let summary = match (relink, manual.len()) {
            (0, 0) if items.is_empty() => "No game folders to re-link".to_string(),
            (r, m) => format!(
                "Re-link {} in Epic · {} to do in other launchers",
                plural(r, "game"),
                plural(m, "step")
            ),
        };
        Ok(Preview { summary, items })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        self.relocate();
        for (old, new) in &self.moved {
            ctx.log(format!("{old} is now {new}"));
        }
        let plan = self.epic_plan();
        let to_relink: Vec<EpicGame> = plan
            .iter()
            .filter(|(_, p)| *p == EpicPlan::Relink)
            .map(|(g, _)| g.clone())
            .collect();
        let mut fallback = Vec::new();
        let mut warnings = Vec::new();
        let mut done = 0;
        if !to_relink.is_empty() {
            if (self.is_epic_running)() {
                warnings.push(
                    "The Epic Games Launcher was open, so its games were not re-linked. \
                     Close it and run After reset again, or follow the steps below."
                        .to_string(),
                );
                fallback = to_relink;
            } else {
                match self.relink(&to_relink, ctx) {
                    Ok(journal) => {
                        done = journal.added_manifests.len();
                        if let Some(path) = &self.journal_path {
                            let mut all = EpicJournal::load(path);
                            all.added_manifests.extend(journal.added_manifests);
                            all.added_entries.extend(journal.added_entries);
                            crate::error::write_toml(path, &all)?;
                        }
                    }
                    Err(e) => {
                        ctx.log(format!("Epic re-link failed: {e}"));
                        warnings.push(format!("Epic games were not re-linked: {e}"));
                        fallback = to_relink;
                    }
                }
            }
        }
        let manual = self.manual(&fallback);
        ctx.progress(1.0, "Done");
        let mut report = StepReport::new(format!(
            "{} re-linked in Epic · {} to do in other launchers",
            plural(done, "game"),
            plural(manual.len(), "step")
        ));
        report.manual = manual;
        report.warnings = warnings;
        Ok(report)
    }
}

/// Takes out the Epic records After reset added (`ngplus launchers --undo`).
pub struct LaunchersUndo {
    epic: Option<EpicPaths>,
    journal_path: PathBuf,
}

impl LaunchersUndo {
    pub fn new() -> Result<Self> {
        Ok(LaunchersUndo {
            epic: EpicPaths::system(),
            journal_path: EpicJournal::default_path()?,
        })
    }

    pub fn with(epic: EpicPaths, journal_path: PathBuf) -> Self {
        LaunchersUndo {
            epic: Some(epic),
            journal_path,
        }
    }
}

impl Step for LaunchersUndo {
    fn title(&self) -> String {
        "Undo re-linked games".into()
    }

    fn preview(&mut self) -> Result<Preview> {
        let journal = EpicJournal::load(&self.journal_path);
        let mut items: Vec<PreviewItem> = journal
            .added_manifests
            .iter()
            .map(|p| {
                PreviewItem::new(
                    ItemKind::Remove,
                    p.display().to_string(),
                    "added by NewGame+",
                )
            })
            .collect();
        items.extend(journal.added_entries.iter().map(|a| {
            PreviewItem::new(
                ItemKind::Remove,
                format!("{a} in LauncherInstalled.dat"),
                "added by NewGame+; the game's files stay",
            )
        }));
        Ok(Preview {
            summary: if journal.is_empty() {
                "Nothing to undo".into()
            } else {
                "Epic forgets the games NewGame+ re-linked (their files stay)".into()
            },
            items,
        })
    }

    fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
        let journal = EpicJournal::load(&self.journal_path);
        for p in &journal.added_manifests {
            if p.is_file() {
                std::fs::remove_file(p).map_err(|e| Error::io("could not remove", p, e))?;
                ctx.log(format!("removed {}", p.display()));
            }
        }
        if let Some(paths) = &self.epic
            && !journal.added_entries.is_empty()
        {
            let dat = paths.installed_dat();
            if let Ok(text) = std::fs::read_to_string(&dat)
                && let Ok(mut doc) = serde_json::from_str::<serde_json::Value>(&text)
                && let Some(list) = doc
                    .get_mut("InstallationList")
                    .and_then(|l| l.as_array_mut())
            {
                list.retain(|e| {
                    !journal
                        .added_entries
                        .iter()
                        .any(|a| a.eq_ignore_ascii_case(entry_app_name(e)))
                });
                let text =
                    serde_json::to_string_pretty(&doc).map_err(|e| Error::msg(e.to_string()))?;
                crate::error::write_string(&dat, &text)?;
                ctx.log(format!(
                    "removed {} from {}",
                    plural(journal.added_entries.len(), "game"),
                    dat.display()
                ));
            }
        }
        if self.journal_path.is_file() {
            let _ = std::fs::remove_file(&self.journal_path);
        }
        Ok(StepReport::new(format!(
            "Undid {}",
            plural(journal.added_manifests.len(), "re-linked game")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VDF: &str = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"apps"
		{
			"228980"		"234285509"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"label"		""
	}
}"#;

    fn ctx_run(step: &mut dyn Step) -> StepReport {
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let log = crate::job::JobLog::none();
        step.preview().unwrap();
        step.run(&StepContext::new(0, &tx, &cancel, &log)).unwrap()
    }

    #[test]
    fn data_file_is_valid() {
        assert!(launchers().len() >= 6);
        for id in ["steam", "epic", "gog"] {
            assert!(launcher(id).unwrap().steps.contains("{path}"), "{id}");
        }
    }

    #[test]
    fn parses_steam_files() {
        assert_eq!(
            steam_library_paths(VDF),
            [r"C:\Program Files (x86)\Steam", r"D:\SteamLibrary"]
        );
        let acf =
            "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"name\"\t\t\"Example \\\"Game\\\"\"\n}\n";
        assert_eq!(steam_app_name(acf).as_deref(), Some("Example \"Game\""));
        assert_eq!(steam_library_paths("garbage {"), Vec::<String>::new());
    }

    #[test]
    fn finds_steam_games_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let steam = dir.path().join("Steam");
        let lib = dir.path().join("Lib");
        std::fs::create_dir_all(steam.join("steamapps")).unwrap();
        std::fs::create_dir_all(lib.join("steamapps")).unwrap();
        let vdf = format!(
            "\"libraryfolders\"{{\"0\"{{\"path\" \"{}\"}}\"1\"{{\"path\" \"{}\"}}}}",
            steam.display().to_string().replace('\\', "\\\\"),
            lib.display().to_string().replace('\\', "\\\\")
        );
        std::fs::write(steam.join("steamapps").join("libraryfolders.vdf"), vdf).unwrap();
        std::fs::write(
            lib.join("steamapps").join("appmanifest_1.acf"),
            "\"AppState\"{\"name\" \"Zeta\"}",
        )
        .unwrap();
        std::fs::write(
            lib.join("steamapps").join("appmanifest_2.acf"),
            "\"AppState\"{\"name\" \"Alpha\"}",
        )
        .unwrap();
        std::fs::write(
            lib.join("steamapps").join("appmanifest_3.acf"),
            "\"AppState\"{\"name\" \"Steamworks Common Redistributables\"}",
        )
        .unwrap();
        let libs = steam_libraries(&steam);
        assert_eq!(libs.len(), 1, "the empty Steam folder is left out");
        assert_eq!(libs[0].games, ["Alpha", "Zeta"]);
    }

    fn epic_pc(root: &Path, game_dir: &Path) -> EpicPaths {
        let paths = EpicPaths {
            root: root.to_path_buf(),
        };
        std::fs::create_dir_all(paths.manifests()).unwrap();
        std::fs::create_dir_all(paths.installed_dat().parent().unwrap()).unwrap();
        let item = serde_json::json!({
            "DisplayName": "Example Game",
            "AppName": "ExampleApp",
            "InstallLocation": game_dir.display().to_string(),
            "bIsIncompleteInstall": false,
        });
        std::fs::write(paths.manifests().join("ABC.item"), item.to_string()).unwrap();
        let dat = serde_json::json!({ "InstallationList": [
            { "InstallLocation": game_dir.display().to_string(), "AppName": "ExampleApp", "NamespaceId": "n", "ItemId": "i", "ArtifactId": "ExampleApp", "AppVersion": "1" }
        ]});
        std::fs::write(paths.installed_dat(), dat.to_string()).unwrap();
        paths
    }

    #[test]
    fn epic_games_are_saved_relinked_and_undone() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Games").join("Example");
        std::fs::create_dir_all(&game).unwrap();
        let old_pc = epic_pc(&dir.path().join("old"), &game);
        let backup = BackupDir::new(dir.path().join("backup"));

        let mut save = LaunchersBackup::with(backup.clone(), None, Some(old_pc), vec![]);
        ctx_run(&mut save);
        let saved = read_saved(&backup).unwrap();
        assert_eq!(saved.epic.len(), 1);
        assert_eq!(saved.epic[0].name, "Example Game");
        assert!(saved.epic[0].installed_entry.contains("ExampleApp"));
        assert!(
            backup
                .launchers_dir()
                .join("epic")
                .join("ABC.item")
                .is_file()
        );

        // The fresh PC: Epic installed, knows nothing; one unrelated game.
        let new_pc = EpicPaths {
            root: dir.path().join("new"),
        };
        std::fs::create_dir_all(new_pc.installed_dat().parent().unwrap()).unwrap();
        std::fs::write(
            new_pc.installed_dat(),
            r#"{"InstallationList":[{"AppName":"Other","InstallLocation":"X:\\Other"}]}"#,
        )
        .unwrap();
        let journal = dir.path().join("journal.toml");
        let mut restore =
            LaunchersRestore::with(backup.clone(), new_pc.clone(), journal.clone()).unwrap();
        let preview = restore.preview().unwrap();
        assert!(preview.items.iter().any(|i| i.kind == ItemKind::Add));
        let report = ctx_run(&mut restore);
        assert!(
            report.summary.starts_with("1 game re-linked"),
            "{}",
            report.summary
        );
        assert!(new_pc.manifests().join("ABC.item").is_file());
        let names: Vec<String> = installed_list(&new_pc)
            .iter()
            .map(|e| entry_app_name(e).to_string())
            .collect();
        assert_eq!(names, ["Other", "ExampleApp"]);

        // Running it again changes nothing: Epic already knows the game.
        let mut again = LaunchersRestore::with(backup, new_pc.clone(), journal.clone()).unwrap();
        assert!(
            again
                .preview()
                .unwrap()
                .summary
                .starts_with("Re-link 0 games")
        );

        let mut undo = LaunchersUndo::with(new_pc.clone(), journal.clone());
        ctx_run(&mut undo);
        assert!(!new_pc.manifests().join("ABC.item").exists());
        let names: Vec<String> = installed_list(&new_pc)
            .iter()
            .map(|e| entry_app_name(e).to_string())
            .collect();
        assert_eq!(names, ["Other"], "the user's own entries stay");
        assert!(!journal.exists());
        assert!(game.is_dir(), "game files are never touched");
    }

    #[test]
    fn games_on_a_drive_with_a_new_letter_are_found() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("newdrive").display().to_string();
        let game = Path::new(&root).join("Epic Games").join("Example");
        std::fs::create_dir_all(&game).unwrap();
        let old = r"Q:\Epic Games\Example";
        let backup = BackupDir::new(dir.path().join("backup"));
        let epic_dir = backup.launchers_dir().join("epic");
        std::fs::create_dir_all(&epic_dir).unwrap();
        std::fs::write(
            epic_dir.join("ABC.item"),
            serde_json::json!({
                "AppName": "ExampleApp",
                "InstallLocation": old,
                "ManifestLocation": format!(r"{old}\.egstore"),
                "Other": r"C:\ProgramData\Epic",
            })
            .to_string(),
        )
        .unwrap();
        let saved = SavedLaunchers {
            epic: vec![EpicGame {
                name: "Example Game".into(),
                app_name: "ExampleApp".into(),
                install_location: old.into(),
                manifest: "ABC.item".into(),
                installed_entry:
                    serde_json::json!({ "AppName": "ExampleApp", "InstallLocation": old })
                        .to_string(),
            }],
            ..Default::default()
        };
        crate::error::write_toml(saved_path(&backup), &saved).unwrap();
        let new_pc = EpicPaths {
            root: dir.path().join("new"),
        };
        let mut restore =
            LaunchersRestore::with(backup, new_pc.clone(), dir.path().join("j.toml")).unwrap();
        restore.roots = vec!["Q:".into(), root.clone()];
        let preview = restore.preview().unwrap();
        assert!(
            preview.summary.starts_with("Re-link 1 game"),
            "{}",
            preview.summary
        );
        assert!(
            preview.items[0]
                .detail
                .contains(r"was Q:\Epic Games\Example")
        );
        let report = ctx_run(&mut restore);
        assert!(report.summary.starts_with("1 game re-linked"));

        let now = game.display().to_string();
        let item: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(new_pc.manifests().join("ABC.item")).unwrap(),
        )
        .unwrap();
        assert_eq!(item["InstallLocation"], now.as_str());
        assert_eq!(
            item["ManifestLocation"],
            format!(r"{now}\.egstore").as_str()
        );
        assert_eq!(item["Other"], r"C:\ProgramData\Epic");
        let list = installed_list(&new_pc);
        assert_eq!(list[0]["InstallLocation"], now.as_str());
    }

    #[test]
    fn moved_folders_need_one_match() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a").display().to_string();
        let b = dir.path().join("b").display().to_string();
        std::fs::create_dir_all(Path::new(&a).join("Games")).unwrap();
        assert_eq!(
            find_moved(r"Q:\Games", &[a.clone(), b.clone()]),
            Some(format!(r"{a}\Games"))
        );
        std::fs::create_dir_all(Path::new(&b).join("Games")).unwrap();
        assert_eq!(find_moved(r"Q:\Games", &[a, b]), None, "two drives have it");
        assert_eq!(find_moved(r"\\server\share", &[]), None);
    }

    #[test]
    fn missing_folders_are_not_relinked() {
        let dir = tempfile::tempdir().unwrap();
        let backup = BackupDir::new(dir.path().join("backup"));
        let saved = SavedLaunchers {
            steam: vec![SteamLibrary {
                path: dir.path().join("gone").display().to_string(),
                games: vec!["A".into()],
            }],
            epic: vec![EpicGame {
                name: "Gone".into(),
                app_name: "Gone".into(),
                install_location: dir.path().join("gone").display().to_string(),
                manifest: "G.item".into(),
                installed_entry: String::new(),
            }],
            gog: vec![],
        };
        crate::error::write_toml(saved_path(&backup), &saved).unwrap();
        let new_pc = EpicPaths {
            root: dir.path().join("new"),
        };
        let mut restore =
            LaunchersRestore::with(backup, new_pc.clone(), dir.path().join("j.toml")).unwrap();
        let report = ctx_run(&mut restore);
        assert!(report.summary.starts_with("0 games re-linked"));
        assert!(report.manual.is_empty(), "nothing to add in Steam either");
        assert!(!new_pc.manifests().exists());
    }
}
