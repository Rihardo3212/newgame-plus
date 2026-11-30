//! "Drivers": shows the detected hardware, opens driver download pages and
//! installs the maker's driver app (preview first).

use std::cell::{Cell, RefCell};

use ngplus_core::apps::SavedApp;
use ngplus_core::drivers::{self, DriverApps, Suggestion};
use ngplus_core::hardware::Hardware;
use ngplus_core::job::{ItemKind, JobLog, Step, StepContext};
use slint::{ComponentHandle, SharedString};

use super::util::{model, strings};
use crate::{AppWindow, DriverRow, DriversState, HwRow};

thread_local! {
    static LOADED: Cell<bool> = const { Cell::new(false) };
    static APPS: RefCell<Vec<SavedApp>> = const { RefCell::new(Vec::new()) };
}

/// The step waiting for "Install" after its preview (any thread).
static PENDING: std::sync::Mutex<Option<DriverApps>> = std::sync::Mutex::new(None);

pub fn init(ui: &AppWindow) {
    let state = ui.global::<DriversState>();
    state.on_open(|url| super::open_url(&url));
    let weak = ui.as_weak();
    state.on_refresh(move || {
        if let Some(ui) = weak.upgrade() {
            detect(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_install(move |id| {
        if let Some(ui) = weak.upgrade() {
            install_preview(&ui, &id);
        }
    });
    let weak = ui.as_weak();
    state.on_confirm_install(move || {
        if let Some(ui) = weak.upgrade() {
            install_run(&ui);
        }
    });
    let weak = ui.as_weak();
    state.on_cancel_install(move || {
        *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(ui) = weak.upgrade() {
            ui.global::<DriversState>().set_install_stage(0);
        }
    });
}

pub fn on_enter(ui: &AppWindow) {
    if !LOADED.get() {
        detect(ui);
    }
}

fn detect(ui: &AppWindow) {
    let state = ui.global::<DriversState>();
    if state.get_loading() {
        return;
    }
    state.set_loading(true);
    state.set_slow(false);
    state.set_error(SharedString::new());
    let slow = ui.as_weak();
    slint::Timer::single_shot(std::time::Duration::from_secs(15), move || {
        if let Some(ui) = slow.upgrade() {
            let state = ui.global::<DriversState>();
            if state.get_loading() {
                state.set_slow(true);
            }
        }
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = ngplus_core::hardware::detect().map_err(|e| e.to_string());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DriversState>();
            state.set_loading(false);
            let hw = match result {
                Ok(hw) => hw,
                Err(e) => {
                    state.set_error(format!("Couldn't read the hardware: {e}").into());
                    Hardware::default()
                }
            };
            LOADED.set(true);
            let list = drivers::suggest(&hw);
            APPS.with_borrow_mut(|a| *a = drivers::driver_apps(&list));
            state.set_hardware(model(hardware_rows(&hw)));
            state.set_suggestions(model(list.iter().map(suggestion_row).collect()));
        });
    });
}

/// Checks what's installed on a worker thread, then shows the preview.
fn install_preview(ui: &AppWindow, id: &str) {
    let state = ui.global::<DriversState>();
    if state.get_install_stage() != 0 {
        return;
    }
    let Some(app) = APPS.with_borrow(|a| a.iter().find(|x| x.id == id).cloned()) else {
        return;
    };
    state.set_install_title(app.name.as_str().into());
    state.set_install_message(SharedString::new());
    state.set_install_error(false);
    state.set_install_stage(1);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut step = DriverApps::with_apps(vec![app]);
        let result = step.preview();
        if result.is_ok() {
            *PENDING.lock().unwrap_or_else(|e| e.into_inner()) = Some(step);
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DriversState>();
            match result {
                Ok(preview) => {
                    let lines: Vec<String> = std::iter::once(preview.summary)
                        .chain(preview.items.iter().map(|i| {
                            let mark = match i.kind {
                                ItemKind::Add => "+",
                                ItemKind::Change => "~",
                                ItemKind::Remove => "−",
                                ItemKind::Warning | ItemKind::Manual => "!",
                                ItemKind::Info => "·",
                            };
                            format!("{mark} {} — {}", i.label, i.detail)
                        }))
                        .collect();
                    state.set_install_preview(strings(lines));
                    state.set_install_stage(2);
                }
                Err(e) => {
                    state.set_install_error(true);
                    state.set_install_message(e.to_string().into());
                    state.set_install_stage(0);
                }
            }
        });
    });
}

fn install_run(ui: &AppWindow) {
    let Some(mut step) = PENDING.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    let state = ui.global::<DriversState>();
    state.set_install_stage(3);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let log = JobLog::none();
        if let Ok(dir) = ngplus_core::paths::log_dir() {
            let _ = log.add_file(&dir.join("drivers.log"));
        }
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let ctx = StepContext::new(0, &tx, &cancel, &log);
        let result = step.run(&ctx);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<DriversState>();
            state.set_install_stage(0);
            match result {
                Ok(report) => {
                    let failed = !report.manual.is_empty() || !report.warnings.is_empty();
                    let mut text = report.summary;
                    for w in report.warnings {
                        text.push_str(". ");
                        text.push_str(&w);
                    }
                    for m in report.manual {
                        text.push_str(&format!(". {}: {}", m.name, m.detail));
                    }
                    state.set_install_error(failed);
                    state.set_install_message(text.into());
                }
                Err(e) => {
                    tracing::warn!(%e, "driver app install");
                    state.set_install_error(true);
                    state.set_install_message(e.to_string().into());
                }
            }
        });
    });
}

pub fn hardware_rows(hw: &Hardware) -> Vec<HwRow> {
    let row = |label: &str, value: String| HwRow {
        label: label.into(),
        value: value.into(),
    };
    let mut rows = Vec::new();
    for gpu in &hw.gpus {
        let value = if gpu.basic_driver {
            format!("{} (no driver yet)", gpu.name)
        } else if gpu.driver_date.is_empty() {
            gpu.name.clone()
        } else {
            format!("{} · driver from {}", gpu.name, gpu.driver_date)
        };
        rows.push(row("Graphics", value));
    }
    if !hw.cpu.is_empty() {
        rows.push(row("Processor", hw.cpu.clone()));
    }
    if !hw.board().is_empty() {
        rows.push(row("Motherboard", hw.board()));
    }
    if !hw.pc_maker.is_empty() {
        let kind = if hw.is_laptop { "Laptop" } else { "PC" };
        rows.push(row(kind, format!("{} {}", hw.pc_maker, hw.pc_model)));
    }
    rows
}

pub fn suggestion_row(s: &Suggestion) -> DriverRow {
    DriverRow {
        component: s.component.label().into(),
        title: s.title.as_str().into(),
        device: s.device.as_str().into(),
        detail: s.detail.as_str().into(),
        url: s.url.as_str().into(),
        urgent: s.urgent,
        app: s
            .app
            .as_ref()
            .map(|a| a.id.as_str())
            .unwrap_or_default()
            .into(),
    }
}
