//! "PC Health": what's new since the last snapshot, one-click fixes that
//! can be undone, cleanup and the history of changes.

use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

use ngplus_core::backup_dir::{ago, plural};
use ngplus_core::health::{
    self, CleanupSize, CleanupStep, CleanupTarget, Fix, HealthFixStep, HealthReport,
    HealthUndoStep, SnapshotStep,
};
use ngplus_core::job::{JobLog, Step};
use ngplus_core::paths::format_bytes;
use ngplus_core::schedule;
use slint::{ComponentHandle, SharedString};

use super::jobrun;
use super::util::{model, section};
use crate::{AppState, AppWindow, CleanRow, HealthGroup, HealthRow, HealthState, HistoryRow};

/// What a row's button does.
#[derive(Clone)]
enum RowAction {
    Fix(Fix),
    Open(String),
    None,
}

#[derive(Default)]
struct Health {
    report: Option<HealthReport>,
    actions: Vec<Vec<RowAction>>,
    cleanup: Vec<(CleanupTarget, CleanupSize, bool)>,
    steps: Arc<Mutex<Vec<Box<dyn Step>>>>,
    scanning: bool,
}

thread_local! {
    static STATE: RefCell<Health> = RefCell::new(Health::default());
    /// Issues found by the last scan, for the Home card.
    static LAST_ISSUES: Cell<Option<(usize, bool)>> = const { Cell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Health) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

type Build = Box<dyn FnOnce() -> ngplus_core::Result<Vec<Box<dyn Step>>> + Send>;

pub fn init(ui: &AppWindow) {
    let state = ui.global::<HealthState>();

    let weak = ui.as_weak();
    state.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            scan(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_snapshot(move || {
        if let Some(ui) = weak.upgrade() {
            prepare(
                &ui,
                "Take a new snapshot",
                "From now on, PC Health compares with this. Older snapshots are kept.",
                "Snapshot saved",
                Box::new(|| Ok(vec![Box::new(SnapshotStep) as Box<dyn Step>])),
            );
        }
    });

    let weak = ui.as_weak();
    state.on_act(move |g, r| {
        let Some(ui) = weak.upgrade() else { return };
        let action = with(|s| {
            s.actions
                .get(g as usize)
                .and_then(|rows| rows.get(r as usize))
                .cloned()
        });
        match action {
            Some(RowAction::Fix(fix)) => prepare(
                &ui,
                "Check what will change",
                "Nothing has changed yet. You can undo this later from the history.",
                "Done",
                Box::new(move || {
                    Ok(vec![
                        Box::new(HealthFixStep::new(vec![fix])?) as Box<dyn Step>
                    ])
                }),
            ),
            Some(RowAction::Open(target)) => super::open_url(&target),
            _ => {}
        }
    });

    let weak = ui.as_weak();
    state.on_remove_again(move || {
        let Some(ui) = weak.upgrade() else { return };
        let ids: Vec<String> = with(|s| {
            s.report
                .as_ref()
                .map(|r| r.apps_back.iter().map(|a| a.id.clone()).collect())
                .unwrap_or_default()
        });
        prepare(
            &ui,
            "Remove these apps again",
            "Nothing has changed yet.",
            "Apps removed",
            Box::new(move || {
                Ok(vec![
                    Box::new(ngplus_core::debloat::RemoveApps::new(ids)?) as Box<dyn Step>
                ])
            }),
        );
    });

    let weak = ui.as_weak();
    state.on_reapply(move || {
        let Some(ui) = weak.upgrade() else { return };
        let ids: Vec<String> = with(|s| {
            s.report
                .as_ref()
                .map(|r| r.tweaks_reset.iter().map(|(id, _)| id.clone()).collect())
                .unwrap_or_default()
        });
        prepare(
            &ui,
            "Turn these optimizations on again",
            "Nothing has changed yet.",
            "Optimizations back on",
            Box::new(move || {
                Ok(vec![Box::new(
                    ngplus_core::tweaks::SettingsRestore::new(ids)?
                        .titled("Re-apply optimizations"),
                ) as Box<dyn Step>])
            }),
        );
    });

    let weak = ui.as_weak();
    state.on_toggle_clean(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        with(|s| {
            if let Some(row) = s.cleanup.get_mut(i as usize) {
                row.2 = !row.2;
            }
        });
        render_cleanup(&ui);
    });

    let weak = ui.as_weak();
    state.on_clean(move || {
        let Some(ui) = weak.upgrade() else { return };
        let ids: Vec<String> = with(|s| {
            s.cleanup
                .iter()
                .filter(|(_, size, on)| *on && size.files > 0)
                .map(|(t, _, _)| t.id.clone())
                .collect()
        });
        prepare(
            &ui,
            "Clean up",
            "Only files are deleted, never the folders. Files in use are skipped.",
            "Cleaned up",
            Box::new(move || Ok(vec![Box::new(CleanupStep::new(&ids)) as Box<dyn Step>])),
        );
    });

    let weak = ui.as_weak();
    state.on_undo(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let id = with(|s| {
            s.report
                .as_ref()
                .and_then(|r| r.changes.iter().rev().nth(i as usize))
                .map(|c| c.id.clone())
        });
        if let Some(id) = id {
            prepare(
                &ui,
                "Undo this change",
                "It goes back to how it was before PC Health changed it.",
                "Undone",
                Box::new(move || {
                    Ok(vec![
                        Box::new(HealthUndoStep::new(Some(vec![id]))?) as Box<dyn Step>
                    ])
                }),
            );
        }
    });

    let weak = ui.as_weak();
    state.on_undo_all(move || {
        if let Some(ui) = weak.upgrade() {
            prepare(
                &ui,
                "Undo every PC Health change",
                "Everything goes back to how it was before PC Health changed it.",
                "Undone",
                Box::new(|| Ok(vec![Box::new(HealthUndoStep::new(None)?) as Box<dyn Step>])),
            );
        }
    });

    let weak = ui.as_weak();
    state.on_run(move || {
        if let Some(ui) = weak.upgrade() {
            run(&ui);
        }
    });

    let weak = ui.as_weak();
    state.on_weekly(move |on| {
        let Some(ui) = weak.upgrade() else { return };
        if on {
            let exe = match std::env::current_exe() {
                Ok(exe) => exe,
                Err(e) => {
                    ui.global::<HealthState>()
                        .set_error(format!("Couldn't find ngplus.exe: {e}").into());
                    return;
                }
            };
            prepare(
                &ui,
                "Turn on the weekly check",
                "Nothing has changed yet. You can turn it off here any time.",
                "Weekly check is on",
                Box::new(move || {
                    Ok(vec![
                        Box::new(schedule::ScheduleCheckStep::new(exe)) as Box<dyn Step>
                    ])
                }),
            );
        } else {
            prepare(
                &ui,
                "Turn off the weekly check",
                "Nothing has changed yet.",
                "Weekly check is off",
                Box::new(|| {
                    Ok(vec![
                        Box::new(schedule::UnscheduleCheckStep::new()) as Box<dyn Step>
                    ])
                }),
            );
        }
    });

    let weak = ui.as_weak();
    state.on_finished(move || {
        if let Some(ui) = weak.upgrade() {
            ui.global::<HealthState>().set_stage(0);
            scan(&ui);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if ui.global::<HealthState>().get_stage() == 0 {
        scan(ui);
    }
}

/// Reads this PC on a worker thread. Nothing is changed.
fn scan(ui: &AppWindow) {
    if with(|s| std::mem::replace(&mut s.scanning, true)) {
        return;
    }
    let state = ui.global::<HealthState>();
    state.set_loading(true);
    state.set_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let report = health::report().map_err(|e| e.to_string());
        let weekly = weekly_status();
        let cleanup: Vec<(CleanupTarget, CleanupSize, bool)> = health::data()
            .cleanup
            .iter()
            .map(|t| {
                let size = health::measure(t);
                let on = size.files > 0;
                (t.clone(), size, on)
            })
            .collect();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<HealthState>();
            state.set_loading(false);
            state.set_weekly_on(weekly.0);
            state.set_weekly_status(weekly.1.into());
            with(|s| {
                s.scanning = false;
                s.cleanup = cleanup;
                match report {
                    Ok(r) => s.report = Some(r),
                    Err(e) => {
                        s.report = None;
                        state.set_error(format!("Couldn't scan this PC: {e}").into());
                    }
                }
            });
            render(&ui);
        });
    });
}

