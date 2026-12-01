//! "Before reset": pick a drive, choose what to save, preview, back up, then
//! "Ready to reset".

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ngplus_core::apps::AppsBackup;
use ngplus_core::backup_dir::{BackupDir, ago, check_location, plural};
use ngplus_core::folders::{self, FoldersBackup};
use ngplus_core::job::{JobLog, Preview, Step};
use ngplus_core::launchers::LaunchersBackup;
use ngplus_core::paths::{contract_env, format_bytes};
use ngplus_core::plan::{FinishBackup, Part};
use ngplus_core::profile::{FolderSpec, Profile};
use ngplus_core::saves::SavesBackup;
use ngplus_core::settings::{LeftOut, Settings};
use ngplus_core::system::Drive;
use ngplus_core::tweaks::SettingsBackup;
use slint::{ComponentHandle, SharedString};

use super::util::{card, chips, model, section, strings};
use super::{jobrun, ready, refresh_home};
use crate::{AppWindow, BeforeState, CheckRow, DriveRow};

const CARDS: [(Part, &str); 4] = [
    (Part::Apps, "Apps"),
    (Part::Saves, "Game saves"),
    (Part::Folders, "Folders"),
    (Part::Settings, "Settings"),
];

type Slot<T> = Arc<Mutex<Option<T>>>;
type PreviewResult = Option<Result<Preview, String>>;

struct FolderChoice {
    spec: FolderSpec,
    checked: bool,
    /// Added with "Add folder" (kept in settings), not from the profile.
    extra: bool,
}

impl FolderChoice {
    fn key(&self) -> String {
        folder_key(&self.spec)
    }
}

fn folder_key(spec: &FolderSpec) -> String {
    spec.expanded_path()
        .to_string_lossy()
        .trim_end_matches('\\')
        .to_lowercase()
}

struct Before {
    drives: Vec<Drive>,
    backup: Option<BackupDir>,
    profile: Profile,
    checked: [bool; 4],
    apps_step: Slot<AppsBackup>,
    apps_preview: PreviewResult,
    saves_step: Slot<SavesBackup>,
    saves_preview: PreviewResult,
    saves_info: Option<SavesInfo>,
    launchers_step: Slot<LaunchersBackup>,
    launchers_preview: PreviewResult,
    /// Installed games on other drives (Steam, Epic, GOG).
    launcher_games: usize,
    settings_step: Slot<SettingsBackup>,
    settings_preview: PreviewResult,
    settings_names: Vec<String>,
    /// What can be ticked in each card: (id, name) for apps and settings,
    /// (name, size) for game saves.
    apps_choices: Vec<(String, String)>,
    settings_choices: Vec<(String, String)>,
    /// Items the user unticked (kept in settings).
    left_out: LeftOut,
    /// Which cards show their list, in CARDS order.
    open: [bool; 4],
    folders: Vec<FolderChoice>,
    /// (files, bytes) per folder key; `None` = the folder doesn't exist.
    /// Missing key = still counting.
    folder_info: HashMap<String, Option<(usize, u64)>>,
    folder_message: String,
    folders_step: Slot<FoldersBackup>,
    folders_preview: PreviewResult,
    /// Bumped on every "Preview backup", so a late result is ignored.
    preview_gen: u32,
    /// Background scans still running.
    scanning: u8,
    scanned: bool,
}

/// What the saves scan found, for the card.
#[derive(Clone)]
struct SavesInfo {
    has_ludusavi: bool,
    /// (name, size) of every game found.
    games: Vec<(String, String)>,
    /// (name, bytes) for the totals.
    sizes: Vec<(String, u64)>,
}

thread_local! {
    static STATE: RefCell<Before> = RefCell::new(Before {
        drives: Vec::new(),
        backup: None,
        profile: Profile::built_in_default(),
        checked: [true; 4],
        apps_step: Arc::new(Mutex::new(None)),
        apps_preview: None,
        saves_step: Arc::new(Mutex::new(None)),
        saves_preview: None,
        saves_info: None,
        launchers_step: Arc::new(Mutex::new(None)),
        launchers_preview: None,
        launcher_games: 0,
        settings_step: Arc::new(Mutex::new(None)),
        settings_preview: None,
        settings_names: Vec::new(),
        apps_choices: Vec::new(),
        settings_choices: Vec::new(),
        left_out: LeftOut::default(),
        open: [false; 4],
        folders: Vec::new(),
        folder_info: HashMap::new(),
        folder_message: String::new(),
        folders_step: Arc::new(Mutex::new(None)),
        folders_preview: None,
        preview_gen: 0,
        scanning: 0,
        scanned: false,
    });
}

