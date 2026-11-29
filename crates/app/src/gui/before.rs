//! "Before reset": pick a drive, choose what to save, preview, back up.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use ngplus_core::apps::AppsBackup;
use ngplus_core::backup_dir::{BackupDir, ago, check_location};
use ngplus_core::job::{JobLog, Preview, Step};
use ngplus_core::plan::{FinishBackup, Part};
use ngplus_core::profile::Profile;
use ngplus_core::settings::Settings;
use ngplus_core::system::Drive;
use slint::{ComponentHandle, SharedString};

use super::util::{card, chips, model, section, strings};
use super::{jobrun, refresh_home};
use crate::{AppWindow, BeforeState, DriveRow, Screen};

const CARDS: [(Part, &str); 4] = [
    (Part::Apps, "Apps"),
    (Part::Saves, "Game saves"),
    (Part::Folders, "Folders"),
    (Part::Settings, "Settings"),
];

struct Before {
    drives: Vec<Drive>,
    backup: Option<BackupDir>,
    profile: Profile,
    checked: [bool; 4],
    apps_step: Arc<Mutex<Option<AppsBackup>>>,
    apps_preview: Option<Result<Preview, String>>,
    scanning: bool,
    scanned: bool,
}

thread_local! {
    static STATE: RefCell<Before> = RefCell::new(Before {
        drives: Vec::new(),
        backup: None,
        profile: Profile::built_in_default(),
        checked: [true; 4],
        apps_step: Arc::new(Mutex::new(None)),
        apps_preview: None,
        scanning: false,
        scanned: false,
    });
}

fn with<R>(f: impl FnOnce(&mut Before) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    render(ui);

    let weak = ui.as_weak();
    state.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            refresh_drives(&ui);
            with(|s| s.scanned = false);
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

    state.on_add_folder(|| {});
    state.on_toggle_folder(|_| {});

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
            ui.global::<BeforeState>().set_stage(0);
            ui.set_current_screen(Screen::Home);
        }
    });
}

/// Called when the screen is opened.
pub fn on_enter(ui: &AppWindow) {
    if ui.global::<BeforeState>().get_stage() != 0 {
        return;
    }
    with(|s| s.profile = Settings::load().load_profile());
    refresh_drives(ui);
    scan(ui);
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
                .and_then(|p| ngplus_core::paths::drive_of(std::path::Path::new(&p)));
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

/// Scans what can be backed up (in the background).
fn scan(ui: &AppWindow) {
    let (already, skip, slot) = with(|s| {
        let already = s.scanning || s.scanned;
        if !already {
            s.scanning = true;
            s.apps_preview = None;
        }
        (already, s.profile.apps.skip.clone(), s.apps_step.clone())
    });
    if already {
        return;
    }
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // The backup folder is set when the user starts; any path works for scanning.
        let mut step = AppsBackup::new(BackupDir::new("."), skip);
        let preview = step.preview().map_err(|e| e.to_string());
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(step);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            with(|s| {
                s.apps_preview = Some(preview);
                s.scanning = false;
                s.scanned = true;
            });
            render(&ui);
        });
    });
}

fn render(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    let (cards, can_continue, scanning) = with(|s| {
        let mut cards = Vec::new();
        for (i, (part, title)) in CARDS.iter().enumerate() {
            let mut c = card(part.key(), title, part.available(), s.checked[i]);
            if *part == Part::Apps && part.available() {
                match &s.apps_preview {
                    None => c.busy = true,
                    Some(Ok(p)) => {
                        let names: Vec<String> = p
                            .items
                            .iter()
                            .filter(|i| i.kind == ngplus_core::job::ItemKind::Add)
                            .map(|i| i.label.clone())
                            .collect();
                        let manual = p.items.len() - names.len();
                        c.count = format!("{} found", names.len() + manual).into();
                        let (chips, more) = chips(&names, 4);
                        c.chips = chips;
                        c.more = more;
                        c.note = format!("{} via winget · ", names.len()).into();
                        c.warn = if manual > 0 {
                            format!("{manual} need a manual install").into()
                        } else {
                            "".into()
                        };
                        if manual == 0 {
                            c.note = format!("{} via winget", names.len()).into();
                        }
                    }
                    Some(Err(e)) => c.error = e.as_str().into(),
                }
            }
            cards.push(c);
        }
        let any = CARDS.iter().enumerate().any(|(i, (part, _))| {
            part.available()
                && s.checked[i]
                && !(*part == Part::Apps && matches!(s.apps_preview, Some(Err(_))))
        });
        (cards, s.backup.is_some() && any, s.scanning)
    });
    state.set_categories(model(cards));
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

fn make_preview(ui: &AppWindow) {
    let state = ui.global::<BeforeState>();
    let sections = with(|s| {
        let Some(backup) = s.backup.clone() else {
            return Vec::new();
        };
        let parts = chosen_parts(s);
        let mut out = Vec::new();
        if parts.contains(&Part::Apps)
            && let Some(p) = &s.apps_preview
        {
            out.push(section("Apps", p));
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
    state.set_stage(1);
}

fn run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let Some((steps, log)) = with(|s| {
        let backup = s.backup.clone()?;
        let parts = chosen_parts(s);
        let mut steps: Vec<Box<dyn Step>> = Vec::new();
        if parts.contains(&Part::Apps) {
            let mut step = s
                .apps_step
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take()?;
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