/// (on, text) for the Weekly check card. Runs schtasks: worker thread only.
fn weekly_status() -> (bool, String) {
    if !schedule::is_enabled() {
        return (
            false,
            "Off. Turn it on and NewGame+ checks every Sunday, opening only when something new shows up."
                .into(),
        );
    }
    let last = schedule::LastCheck::default_path()
        .ok()
        .map(|p| schedule::LastCheck::load(&p))
        .and_then(|l| l.checked().map(|when| (when, l.issues)));
    let text = match last {
        Some((when, 0)) => format!("On · checked {}, nothing new", ago(when)),
        Some((when, n)) => format!("On · checked {}, {}", ago(when), plural(n, "finding")),
        None => "On · every Sunday at 12:00 (or at the next sign-in)".into(),
    };
    (true, text)
}

fn row(label: &str, detail: String, action: &str) -> HealthRow {
    HealthRow {
        label: label.into(),
        detail: detail.into(),
        action: action.into(),
    }
}

fn group(title: &str, rows: Vec<(HealthRow, RowAction)>) -> (HealthGroup, Vec<RowAction>) {
    let count = rows.len().to_string();
    let (rows, actions): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
    (
        HealthGroup {
            title: title.into(),
            count: count.into(),
            rows: model(rows),
        },
        actions,
    )
}