fn with<R>(f: impl FnOnce(&mut Before) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

fn take<T>(slot: &Slot<T>) -> Option<T> {
    slot.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn put<T>(slot: &Slot<T>, value: T) {
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(value);
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    render(ui);

    let weak = ui.as_weak();
    state.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            refresh_drives(&ui);
            with(|s| {
                s.scanned = false;
                s.folder_info.clear();
            });
            scan(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_select_drive(move |index| {
        if let Some(ui) = weak.upgrade() {
            select_drive(&ui, index as usize);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_category(move |index| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.checked.get_mut(index as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_add_folder(move || {
        if let Some(ui) = weak.upgrade() {
            add_folder(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_folder(move |index| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(f) = s.folders.get_mut(index as usize) {
                    f.checked = !f.checked;
                }
                s.folder_message.clear();
            });
            save_extra_folders();
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_item(move |key, index| {
        if let Some(ui) = weak.upgrade() {
            toggle_item(&ui, key.as_str(), index as usize);
        }
    });

    let weak = ui.as_weak();
    state.on_set_all(move |key, on| {
        if let Some(ui) = weak.upgrade() {
            set_all(&ui, key.as_str(), on);
        }
    });

    let weak = ui.as_weak();
    state.on_set_open(move |key, open| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(i) = CARDS.iter().position(|(p, _)| p.key() == key.as_str()) {
                    s.open[i] = open;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_make_preview(move || {
        if let Some(ui) = weak.upgrade() {
            make_preview(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_run(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_finished(move || {
        if let Some(ui) = weak.upgrade() {
            let backup = with(|s| s.backup.clone());
            match backup {
                Some(b) if b.exists() => {
                    ui.global::<BeforeState>().set_stage(3);
                    ready::enter(&ui, b);
                }
                _ => {
                    ui.global::<BeforeState>().set_stage(0);
                    ui.set_current_screen(crate::Screen::Home);
                }
            }
        }
    });
}

/// Called when the screen is opened.
pub fn on_enter(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    if state.get_stage() == 3 {
        // Coming back after "Ready to reset": start over.
        state.set_stage(0);
    }
    if state.get_stage() != 0 {
        return;
    }
    let settings = Settings::load();
    with(|s| {
        s.profile = settings.load_profile();
        s.left_out = settings.left_out.clone();
        load_folders(s, &settings);
    });
    refresh_drives(ui);
    scan(ui);
}

/// Profile folders plus the ones added earlier, keeping ticks the user
/// already changed in this session.
fn load_folders(s: &mut Before, settings: &Settings) {
    let old: HashMap<String, bool> = s.folders.iter().map(|f| (f.key(), f.checked)).collect();
    let mut list: Vec<FolderChoice> = Vec::new();
    let profile = s.profile.folders.iter().map(|f| (f, false));
    let extra = settings.extra_folders.iter().map(|f| (f, true));
    for (spec, is_extra) in profile.chain(extra) {
        let key = folder_key(spec);
        if list.iter().any(|f| f.key() == key) {
            continue;
        }
        list.push(FolderChoice {
            spec: spec.clone(),
            checked: old.get(&key).copied().unwrap_or(true),
            extra: is_extra,
        });
    }
    s.folders = list;
}

fn save_extra_folders() {
    let extra: Vec<FolderSpec> = with(|s| {
        s.folders
            .iter()
            .filter(|f| f.extra && f.checked)
            .map(|f| f.spec.clone())
            .collect()
    });
    let mut settings = Settings::load();
    if settings.extra_folders != extra {
        settings.extra_folders = extra;
        if let Err(e) = settings.save() {
            tracing::warn!(%e, "could not save added folders");
        }
    }
}

/// Adds `id` to `list` or takes it out again.
fn flip(list: &mut Vec<String>, id: &str) {
    match list.iter().position(|x| x.eq_ignore_ascii_case(id)) {
        Some(i) => {
            list.remove(i);
        }
        None => list.push(id.to_string()),
    }
}

fn is_in(list: &[String], id: &str) -> bool {
    list.iter().any(|x| x.eq_ignore_ascii_case(id))
}

/// Ticks or unticks one app, game save or setting, remembers it, and
/// updates that card's preview (the scan is kept, so this is quick).
fn toggle_item(ui: &AppWindow, key: &str, index: usize) {
    let left_out = with(|s| {
        match key {
            "apps" => {
                let (id, _) = s.apps_choices.get(index)?.clone();
                flip(&mut s.left_out.apps, &id);
            }
            "saves" => {
                let (name, _) = s.saves_info.as_ref()?.games.get(index)?.clone();
                flip(&mut s.left_out.saves, &name);
            }
            "settings" => {
                let (id, _) = s.settings_choices.get(index)?.clone();
                flip(&mut s.left_out.settings, &id);
            }
            _ => return None,
        }
        refresh_previews(s);
        Some(s.left_out.clone())
    });
    remember_left_out(left_out);
    render(ui);
}

/// "All" (`on`) ticks every item of a card's list, "None" unticks them all.
/// Items left out earlier that weren't found this time stay as they were.
fn set_all(ui: &AppWindow, key: &str, on: bool) {
    let left_out = with(|s| {
        let (list, ids): (&mut Vec<String>, Vec<String>) = match key {
            "apps" => (
                &mut s.left_out.apps,
                s.apps_choices.iter().map(|(id, _)| id.clone()).collect(),
            ),
            "saves" => (
                &mut s.left_out.saves,
                s.saves_info
                    .as_ref()?
                    .games
                    .iter()
                    .map(|(name, _)| name.clone())
                    .collect(),
            ),
            "settings" => (
                &mut s.left_out.settings,
                s.settings_choices
                    .iter()
                    .map(|(id, _)| id.clone())
                    .collect(),
            ),
            _ => return None,
        };
        list.retain(|x| !is_in(&ids, x));
        if !on {
            list.extend(ids);
        }
        refresh_previews(s);
        Some(s.left_out.clone())
    });
    remember_left_out(left_out);
    render(ui);
}

/// Keeps the left-out lists in the settings file for the next backup.
fn remember_left_out(left_out: Option<LeftOut>) {
    let Some(left_out) = left_out else { return };
    let mut settings = Settings::load();
    if settings.left_out != left_out {
        settings.left_out = left_out;
        if let Err(e) = settings.save() {
            tracing::warn!(%e, "could not remember what was left out");
        }
    }
}

/// Hands the left-out lists to the scanned steps and redoes their previews.
fn refresh_previews(s: &mut Before) {
    if let Some(step) = s
        .apps_step
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        step.set_left_out(s.left_out.apps.clone());
        s.apps_preview = Some(step.preview().map_err(|e| e.to_string()));
    }
    if let Some(step) = s
        .saves_step
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        step.set_left_out(s.left_out.saves.clone());
        s.saves_preview = Some(step.preview().map_err(|e| e.to_string()));
    }
    if let Some(step) = s
        .settings_step
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        step.set_left_out(s.left_out.settings.clone());
        s.settings_preview = Some(step.preview().map_err(|e| e.to_string()));
    }
}

fn apps_rows(s: &Before) -> Vec<CheckRow> {
    s.apps_choices
        .iter()
        .map(|(id, name)| {
            let out = is_in(&s.left_out.apps, id);
            check_row(id, name, if out { "left out" } else { "" }, out)
        })
        .collect()
}

fn saves_rows(s: &Before) -> Vec<CheckRow> {
    let games = s.saves_info.as_ref().map(|i| i.games.as_slice());
    games
        .unwrap_or_default()
        .iter()
        .map(|(name, size)| {
            let out = is_in(&s.left_out.saves, name);
            let detail = if out { "left out" } else { size.as_str() };
            check_row(name, name, detail, out)
        })
        .collect()
}

fn settings_rows(s: &Before) -> Vec<CheckRow> {
    s.settings_choices
        .iter()
        .map(|(id, name)| {
            let out = is_in(&s.left_out.settings, id);
            check_row(id, name, if out { "left out" } else { "" }, out)
        })
        .collect()
}

fn check_row(id: &str, label: &str, detail: &str, left_out: bool) -> CheckRow {
    CheckRow {
        id: id.into(),
        label: label.into(),
        detail: detail.into(),
        checked: !left_out,
        enabled: true,
        warn: left_out,
    }
}

/// Adds "N left out …" to a card's warning line.
fn add_warn(c: &mut crate::CategoryCard, text: String) {
    c.warn = if c.warn.is_empty() {
        text.into()
    } else {
        // One warning per line reads easier than a long joined one.
        format!("{}\n{text}", c.warn).into()
    };
}

fn refresh_drives(ui: &AppWindow) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let drives = ngplus_core::system::list_drives().unwrap_or_else(|e| {
            tracing::warn!(%e, "could not list drives");
            Vec::new()
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let last = Settings::load()
                .last_backup
                .and_then(|p| ngplus_core::paths::drive_of(Path::new(&p)));
            let current = with(|s| {
                s.backup
                    .as_ref()
                    .and_then(|b| ngplus_core::paths::drive_of(b.root()))
            });
            let preferred = current.or(last);
            let index = preferred
                .and_then(|l| drives.iter().position(|d| d.letter == l && !d.is_windows))
                .or_else(|| drives.iter().position(|d| !d.is_windows));
            let state = ui.global::<BeforeState>();
            state.set_drive_names(strings(drives.iter().map(|d| {
                if d.is_windows {
                    format!("{} · Windows drive", d.describe())
                } else {
                    d.describe()
                }
            })));
            state.set_drives(model(
                drives
                    .iter()
                    .map(|d| DriveRow {
                        letter: d.letter.as_str().into(),
                        text: d.describe().into(),
                        disabled: d.is_windows,
                    })
                    .collect(),
            ));
            with(|s| s.drives = drives);
            match index {
                Some(i) => select_drive(&ui, i),
                None => {
                    with(|s| s.backup = None);
                    state.set_drive_index(-1);
                    state.set_target(SharedString::new());
                    state.set_location_error(
                        "Plug in another drive or a USB stick for the backup. \
                         It can't go on the Windows drive, because a reset wipes it."
                            .into(),
                    );
                    render(&ui);
                }
            }
        });
    });
}

fn select_drive(ui: &AppWindow, index: usize) {
    let state = ui.global::<BeforeState>();
    let Some(drive) = with(|s| s.drives.get(index).cloned()) else {
        return;
    };
    state.set_drive_index(index as i32);
    let backup = BackupDir::on_drive(&drive.letter);
    match check_location(&backup) {
        Ok(()) => {
            let existing = backup
                .read_manifest()
                .ok()
                .and_then(|m| m.updated_at())
                .map(|when| format!(" · updates the backup from {}", ago(when)))
                .unwrap_or_default();
            state.set_target(format!("Saved to {}{existing}", backup.root().display()).into());
            state.set_location_error(SharedString::new());
            with(|s| s.backup = Some(backup));
        }
        Err(e) => {
            state.set_target(SharedString::new());
            state.set_location_error(e.to_string().into());
            with(|s| s.backup = None);
        }
    }
    render(ui);
}

/// Scans what can be backed up, in the background: apps, game saves and
/// settings side by side, and folder sizes one by one.
fn scan(ui: &AppWindow) {
    let start = with(|s| {
        if s.scanning > 0 || s.scanned {
            return None;
        }
        s.apps_preview = None;
        s.saves_preview = None;
        s.saves_info = None;
        s.launchers_preview = None;
        s.settings_preview = None;
        let saves = s.profile.saves.enabled && Part::Saves.available();
        s.scanning = if saves { 4 } else { 3 };
        Some((
            s.profile.apps.skip.clone(),
            s.apps_step.clone(),
            saves.then(|| s.saves_step.clone()),
            s.settings_step.clone(),
            s.launchers_step.clone(),
            s.left_out.clone(),
        ))
    });
    let Some((skip, apps_slot, saves_slot, settings_slot, launchers_slot, left_out)) = start else {
        scan_folder_sizes(ui);
        return;
    };
    render(ui);

    // The backup folder is set when the user starts; any path works for scanning.
    let weak = ui.as_weak();
    let left_apps = left_out.apps.clone();
    std::thread::spawn(move || {
        let mut step = AppsBackup::new(BackupDir::new("."), skip);
        step.set_left_out(left_apps);
        let preview = step.preview().map_err(|e| e.to_string());
        let choices = step.choices();
        put(&apps_slot, step);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            with(|s| {
                s.apps_preview = Some(preview);
                s.apps_choices = choices;
            });
            scan_done(&ui);
        });
    });

    if let Some(slot) = saves_slot {
        let weak = ui.as_weak();
        let left_saves = left_out.saves.clone();
        std::thread::spawn(move || {
            let mut step = SavesBackup::new(BackupDir::new("."));
            step.set_left_out(left_saves);
            let preview = step.preview().map_err(|e| e.to_string());
            let active = || step.scan().into_iter().flat_map(|s| s.active());
            let info = SavesInfo {
                has_ludusavi: step.has_ludusavi(),
                games: active().map(|g| (g.name.clone(), g.describe())).collect(),
                sizes: active().map(|g| (g.name.clone(), g.bytes)).collect(),
            };
            put(&slot, step);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                with(|s| {
                    s.saves_preview = Some(preview);
                    s.saves_info = Some(info);
                });
                scan_done(&ui);
            });
        });
    }

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut step = LaunchersBackup::new(BackupDir::new("."));
        let preview = step.preview().map_err(|e| e.to_string());
        let found = step.found();
        let games = found
            .steam
            .iter()
            .filter(|l| !ngplus_core::paths::is_on_windows_drive(std::path::Path::new(&l.path)))
            .map(|l| l.games.len())
            .sum::<usize>()
            + found
                .epic
                .iter()
                .filter(|g| {
                    !ngplus_core::paths::is_on_windows_drive(std::path::Path::new(
                        &g.install_location,
                    ))
                })
                .count()
            + found
                .gog
                .iter()
                .filter(|g| !ngplus_core::paths::is_on_windows_drive(std::path::Path::new(&g.path)))
                .count();
        put(&launchers_slot, step);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            with(|s| {
                s.launchers_preview = Some(preview);
                s.launcher_games = games;
            });
            scan_done(&ui);
        });
    });

    let weak = ui.as_weak();
    let left_settings = left_out.settings;
    std::thread::spawn(move || {
        let mut step = SettingsBackup::new(BackupDir::new("."));
        step.set_left_out(left_settings);
        let preview = step.preview().map_err(|e| e.to_string());
        let names = step.found_names();
        let choices = step.choices();
        put(&settings_slot, step);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            with(|s| {
                s.settings_preview = Some(preview);
                s.settings_names = names;
                s.settings_choices = choices;
            });
            scan_done(&ui);
        });
    });

    scan_folder_sizes(ui);
}

fn scan_done(ui: &AppWindow) {
    with(|s| {
        s.scanning = s.scanning.saturating_sub(1);
        if s.scanning == 0 {
            s.scanned = true;
        }
    });
    render(ui);
}

/// Counts files and bytes of every folder not counted yet.
fn scan_folder_sizes(ui: &AppWindow) {
    let specs: Vec<FolderSpec> = with(|s| {
        s.folders
            .iter()
            .filter(|f| !s.folder_info.contains_key(&f.key()))
            .map(|f| f.spec.clone())
            .collect()
    });
    if specs.is_empty() {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        for spec in specs {
            let root = spec.expanded_path();
            let info = root.is_dir().then(|| {
                let exclude = folders::exclude_set(&spec.exclude)
                    .or_else(|_| folders::exclude_set(&[]))
                    .ok();
                match exclude {
                    Some(ex) => {
                        let scan = folders::scan(&root, &ex);
                        (scan.files.len(), scan.bytes())
                    }
                    None => (0, 0),
                }
            });
            let key = folder_key(&spec);
            let alive = weak
                .upgrade_in_event_loop(move |ui| {
                    with(|s| s.folder_info.insert(key, info));
                    render(&ui);
                })
                .is_ok();
            if !alive {
                break;
            }
        }
    });
}

/// Why a folder can't be added, if it can't.
fn folder_problem(path: &Path, backup: Option<&BackupDir>, s: &Before) -> Option<String> {
    let text = path.to_string_lossy().to_lowercase();
    let text = text.trim_end_matches('\\');
    if path.parent().is_none() || text.len() <= 3 {
        return Some("Pick a folder, not a whole drive.".into());
    }
    let windows = format!(
        "{}\\windows",
        ngplus_core::paths::windows_drive().to_lowercase()
    );
    if text == windows || text.starts_with(&format!("{windows}\\")) {
        return Some("The Windows folder can't be backed up.".into());
    }
    if let Some(b) = backup {
        let root = b.root().to_string_lossy().to_lowercase();
        let root = root.trim_end_matches('\\');
        let inside = |a: &str, b: &str| a == b || a.starts_with(&format!("{b}\\"));
        if inside(text, root) || inside(root, text) {
            return Some("That folder holds the backup itself; pick another one.".into());
        }
    }
    if s.folders.iter().any(|f| f.key() == text && f.checked) {
        return Some("That folder is already in the list.".into());
    }
    None
}

fn add_folder(ui: &AppWindow) {
    let weak = ui.as_weak();
    // The dialog is modal; keep it off the event loop thread.
    std::thread::spawn(move || {
        let picked = rfd::FileDialog::new()
            .set_title("Choose a folder to back up")
            .pick_folder();
        let Some(path) = picked else { return };
        let _ = weak.upgrade_in_event_loop(move |ui| added_folder(&ui, path));
    });
}

fn added_folder(ui: &AppWindow, path: PathBuf) {
    let problem = with(|s| folder_problem(&path, s.backup.as_ref(), s));
    if let Some(problem) = problem {
        with(|s| s.folder_message = problem);
        render(ui);
        return;
    }
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    let spec = FolderSpec {
        name,
        path: contract_env(&path.to_string_lossy()),
        exclude: Vec::new(),
    };
    with(|s| {
        s.folder_message.clear();
        let key = folder_key(&spec);
        match s.folders.iter_mut().find(|f| f.key() == key) {
            // An unticked one: just tick it again.
            Some(f) => f.checked = true,
            None => s.folders.push(FolderChoice {
                spec,
                checked: true,
                extra: true,
            }),
        }
    });
    save_extra_folders();
    scan_folder_sizes(ui);
    render(ui);
}

fn saves_card(c: &mut crate::CategoryCard, s: &Before) {
    saves_only_card(c, s);
    if s.launcher_games > 0 {
        let text = format!(
            "{} on other drives remembered, so they aren't downloaded again",
            plural(s.launcher_games, "installed game")
        );
        c.note = if c.note.is_empty() {
            text.into()
        } else {
            format!("{} · {text}", c.note).into()
        };
    }
}

fn saves_only_card(c: &mut crate::CategoryCard, s: &Before) {
    if !s.profile.saves.enabled {
        c.note = "Turned off in your profile.".into();
        c.checked = false;
        return;
    }
    match (&s.saves_preview, &s.saves_info) {
        (Some(Err(e)), _) => c.error = e.as_str().into(),
        (Some(Ok(_)), Some(info)) if !info.has_ludusavi => {
            c.note = "Uses Ludusavi, a free game save tool. It is downloaded with winget \
                      when the backup starts."
                .into();
        }
        (Some(Ok(_)), Some(info)) => {
            let chosen: Vec<&(String, u64)> = info
                .sizes
                .iter()
                .filter(|(name, _)| !is_in(&s.left_out.saves, name))
                .collect();
            let names: Vec<String> = chosen.iter().map(|(n, _)| n.clone()).collect();
            let left = info.sizes.len() - chosen.len();
            c.count = if left > 0 {
                format!("{} of {}", chosen.len(), info.sizes.len())
            } else {
                format!("{} found", info.sizes.len())
            }
            .into();
            let (chips, more) = chips(&names, 4);
            c.chips = chips;
            c.more = more;
            let bytes: u64 = chosen.iter().map(|(_, b)| b).sum();
            c.note = format!("{} · found by Ludusavi", format_bytes(bytes)).into();
            c.can_open = !info.sizes.is_empty();
            if left > 0 {
                add_warn(
                    c,
                    format!(
                        "{} left out: lost in the reset unless the game keeps it online",
                        plural(left, "save")
                    ),
                );
            }
        }
        _ => c.busy = true,
    }
}

fn apps_card(c: &mut crate::CategoryCard, s: &Before) {
    match &s.apps_preview {
        None => c.busy = true,
        Some(Ok(p)) => {
            use ngplus_core::job::ItemKind;
            let names: Vec<String> = p
                .items
                .iter()
                .filter(|i| i.kind == ItemKind::Add)
                .map(|i| i.label.clone())
                .collect();
            let manual = p
                .items
                .iter()
                .filter(|i| i.kind == ItemKind::Manual)
                .count();
            let left = p
                .items
                .iter()
                .filter(|i| i.kind == ItemKind::Warning)
                .count();
            c.count = if left > 0 {
                format!(
                    "{} of {}",
                    names.len() + manual,
                    names.len() + manual + left
                )
            } else {
                format!("{} found", names.len() + manual)
            }
            .into();
            let (chips, more) = chips(&names, 4);
            c.chips = chips;
            c.more = more;
            c.can_open = !s.apps_choices.is_empty();
            c.note = format!("{} via winget", names.len()).into();
            if manual > 0 {
                c.warn = format!("{manual} need a manual install").into();
            }
            if left > 0 {
                add_warn(
                    c,
                    format!(
                        "{} left out: not reinstalled after the reset",
                        plural(left, "app")
                    ),
                );
            }
        }
        Some(Err(e)) => c.error = e.as_str().into(),
    }
}

/// (files, bytes) of the ticked folders that exist, and whether any is
/// still being counted.
fn chosen_folder_totals(s: &Before) -> (usize, u64, usize, bool) {
    let (mut files, mut bytes, mut count, mut counting) = (0, 0, 0, false);
    for f in s.folders.iter().filter(|f| f.checked) {
        match s.folder_info.get(&f.key()) {
            None => counting = true,
            Some(Some((n, b))) => {
                files += n;
                bytes += b;
                count += 1;
            }
            Some(None) => {}
        }
    }
    (files, bytes, count, counting)
}

fn folders_card(c: &mut crate::CategoryCard, s: &Before) {
    let (files, bytes, count, counting) = chosen_folder_totals(s);
    c.count = format!("{count} chosen").into();
    if s.folders.is_empty() {
        c.note = "Add the folders you want to keep.".into();
    } else if counting {
        c.note = "Counting files…".into();
    } else if count > 0 {
        c.note = format!("{} · {}", format_bytes(bytes), plural(files, "file")).into();
    }
    c.warn = s.folder_message.as_str().into();
    let left = s
        .folders
        .iter()
        .filter(|f| !f.checked && matches!(s.folder_info.get(&f.key()), Some(Some(_))))
        .count();
    if left > 0 {
        add_warn(
            c,
            format!("{} left out: wiped in the reset", plural(left, "folder")),
        );
    }
}

fn folder_rows(s: &Before) -> Vec<CheckRow> {
    s.folders
        .iter()
        .map(|f| {
            let info = s.folder_info.get(&f.key());
            let detail = match info {
                None => "…".to_string(),
                Some(None) => "not found".to_string(),
                Some(Some((n, b))) => format!("{} · {}", format_bytes(*b), plural(*n, "file")),
            };
            let exists = !matches!(info, Some(None));
            let left_out = exists && !f.checked;
            let detail = if left_out {
                "left out".to_string()
            } else {
                detail
            };
            CheckRow {
                id: f.key().into(),
                label: f.spec.name.as_str().into(),
                detail: detail.into(),
                checked: f.checked && exists,
                enabled: exists,
                warn: left_out,
            }
        })
        .collect()
}

fn settings_card(c: &mut crate::CategoryCard, s: &Before) {
    match &s.settings_preview {
        None => c.busy = true,
        Some(Err(e)) => c.error = e.as_str().into(),
        Some(Ok(_)) => {
            let all = &s.settings_names;
            let names: Vec<String> = s
                .settings_choices
                .iter()
                .filter(|(id, _)| !is_in(&s.left_out.settings, id))
                .map(|(_, name)| name.clone())
                .collect();
            let left = s.settings_choices.len() - names.len();
            c.count = if left > 0 {
                format!("{} of {}", names.len(), all.len())
            } else {
                format!("{} found", all.len())
            }
            .into();
            let (chips, more) = chips(&names, 4);
            c.chips = chips;
            c.more = more;
            c.can_open = !s.settings_choices.is_empty();
            if left > 0 {
                add_warn(
                    c,
                    format!("{} left out: off after the reset", plural(left, "setting")),
                );
            }
            let names = all;
            let extra = s
                .profile
                .tweaks
                .enable
                .iter()
                .filter(|id| {
                    ngplus_core::tweaks::find(id).is_some_and(|t| !names.contains(&t.name))
                })
                .count();
            c.note = if extra > 0 {
                format!(
                    "Turned on again after the reset, plus {} from your profile",
                    extra
                )
            } else {
                "Turned on again after the reset".to_string()
            }
            .into();
        }
    }
}

/// Whether a ticked part can actually be backed up.
fn part_ok(s: &Before, part: Part) -> bool {
    match part {
        Part::Apps => !matches!(s.apps_preview, Some(Err(_))),
        Part::Saves => {
            // Not when every game found was unticked.
            let all_left_out = s.saves_info.as_ref().is_some_and(|i| {
                !i.games.is_empty()
                    && i.games
                        .iter()
                        .all(|(name, _)| is_in(&s.left_out.saves, name))
            });
            s.profile.saves.enabled && !matches!(s.saves_preview, Some(Err(_))) && !all_left_out
        }
        Part::Folders => {
            let (_, _, count, counting) = chosen_folder_totals(s);
            count > 0 || counting
        }
        Part::Settings => !matches!(s.settings_preview, Some(Err(_))),
        _ => false,
    }
}

fn render(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    let (cards, rows, can_continue, scanning) = with(|s| {
        let mut cards = Vec::new();
        for (i, (part, title)) in CARDS.iter().enumerate() {
            let mut c = card(part.key(), title, part.available(), s.checked[i]);
            if part.available() {
                match part {
                    Part::Apps => apps_card(&mut c, s),
                    Part::Saves => saves_card(&mut c, s),
                    Part::Folders => folders_card(&mut c, s),
                    Part::Settings => settings_card(&mut c, s),
                    _ => {}
                }
            }
            c.open = c.can_open && s.open[i];
            cards.push(c);
        }
        let any = chosen_parts(s).into_iter().any(|p| part_ok(s, p));
        (
            cards,
            [
                folder_rows(s),
                apps_rows(s),
                saves_rows(s),
                settings_rows(s),
            ],
            s.backup.is_some() && any,
            s.scanning > 0,
        )
    });
    let [folders, apps, saves, settings] = rows;
    state.set_categories(model(cards));
    state.set_folders(model(folders));
    state.set_apps(model(apps));
    state.set_saves(model(saves));
    state.set_settings(model(settings));
    state.set_can_continue(can_continue);
    state.set_scanning(scanning);
    let total = with(|s| match &s.backup {
        Some(b) => format!("Everything goes to {}", b.root().display()),
        None => String::new(),
    });
    state.set_total(total.into());
}

fn chosen_parts(s: &Before) -> Vec<Part> {
    CARDS
        .iter()
        .enumerate()
        .filter(|(i, (part, _))| part.available() && s.checked[*i])
        .map(|(_, (part, _))| *part)
        .collect()
}

/// Ticked folders that exist (or are still being counted).
fn chosen_folder_specs(s: &Before) -> Vec<FolderSpec> {
    s.folders
        .iter()
        .filter(|f| f.checked && !matches!(s.folder_info.get(&f.key()), Some(None)))
        .map(|f| f.spec.clone())
        .collect()
}

fn make_preview(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    let (gen_, specs, slot) = with(|s| {
        s.preview_gen += 1;
        s.folders_preview = None;
        let specs = (chosen_parts(s).contains(&Part::Folders) && part_ok(s, Part::Folders))
            .then(|| chosen_folder_specs(s))
            .filter(|v| !v.is_empty());
        (s.preview_gen, specs, s.folders_step.clone())
    });
    state.set_preview(model(Vec::new()));
    state.set_stage(1);
    let Some(specs) = specs else {
        show_preview(ui);
        return;
    };
    state.set_preparing(true);
    // Listing every file of every folder can take a moment.
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut step = FoldersBackup::new(BackupDir::new("."), specs);
        let preview = step.preview().map_err(|e| e.to_string());
        put(&slot, step);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let current = with(|s| {
                let current = s.preview_gen == gen_;
                if current {
                    s.folders_preview = Some(preview);
                }
                current
            });
            if current {
                show_preview(&ui);
            }
        });
    });
}

