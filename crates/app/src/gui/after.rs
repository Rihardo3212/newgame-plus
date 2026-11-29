//! "After reset": find the backup, choose what to restore, preview, restore.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use ngplus_core::apps::SavedApps;
use ngplus_core::backup_dir::{BackupDir, FoundBackup, Manifest, ago, find_backups, plural};
use ngplus_core::job::{JobLog, Step};
use ngplus_core::paths::format_bytes;
use ngplus_core::plan::{self, Part, RestoreOptions};
use ngplus_core::profile::Profile;
use ngplus_core::saves::SavesRestore;
use ngplus_core::settings::Settings;
use slint::{ComponentHandle, SharedString};

use super::util::{card, model, section, strings};
use super::{jobrun, refresh_home};
use crate::{AfterState, AppWindow, BackupRow, CheckRow, Screen};

const CARDS: [(Part, &str); 7] = [
    (Part::RestorePoint, "Create a restore point"),
    (Part::Apps, "Reinstall apps"),
    (Part::Saves, "Restore game saves"),
    (Part::Folders, "Restore folders"),
    (Part::Settings, "Apply settings"),
    (Part::Debloat, "Debloat & optimize"),
    (Part::Snapshot, "Take a health snapshot"),
];

struct After {
    backups: Vec<FoundBackup>,
    selected: Option<usize>,
    saved: Option<Result<SavedApps, String>>,
    app_checked: Vec<bool>,
    checked: [bool; 7],
    profile: Profile,
    steps: Arc<Mutex<Vec<Box<dyn Step>>>>,
    searching: bool,
}

thread_local! {
    static STATE: RefCell<After> = RefCell::new(After {
        backups: Vec::new(),
        selected: None,
        saved: None,
        app_checked: Vec::new(),
        checked: [true; 7],
        profile: Profile::built_in_default(),
        steps: Arc::new(Mutex::new(Vec::new())),
        searching: false,
    });
}