/// The cards for what's new, and what each button does.
fn groups(r: &HealthReport) -> Vec<(HealthGroup, Vec<RowAction>)> {
    let d = &r.drift;
    let mut out = Vec::new();
    if !d.startup.is_empty() {
        let rows = d
            .startup
            .iter()
            .map(|s| {
                if s.can_disable() {
                    (
                        row(
                            &s.name,
                            format!("{} · starts with Windows", s.location),
                            "Disable",
                        ),
                        RowAction::Fix(Fix::DisableStartup {
                            location: s.location.clone(),
                            name: s.name.clone(),
                        }),
                    )
                } else {
                    let folder = std::path::Path::new(&s.command)
                        .parent()
                        .map(|p| p.display().to_string())
                        .unwrap_or_default();
                    (
                        row(
                            &s.name,
                            format!("{} · remove the shortcut to turn it off", s.location),
                            "Open folder",
                        ),
                        RowAction::Open(folder),
                    )
                }
            })
            .collect();
        out.push(group("New startup apps", rows));
    }
    if !d.services.is_empty() {
        let rows = d
            .services
            .iter()
            .map(|s| {
                let running = if s.running { "running" } else { "stopped" };
                if health::data().is_protected_service(&s.name) {
                    (
                        row(
                            &s.display,
                            format!("Automatic · {running} · part of Windows, left alone"),
                            "",
                        ),
                        RowAction::None,
                    )
                } else {
                    (
                        row(
                            &s.display,
                            format!("Automatic · {running}"),
                            "Set to Manual",
                        ),
                        RowAction::Fix(Fix::ServiceManual {
                            name: s.name.clone(),
                        }),
                    )
                }
            })
            .collect();
        out.push(group("New background services", rows));
    }
    if !d.tasks.is_empty() {
        let rows = d
            .tasks
            .iter()
            .map(|t| {
                (
                    row(t.name(), format!("Scheduled task · {}", t.path), "Disable"),
                    RowAction::Fix(Fix::DisableTask {
                        path: t.path.clone(),
                    }),
                )
            })
            .collect();
        out.push(group("New scheduled tasks", rows));
    }
    if !d.programs.is_empty() {
        let rows = d
            .programs
            .iter()
            .map(|p| {
                let detail = [p.publisher.as_str(), p.version.as_str()]
                    .iter()
                    .filter(|x| !x.is_empty())
                    .copied()
                    .collect::<Vec<_>>()
                    .join(" · ");
                (
                    row(&p.name, detail, "Open uninstaller"),
                    RowAction::Open("ms-settings:appsfeatures".into()),
                )
            })
            .collect();
        out.push(group("New programs", rows));
    }
    out
}

fn gb(bytes: u64) -> String {
    format!("{:.0} GB", bytes as f64 / 1e9)
}

