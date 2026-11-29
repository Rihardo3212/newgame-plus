//! Runs a job on worker threads and mirrors its progress into `JobState`.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use ngplus_core::job::{self, Event, JobLog, ManualItem, Step, StepResult};
use slint::{ComponentHandle, SharedString};

use super::util::{model, strings};
use crate::{AppWindow, JobState, ManualRow, StepRow};

static CANCEL: Mutex<Option<Arc<AtomicBool>>> = Mutex::new(None);

const LOG_LINES: usize = 10;

/// How a job ended, handed to the `on_done` callback.
pub struct Outcome {
    pub results: Vec<Option<StepResult>>,
    pub cancelled: bool,
}

impl Outcome {
    pub fn all_ok(&self) -> bool {
        !self.cancelled
            && self
                .results
                .iter()
                .all(|r| matches!(r, Some(StepResult::Done(_))))
    }
}

/// Hooks up the Cancel button and links. Call once at startup.
pub fn init(ui: &AppWindow) {
    let state = ui.global::<JobState>();
    let weak = ui.as_weak();
    state.on_cancel(move || {
        if let Some(flag) = CANCEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            flag.store(true, Ordering::Relaxed);
        }
        if let Some(ui) = weak.upgrade() {
            ui.global::<JobState>().set_cancel_requested(true);
        }
    });
    state.on_open_url(|url| super::open_url(&url));
}

pub fn is_running(ui: &AppWindow) -> bool {
    ui.global::<JobState>().get_running()
}

#[derive(Clone)]
struct Snapshot {
    steps: Vec<(String, &'static str, String, f32)>,
    log: Vec<String>,
    overall: f32,
    eta: String,
    manual: Vec<ManualItem>,
    warnings: Vec<String>,
    reboot: bool,
}

fn apply(ui: &AppWindow, s: Snapshot) {
    let state = ui.global::<JobState>();
    state.set_steps(model(
        s.steps
            .iter()
            .map(|(title, status, detail, progress)| StepRow {
                title: title.as_str().into(),
                status: (*status).into(),
                detail: detail.as_str().into(),
                progress: *progress,
            })
            .collect(),
    ));
    state.set_log(strings(&s.log));
    state.set_overall(s.overall);
    state.set_eta(s.eta.into());
    state.set_manual(model(
        s.manual
            .iter()
            .map(|m| ManualRow {
                name: m.name.as_str().into(),
                detail: m.detail.as_str().into(),
                url: m.url.clone().unwrap_or_default().into(),
            })
            .collect(),
    ));
    state.set_warnings(strings(&s.warnings));
    state.set_reboot_needed(s.reboot);
}

fn eta_text(start: Instant, overall: f32) -> String {
    if overall < 0.05 {
        return "Working…".into();
    }
    let elapsed = start.elapsed().as_secs_f32();
    let left = elapsed * (1.0 - overall) / overall;
    match left as u64 {
        0..45 => "Almost done".into(),
        45..90 => "About 1 min left".into(),
        s => format!("About {} min left", (s + 30) / 60),
    }
}

/// Starts a job. `on_done` runs on the UI thread when it ends.
pub fn start(
    ui: &AppWindow,
    owner: &str,
    steps: Vec<Box<dyn Step>>,
    log: JobLog,
    on_done: impl FnOnce(&AppWindow, Outcome) + Send + 'static,
) {
    let titles: Vec<String> = steps.iter().map(|s| s.title()).collect();
    let cancel = Arc::new(AtomicBool::new(false));
    *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(cancel.clone());

    let state = ui.global::<JobState>();
    state.set_owner(owner.into());
    state.set_running(true);
    state.set_finished(false);
    state.set_cancelled(false);
    state.set_cancel_requested(false);
    state.set_summary(SharedString::new());

    let mut snap = Snapshot {
        steps: titles
            .iter()
            .map(|t| (t.clone(), "pending", String::new(), 0.0))
            .collect(),
        log: Vec::new(),
        overall: 0.0,
        eta: "Starting…".into(),
        manual: Vec::new(),
        warnings: Vec::new(),
        reboot: false,
    };
    apply(ui, snap.clone());

    let (tx, rx) = std::sync::mpsc::channel::<Event>();
    let worker_cancel = cancel.clone();
    std::thread::spawn(move || job::run_job(steps, tx, worker_cancel, log));

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let start = Instant::now();
        let n = titles.len().max(1) as f32;
        let mut fractions = vec![0.0f32; titles.len()];
        let mut results: Vec<Option<StepResult>> = vec![None; titles.len()];
        let mut log_lines: VecDeque<String> = VecDeque::new();
        let mut cancelled = false;
        for event in rx {
            match event {
                Event::StepStarted { index } => {
                    snap.steps[index].1 = "running";
                }
                Event::Progress {
                    index,
                    fraction,
                    message,
                } => {
                    fractions[index] = fraction;
                    snap.steps[index].2 = message;
                    snap.steps[index].3 = fraction;
                }
                Event::Log { line } => {
                    let stamp = chrono_like_time();
                    log_lines.push_back(format!("{stamp} {line}"));
                    while log_lines.len() > LOG_LINES {
                        log_lines.pop_front();
                    }
                    snap.log = log_lines.iter().cloned().collect();
                }
                Event::StepFinished { index, result } => {
                    fractions[index] = 1.0;
                    let (status, detail) = match &result {
                        StepResult::Done(report) => {
                            snap.manual.extend(report.manual.iter().cloned());
                            snap.warnings.extend(report.warnings.iter().cloned());
                            snap.reboot |= report.reboot_needed;
                            ("done", report.summary.clone())
                        }
                        StepResult::Failed(e) => {
                            snap.warnings.push(format!("{}: {e}", titles[index]));
                            ("failed", e.clone())
                        }
                        StepResult::Skipped(why) => ("skipped", why.clone()),
                    };
                    snap.steps[index].1 = status;
                    snap.steps[index].2 = detail;
                    results[index] = Some(result);
                }
                Event::JobFinished { cancelled: c } => {
                    cancelled = c;
                }
            }
            snap.overall = fractions.iter().sum::<f32>() / n;
            snap.eta = eta_text(start, snap.overall);
            let s = snap.clone();
            let _ = weak.upgrade_in_event_loop(move |ui| apply(&ui, s));
        }

        let failed = results
            .iter()
            .filter(|r| matches!(r, Some(StepResult::Failed(_))))
            .count();
        let summary = if cancelled {
            "Stopped. Steps that already finished were kept.".to_string()
        } else if failed > 0 {
            format!("Finished with {failed} problem(s). See the list on the right.")
        } else {
            "Everything finished.".to_string()
        };
        let elapsed = start.elapsed().as_secs();
        let outcome = Outcome { results, cancelled };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            let state = ui.global::<JobState>();
            state.set_running(false);
            state.set_finished(true);
            state.set_cancelled(cancelled);
            state.set_cancel_requested(false);
            state.set_overall(if cancelled { state.get_overall() } else { 1.0 });
            state.set_eta(format!("Took {} min {} s", elapsed / 60, elapsed % 60).into());
            state.set_summary(summary.into());
            on_done(&ui, outcome);
        });
    });
}

fn chrono_like_time() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}
