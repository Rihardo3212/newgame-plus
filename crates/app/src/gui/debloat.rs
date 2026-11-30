//! "Debloat & Optimize": pick a preset (or tick things one by one), preview,
//! apply; or undo everything.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use ngplus_core::backup_dir::plural;
use ngplus_core::debloat::WinAppx;
use ngplus_core::host::Host;
use ngplus_core::job::{JobLog, Step};
use ngplus_core::optimize::{self, AppStatus, OptimizeChoice, Status, TweakStatus};
use ngplus_core::profile::OptimizeConfig;
use ngplus_core::settings::Settings;
use ngplus_core::tweaks::{Preset, current_build};
use slint::{ComponentHandle, SharedString};

use super::after::{preset_at, preset_index};
use super::jobrun;
use super::util::{model, section};
use crate::{AppWindow, DebloatState, OptGroup, OptRow};

#[derive(Default)]
struct Debloat {
    tweaks: Vec<TweakStatus>,
    apps: Vec<AppStatus>,
    /// Lowercase tweak IDs and package names that are ticked.
    ticked: BTreeSet<String>,
    cfg: OptimizeConfig,
    steps: Arc<Mutex<Vec<Box<dyn Step>>>>,
    scanning: bool,
}

thread_local! {
    static STATE: RefCell<Debloat> = RefCell::new(Debloat::default());
}