fn render(ui: &AppWindow) {
    let state = ui.global::<HealthState>();
    let report = with(|s| s.report.clone());
    let Some(r) = report else {
        state.set_groups(model(Vec::new()));
        state.set_nothing_new(false);
        render_cleanup(ui);
        return;
    };
    let taken = r
        .baseline_taken
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok());
    state.set_has_baseline(r.has_baseline());
    let issues = r.issue_count();
    LAST_ISSUES.set(Some((issues, r.now.low_disk())));
    let (title, subtitle) = match taken {
        None => (
            "Take your first snapshot".to_string(),
            "PC Health compares your PC today with a snapshot of how it was.".to_string(),
        ),
        Some(when) => (
            match issues {
                0 => "All clear".to_string(),
                1 => "1 new thing since your snapshot".to_string(),
                n => format!("{n} new things since your snapshot"),
            },
            format!(
                "Compared with the snapshot from {}, {}",
                when.format("%Y-%m-%d"),
                ago(when)
            ),
        ),
    };
    state.set_title(title.into());
    state.set_subtitle(subtitle.into());

    let (cards, actions): (Vec<_>, Vec<_>) = groups(&r).into_iter().unzip();
    state.set_nothing_new(r.has_baseline() && issues == 0);
    state.set_groups(model(cards));
    with(|s| s.actions = actions);

    let names = |list: Vec<&str>| list.join(", ");
    if r.apps_back.is_empty() {
        state.set_apps_back(SharedString::new());
    } else {
        let n = r.apps_back.len();
        state.set_apps_back(
            format!("Windows Update brought back {}", plural(n, "removed app")).into(),
        );
        state.set_apps_back_detail(
            format!(
                "{} {} reinstalled",
                names(r.apps_back.iter().map(|a| a.name.as_str()).collect()),
                if n == 1 { "was" } else { "were" }
            )
            .into(),
        );
    }
    if r.tweaks_reset.is_empty() {
        state.set_tweaks_reset(SharedString::new());
    } else {
        state.set_tweaks_reset(
            format!(
                "{} turned off again",
                plural(r.tweaks_reset.len(), "optimization")
            )
            .into(),
        );
        state.set_tweaks_reset_detail(
            format!(
                "Usually a Windows update. {}",
                names(r.tweaks_reset.iter().map(|(_, n)| n.as_str()).collect())
            )
            .into(),
        );
    }

    let total = r.now.disk_total.max(1);
    state.set_disk_free(gb(r.now.disk_free).into());
    state.set_disk_total(format!("free of {}", gb(r.now.disk_total)).into());
    state.set_disk_used(1.0 - r.now.disk_free as f32 / total as f32);
    state.set_low_disk(r.now.low_disk());

    state.set_history(model(
        r.changes
            .iter()
            .rev()
            .map(|c| HistoryRow {
                what: c.what.as_str().into(),
                when: chrono::DateTime::parse_from_rfc3339(&c.when)
                    .map(ago)
                    .unwrap_or_default()
                    .into(),
            })
            .collect(),
    ));
    render_cleanup(ui);
    super::refresh_home(ui);
}

fn render_cleanup(ui: &AppWindow) {
    let (rows, total) = with(|s| {
        let rows: Vec<CleanRow> = s
            .cleanup
            .iter()
            .map(|(t, size, on)| CleanRow {
                label: t.name.as_str().into(),
                size: format_bytes(size.bytes).into(),
                checked: *on && size.files > 0,
                enabled: size.files > 0,
            })
            .collect();
        let total: u64 = s
            .cleanup
            .iter()
            .filter(|(_, size, on)| *on && size.files > 0)
            .map(|(_, size, _)| size.bytes)
            .sum();
        (rows, total)
    });
    let state = ui.global::<HealthState>();
    state.set_cleanup(model(rows));
    state.set_clean_enabled(total > 0);
    state.set_clean_label(if total > 0 {
        format!("Free {}", format_bytes(total)).into()
    } else {
        "Nothing to clean".into()
    });
}

/// Builds the steps on a worker thread and shows their previews.
fn prepare(ui: &AppWindow, title: &str, subtitle: &str, done: &str, build: Build) {
    let slot = with(|s| s.steps.clone());
    let state = ui.global::<HealthState>();
    state.set_action_title(title.into());
    state.set_action_subtitle(subtitle.into());
    state.set_done_title(done.into());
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
            Err(e) => sections.push(("PC Health".to_string(), Err(e.to_string()))),
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<HealthState>();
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
        let _ = log.add_file(&dir.join("health.log"));
    }
    ui.global::<HealthState>().set_stage(2);
    jobrun::start(ui, "health", steps, log, |_ui, outcome| {
        tracing::info!(
            ok = outcome.all_ok(),
            cancelled = outcome.cancelled,
            "PC Health job finished"
        );
    });
}

/// The Home cards: (fresh install, PC Health, warn).
pub fn home_status() -> (String, String, bool) {
    let dir = health::snapshots_dir().ok();
    let first = dir.as_deref().and_then(health::oldest);
    let fresh = match first.as_ref().and_then(|s| s.taken_at()) {
        Some(when) => format!("Snapshot {}", ago(when)),
        None => "Not tracked yet".into(),
    };
    let (text, warn) = match (first.is_some(), LAST_ISSUES.get()) {
        (false, _) => ("No snapshot yet".to_string(), false),
        (true, None) => ("Open to check".to_string(), false),
        (true, Some((0, true))) => ("Disk space is low".to_string(), true),
        (true, Some((0, false))) => ("All clear".to_string(), false),
        (true, Some((n, _))) => (
            if n == 1 {
                "1 new thing".to_string()
            } else {
                format!("{n} new things")
            },
            true,
        ),
    };
    (fresh, text, warn)
}

/// Fills the Home cards.
pub fn fill_home(ui: &AppWindow) {
    let (fresh, text, warn) = home_status();
    let app = ui.global::<AppState>();
    app.set_fresh_install(fresh.into());
    app.set_health(text.into());
    app.set_health_warn(warn);
}