fn with<R>(f: impl FnOnce(&mut After) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<AfterState>();
    state.set_presets(strings(["Light", "Recommended", "Custom"]));

    let weak = ui.as_weak();
    state.on_search(move || {
        if let Some(ui) = weak.upgrade() {
            search(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_browse(move || {
        if let Some(ui) = weak.upgrade() {
            browse(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_pick(move |i| {
        if let Some(ui) = weak.upgrade() {
            pick(&ui, i as usize);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_category(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.checked.get_mut(i as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle_app(move |i| {
        if let Some(ui) = weak.upgrade() {
            with(|s| {
                if let Some(c) = s.app_checked.get_mut(i as usize) {
                    *c = !*c;
                }
            });
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_set_all_apps(move |on| {
        if let Some(ui) = weak.upgrade() {
            with(|s| s.app_checked.iter_mut().for_each(|c| *c = on));
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_set_preset(move |i| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<AfterState>().set_preset_index(i);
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
            ui.global::<AfterState>().set_stage(0);
            ui.set_current_screen(Screen::Home);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if ui.global::<AfterState>().get_stage() != 0 {
        return;
    }
    with(|s| s.profile = Settings::load().load_profile());
    search(ui);
}

fn backup_row(found: &FoundBackup) -> BackupRow {
    let m: &Manifest = &found.manifest;
    BackupRow {
        path: found.dir.root().display().to_string().into(),
        summary: format!(
            "{} · {}",
            m.contents_summary(),
            ngplus_core::paths::format_bytes(m.total_bytes())
        )
        .into(),
        when: m
            .updated_at()
            .map(|w| format!("Backed up {}", ago(w)))
            .unwrap_or_default()
            .into(),
        pc: format!("from {}", m.pc_name).into(),
    }
}

fn search(ui: &AppWindow) {
    if with(|s| std::mem::replace(&mut s.searching, true)) {
        return;
    }
    let state = ui.global::<AfterState>();
    state.set_searching(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let found = find_backups();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<AfterState>();
            state.set_searching(false);
            let keep = with(|s| {
                s.searching = false;
                // Keep a folder the user browsed to, even if it's not at a drive root.
                let mut list = found;
                for old in &s.backups {
                    if !list.iter().any(|f| f.dir == old.dir) {
                        list.push(old.clone());
                    }
                }
                s.backups = list;
                s.backups.iter().map(backup_row).collect::<Vec<_>>()
            });
            state.set_backups(model(keep));
            let count = with(|s| s.backups.len());
            if count > 0 && state.get_backup_index() < 0 {
                pick(&ui, 0);
            }
        });
    });
}

fn browse(ui: &AppWindow) {
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose your NewGamePlus backup folder")
            .pick_folder()
        else {
            return;
        };
        let candidates = [folder.clone(), folder.join(ngplus_core::backup_dir::FOLDER)];
        let found = candidates.into_iter().find_map(|root| {
            let dir = BackupDir::new(root);
            dir.read_manifest()
                .ok()
                .map(|manifest| FoundBackup { dir, manifest })
        });
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<AfterState>();
            match found {
                Some(f) => {
                    let index = with(|s| {
                        if let Some(i) = s.backups.iter().position(|b| b.dir == f.dir) {
                            i
                        } else {
                            s.backups.push(f);
                            s.backups.len() - 1
                        }
                    });
                    let rows = with(|s| s.backups.iter().map(backup_row).collect::<Vec<_>>());
                    state.set_backups(model(rows));
                    state.set_error(SharedString::new());
                    pick(&ui, index);
                }
                None => state.set_error(
                    format!(
                        "{} is not a NewGame+ backup (there's no manifest.toml in it).",
                        folder.display()
                    )
                    .into(),
                ),
            }
        });
    });
}

fn pick(ui: &AppWindow, index: usize) {
    let Some(found) = with(|s| s.backups.get(index).cloned()) else {
        return;
    };
    let state = ui.global::<AfterState>();
    state.set_backup_index(index as i32);
    let when = found
        .manifest
        .updated_at()
        .map(|w| format!(" · backed up {}", ago(w)))
        .unwrap_or_default();
    state.set_source(format!("From {}{when}", found.dir.root().display()).into());
    let saved = ngplus_core::apps::read_saved(&found.dir).map_err(|e| e.to_string());
    with(|s| {
        s.app_checked = match &saved {
            Ok(apps) => {
                let skip: Vec<String> = s
                    .profile
                    .apps
                    .skip
                    .iter()
                    .map(|x| x.to_lowercase())
                    .collect();
                apps.apps
                    .iter()
                    .map(|a| !skip.contains(&a.id.to_lowercase()))
                    .collect()
            }
            Err(_) => Vec::new(),
        };
        s.saved = Some(saved);
        s.selected = Some(index);
    });
    render(ui);
}

fn render(ui: &AppWindow) {
    let state = ui.global::<AfterState>();
    let (cards, apps) = with(|s| {
        let mut cards = Vec::new();
        for (i, (part, title)) in CARDS.iter().enumerate() {
            let mut c = card(part.key(), title, part.available(), s.checked[i]);
            c.note = SharedString::new();
            if *part == Part::Apps {
                match &s.saved {
                    Some(Ok(saved)) => {
                        let chosen = s.app_checked.iter().filter(|c| **c).count();
                        c.count = format!("{chosen} of {}", saved.apps.len()).into();
                        let extra = s.profile.apps.extra.len();
                        c.note = if extra > 0 {
                            format!("Plus {extra} from your profile. Untick apps on the right to skip them.")
                        } else {
                            "Untick apps on the right to skip them.".to_string()
                        }
                        .into();
                        if !saved.manual.is_empty() {
                            c.warn = format!(
                                "{} can't be installed automatically; you'll get a list.",
                                saved.manual.len()
                            )
                            .into();
                        }
                    }
                    Some(Err(_)) => {
                        c.error = "This backup has no app list.".into();
                        c.checked = false;
                    }
                    None => {}
                }
            }
            if *part == Part::Saves
                && let Some(found) = s.selected.and_then(|i| s.backups.get(i))
            {
                if SavesRestore::has_saves(&found.dir) {
                    let games = found.manifest.games.unwrap_or(0);
                    c.count = plural(games, "game").into();
                    c.note = format!(
                        "{} · put back where each game expects them, by Ludusavi",
                        format_bytes(found.manifest.saves_bytes.unwrap_or(0))
                    )
                    .into();
                } else {
                    c.error = "This backup has no game saves.".into();
                    c.checked = false;
                }
            }
            cards.push(c);
        }
        let apps: Vec<CheckRow> = match &s.saved {
            Some(Ok(saved)) => saved
                .apps
                .iter()
                .zip(&s.app_checked)
                .map(|(a, checked)| CheckRow {
                    id: a.id.as_str().into(),
                    label: a.name.as_str().into(),
                    detail: a.id.as_str().into(),
                    checked: *checked,
                    enabled: true,
                })
                .collect(),
            _ => Vec::new(),
        };
        (cards, apps)
    });
    state.set_categories(model(cards));
    state.set_apps(model(apps));
}

fn options(s: &After) -> Option<RestoreOptions> {
    let found = s.backups.get(s.selected?)?;
    let parts: Vec<Part> = CARDS
        .iter()
        .enumerate()
        .filter(|(i, (part, _))| part.available() && s.checked[*i])
        .map(|(_, (part, _))| *part)
        .filter(|p| *p != Part::Apps || matches!(s.saved, Some(Ok(_))))
        .filter(|p| *p != Part::Saves || SavesRestore::has_saves(&found.dir))
        .collect();
    let skip_apps = match &s.saved {
        Some(Ok(saved)) => saved
            .apps
            .iter()
            .zip(&s.app_checked)
            .filter(|(_, c)| !**c)
            .map(|(a, _)| a.id.clone())
            .collect(),
        _ => Vec::new(),
    };
    Some(RestoreOptions {
        backup: found.dir.clone(),
        profile: s.profile.clone(),
        parts,
        skip_apps,
    })
}

fn make_preview(ui: &AppWindow) {
    let Some((opts, slot)) = with(|s| options(s).map(|o| (o, s.steps.clone()))) else {
        return;
    };
    let state = ui.global::<AfterState>();
    state.set_stage(2);
    state.set_preparing(true);
    state.set_preview(model(Vec::new()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut sections = Vec::new();
        match plan::restore_steps(&opts) {
            Ok(mut steps) => {
                for step in steps.iter_mut() {
                    let result = step.preview().map_err(|e| e.to_string());
                    sections.push((step.title(), result));
                }
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = steps;
            }
            Err(e) => sections.push(("Restore".to_string(), Err(e.to_string()))),
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<AfterState>();
            state.set_preview(model(sections.iter().map(|(t, r)| section(t, r)).collect()));
            state.set_preparing(false);
        });
    });
}

fn run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((steps, backup)) = with(|s| {
        let steps = std::mem::take(&mut *s.steps.lock().unwrap_or_else(|e| e.into_inner()));
        let backup = s.backups.get(s.selected?)?.dir.clone();
        Some((steps, backup))
    }) else {
        return;
    };
    if steps.is_empty() {
        return;
    }
    let log = JobLog::none();
    if let Err(e) = log.add_file(&backup.new_log_file("restore")) {
        tracing::warn!(%e, "no restore log file in backup");
    }
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join("restore.log"));
    }
    ui.global::<AfterState>().set_stage(3);
    jobrun::start(ui, "after", steps, log, |ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "restore finished"
        );
        refresh_home(ui);
    });
}