fn show_preview(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    let sections = with(|s| {
        let Some(backup) = s.backup.clone() else {
            return Vec::new();
        };
        let parts = chosen_parts(s);
        let mut out = Vec::new();
        let mut add = |part: Part, title: &str, p: &PreviewResult| {
            if parts.contains(&part)
                && part_ok(s, part)
                && let Some(p) = p
            {
                out.push(section(title, p));
            }
        };
        add(Part::Apps, "Apps", &s.apps_preview);
        add(Part::Saves, "Game saves", &s.saves_preview);
        add(Part::Folders, "Folders", &s.folders_preview);
        add(Part::Settings, "Settings", &s.settings_preview);
        if parts.contains(&Part::Saves)
            && let Some(p) = &s.launchers_preview
        {
            out.push(section("Game folders", p));
        }
        let mut finish = FinishBackup::new(backup, s.profile.clone());
        out.push(section(
            "NewGame+ itself",
            &finish.preview().map_err(|e| e.to_string()),
        ));
        out
    });
    state.set_preview(model(sections));
    state.set_preparing(false);
}

fn run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((steps, log)) = with(|s| {
        let backup = s.backup.clone()?;
        let parts = chosen_parts(s);
        let wanted = |p: Part| parts.contains(&p) && part_ok(s, p);
        let mut steps: Vec<Box<dyn Step>> = Vec::new();
        if wanted(Part::Apps) {
            let mut step = take(&s.apps_step)?;
            step.set_backup(backup.clone());
            steps.push(Box::new(step));
        }
        if wanted(Part::Saves) {
            let mut step = take(&s.saves_step)?;
            step.set_backup(backup.clone());
            steps.push(Box::new(step));
        }
        if parts.contains(&Part::Saves)
            && let Some(mut step) = take(&s.launchers_step)
        {
            step.set_backup(backup.clone());
            steps.push(Box::new(step));
        }
        if wanted(Part::Folders)
            && s.folders_preview.as_ref().is_some_and(|p| p.is_ok())
            && let Some(mut step) = take(&s.folders_step)
        {
            step.set_backup(backup.clone());
            steps.push(Box::new(step));
        }
        if wanted(Part::Settings) {
            let mut step = take(&s.settings_step)?;
            step.set_backup(backup.clone());
            steps.push(Box::new(step));
        }
        steps.push(Box::new(FinishBackup::new(
            backup.clone(),
            s.profile.clone(),
        )));
        let log = JobLog::none();
        if let Err(e) = log.add_file(&backup.new_log_file("backup")) {
            tracing::warn!(%e, "no backup log file");
        }
        if let Ok(dir) = ngplus_core::paths::log_dir() {
            let _ = log.add_file(&dir.join("backup.log"));
        }
        s.scanned = false;
        s.folder_info.clear();
        Some((steps, log))
    }) else {
        return;
    };
    ui.global::<BeforeState>().set_stage(2);
    jobrun::start(ui, "before", steps, log, |ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "backup finished"
        );
        refresh_home(ui);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> Before {
        Before {
            drives: Vec::new(),
            backup: None,
            profile: Profile::built_in_default(),
            checked: [true; 4],
            apps_step: Arc::new(Mutex::new(None)),
            apps_preview: None,
            saves_step: Arc::new(Mutex::new(None)),
            saves_preview: None,
            saves_info: None,
            launchers_step: Arc::new(Mutex::new(None)),
            launchers_preview: None,
            launcher_games: 0,
            settings_step: Arc::new(Mutex::new(None)),
            settings_preview: None,
            settings_names: Vec::new(),
            apps_choices: Vec::new(),
            settings_choices: Vec::new(),
            left_out: LeftOut::default(),
            open: [false; 4],
            folders: Vec::new(),
            folder_info: HashMap::new(),
            folder_message: String::new(),
            folders_step: Arc::new(Mutex::new(None)),
            folders_preview: None,
            preview_gen: 0,
            scanning: 0,
            scanned: false,
        }
    }

    #[test]
    fn folders_that_hold_the_backup_are_refused() {
        let s = state();
        let backup = BackupDir::new(r"E:\NewGamePlus");
        let problem = |p: &str| folder_problem(Path::new(p), Some(&backup), &s);
        assert!(problem(r"E:\").is_some(), "whole drive");
        assert!(
            problem(r"E:\NewGamePlus\folders").is_some(),
            "inside the backup"
        );
        assert!(problem(r"E:\NewGamePlus").is_some(), "the backup itself");
        assert!(problem(r"E:\Projects").is_none());
        assert!(
            problem(r"E:\NewGamePlusOld").is_none(),
            "only a similar name"
        );
    }
}