fn with<R>(f: impl FnOnce(&mut Debloat) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<DebloatState>();

    let weak = ui.as_weak();
    state.on_set_preset(move |i| {
        if let Some(ui) = weak.upgrade() {
            ui.global::<DebloatState>().set_preset_index(i);
            with(|s| tick_preset(s, preset_at(i)));
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_toggle(move |g, r| {
        if let Some(ui) = weak.upgrade() {
            let Some(id) = row_id(g as usize, r as usize) else {
                return;
            };
            with(|s| {
                if !s.ticked.remove(&id) {
                    s.ticked.insert(id);
                }
            });
            ui.global::<DebloatState>()
                .set_preset_index(preset_index(Preset::Custom));
            render(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_make_preview(move || {
        if let Some(ui) = weak.upgrade() {
            let choice = with(|s| chosen(s));
            prepare(&ui, false, move || choice.steps());
        }
    });

    let weak = ui.as_weak();
    state.on_undo_all(move || {
        if let Some(ui) = weak.upgrade() {
            prepare(&ui, true, optimize::undo_all_steps);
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
            ui.global::<DebloatState>().set_stage(0);
            scan(&ui);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if ui.global::<DebloatState>().get_stage() != 0 {
        return;
    }
    let cfg = Settings::load().load_profile().optimize;
    let preset = optimize::profile_preset(&cfg);
    ui.global::<DebloatState>()
        .set_preset_index(preset_index(preset));
    with(|s| s.cfg = cfg);
    scan(ui);
}

/// Reads this PC (registry, power plans, services, installed apps) on a
/// worker thread. Nothing is changed.
fn scan(ui: &AppWindow) {
    if with(|s| std::mem::replace(&mut s.scanning, true)) {
        return;
    }
    let state = ui.global::<DebloatState>();
    state.set_loading(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let host = Host::real();
        let tweaks = optimize::survey_tweaks(&host, current_build());
        let apps = optimize::survey_apps(&WinAppx).map_err(|e| e.to_string());
        let can_undo = optimize::anything_to_undo();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DebloatState>();
            state.set_loading(false);
            state.set_can_undo(can_undo);
            let preset = preset_at(state.get_preset_index());
            with(|s| {
                s.scanning = false;
                s.tweaks = tweaks;
                s.apps = match apps {
                    Ok(a) => a,
                    Err(e) => {
                        state.set_error(format!("Couldn't list installed apps: {e}").into());
                        Vec::new()
                    }
                };
                tick_preset(s, preset);
            });
            render(&ui);
        });
    });
}

fn tick_preset(s: &mut Debloat, preset: Preset) {
    let choice = OptimizeChoice::from_preset(preset, &s.cfg);
    s.ticked = choice
        .tweaks
        .iter()
        .chain(&choice.apps)
        .map(|id| id.to_lowercase())
        .collect();
}

fn shown_apps(s: &Debloat) -> Vec<&AppStatus> {
    s.apps.iter().filter(|a| a.installed).collect()
}

fn group_tweaks<'a>(s: &'a Debloat, category: &str) -> Vec<&'a TweakStatus> {
    s.tweaks
        .iter()
        .filter(|t| t.tweak.category == category)
        .collect()
}

/// The ID behind a row, in the same order as [`render`] builds them.
fn row_id(group: usize, row: usize) -> Option<String> {
    with(|s| match group {
        0 => shown_apps(s).get(row).map(|a| a.app.id.to_lowercase()),
        1 => group_tweaks(s, "privacy")
            .get(row)
            .map(|t| t.tweak.id.to_lowercase()),
        2 => group_tweaks(s, "performance")
            .get(row)
            .map(|t| t.tweak.id.to_lowercase()),
        _ => None,
    })
}

/// What's ticked and would actually change, in catalog order.
fn chosen(s: &Debloat) -> OptimizeChoice {
    OptimizeChoice {
        tweaks: s
            .tweaks
            .iter()
            .filter(|t| matches!(t.status, Status::Change(_)))
            .filter(|t| s.ticked.contains(&t.tweak.id.to_lowercase()))
            .map(|t| t.tweak.id.clone())
            .collect(),
        apps: s
            .apps
            .iter()
            .filter(|a| a.installed && s.ticked.contains(&a.app.id.to_lowercase()))
            .map(|a| a.app.id.clone())
            .collect(),
    }
}

fn tweak_row(s: &Debloat, t: &TweakStatus) -> OptRow {
    let (detail, enabled) = match &t.status {
        Status::Change(d) => (d.clone(), true),
        Status::AlreadyOn => ("already on".to_string(), false),
        Status::Unavailable(why) => (why.clone(), false),
    };
    OptRow {
        id: t.tweak.id.as_str().into(),
        label: t.tweak.name.as_str().into(),
        detail: super::util::soft_breaks(&detail).into(),
        checked: enabled && s.ticked.contains(&t.tweak.id.to_lowercase()),
        enabled,
        admin: enabled && t.tweak.needs_admin(),
        warn: t.tweak.warning.clone().unwrap_or_default().into(),
    }
}

fn group(title: &str, rows: Vec<OptRow>, note: String) -> OptGroup {
    let ticked = rows.iter().filter(|r| r.checked).count();
    let possible = rows.iter().filter(|r| r.enabled).count();
    OptGroup {
        title: title.into(),
        count: format!("{ticked} of {possible}").into(),
        note: note.into(),
        rows: model(rows),
    }
}

fn render(ui: &AppWindow) {
    let (groups, count) = with(|s| {
        let apps: Vec<OptRow> = shown_apps(s)
            .iter()
            .map(|a| OptRow {
                id: a.app.id.as_str().into(),
                label: a.app.name.as_str().into(),
                detail: SharedString::new(),
                checked: s.ticked.contains(&a.app.id.to_lowercase()),
                enabled: true,
                admin: false,
                warn: if a.app.store_id.is_some() {
                    SharedString::new()
                } else {
                    "Not in the Store any more; undo can't bring it back.".into()
                },
            })
            .collect();
        let missing = s.apps.len() - apps.len();
        let mut note =
            "Store, App Installer, Windows Security and the Xbox parts games need are protected."
                .to_string();
        if apps.is_empty() && !s.apps.is_empty() {
            note = format!(
                "None of the {} apps on the list is installed. {note}",
                s.apps.len()
            );
        } else if missing > 0 {
            note = format!(
                "{} more on the list aren't installed. {note}",
                plural(missing, "app")
            );
        }
        let privacy = group_tweaks(s, "privacy")
            .into_iter()
            .map(|t| tweak_row(s, t))
            .collect();
        let perf = group_tweaks(s, "performance")
            .into_iter()
            .map(|t| tweak_row(s, t))
            .collect();
        let choice = chosen(s);
        (
            vec![
                group("Remove apps", apps, note),
                group(
                    "Privacy & ads",
                    privacy,
                    "On Home and Pro the lowest diagnostic data level is Required; Windows doesn't allow less.".into(),
                ),
                group(
                    "Performance",
                    perf,
                    "The power plan is left alone on laptops, to save battery.".into(),
                ),
            ],
            choice.tweaks.len() + choice.apps.len(),
        )
    });
    let state = ui.global::<DebloatState>();
    state.set_groups(model(groups));
    state.set_change_count(count as i32);
}

/// Builds the steps on a worker thread and shows their previews.
fn prepare(
    ui: &AppWindow,
    undoing: bool,
    build: impl FnOnce() -> ngplus_core::Result<Vec<Box<dyn Step>>> + Send + 'static,
) {
    let slot = with(|s| s.steps.clone());
    let state = ui.global::<DebloatState>();
    state.set_undoing(undoing);
    state.set_stage(1);
    state.set_preparing(true);
    state.set_preview(model(Vec::new()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut sections = Vec::new();
        match build() {
            Ok(mut steps) => {
                for step in steps.iter_mut() {
                    let result = step.preview().map_err(|e| e.to_string());
                    sections.push((step.title(), result));
                }
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = steps;
            }
            Err(e) => sections.push(("Debloat & Optimize".to_string(), Err(e.to_string()))),
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DebloatState>();
            state.set_preview(model(sections.iter().map(|(t, r)| section(t, r)).collect()));
            state.set_preparing(false);
        });
    });
}

fn run(ui: &AppWindow) {
    if jobrun::is_running(ui) {
        return;
    }
    let steps = with(|s| std::mem::take(&mut *s.steps.lock().unwrap_or_else(|e| e.into_inner())));
    if steps.is_empty() {
        return;
    }
    let log = JobLog::none();
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join("optimize.log"));
    }
    ui.global::<DebloatState>().set_stage(2);
    jobrun::start(ui, "debloat", steps, log, |_ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "optimize finished"
        );
    });
}
