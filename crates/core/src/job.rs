//! Jobs made of steps. Every step can show a preview of what it will do
//! before it runs, and reports progress while running.
//!
//! The UI (or the CLI) builds a list of steps, shows every preview, and only
//! then hands the steps to [`run_job`] on a worker thread. Progress comes back
//! as [`Event`]s through a channel.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

/// What a preview line describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ItemKind {
    /// Something will be created, copied or installed.
    Add,
    /// A value will change from one state to another.
    Change,
    /// Something will be removed or turned off.
    Remove,
    /// Nothing changes; for information.
    Info,
    /// Needs attention.
    Warning,
    /// The user has to do this by hand.
    Manual,
}

/// One line of a preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreviewItem {
    pub label: String,
    pub detail: String,
    pub kind: ItemKind,
    pub needs_admin: bool,
}

impl PreviewItem {
    pub fn new(kind: ItemKind, label: impl Into<String>, detail: impl Into<String>) -> Self {
        PreviewItem {
            label: label.into(),
            detail: detail.into(),
            kind,
            needs_admin: false,
        }
    }

    pub fn admin(mut self, needs_admin: bool) -> Self {
        self.needs_admin = needs_admin;
        self
    }
}

/// What a step will do, shown before it runs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Preview {
    /// One short line, e.g. "Install 38 apps".
    pub summary: String,
    pub items: Vec<PreviewItem>,
}

/// Something the user has to do by hand after a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManualItem {
    pub name: String,
    pub detail: String,
    pub url: Option<String>,
}

/// What a finished step did.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StepReport {
    pub summary: String,
    pub manual: Vec<ManualItem>,
    pub warnings: Vec<String>,
    pub reboot_needed: bool,
}

impl StepReport {
    pub fn new(summary: impl Into<String>) -> Self {
        StepReport {
            summary: summary.into(),
            ..Default::default()
        }
    }
}

/// How a step ended.
#[derive(Debug, Clone, PartialEq)]
pub enum StepResult {
    Done(StepReport),
    Failed(String),
    Skipped(String),
}

/// Progress events sent while a job runs.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    StepStarted {
        index: usize,
    },
    /// `fraction` is 0.0 to 1.0 for this step.
    Progress {
        index: usize,
        fraction: f32,
        message: String,
    },
    Log {
        line: String,
    },
    StepFinished {
        index: usize,
        result: StepResult,
    },
    JobFinished {
        cancelled: bool,
    },
}

/// A unit of work with a preview.
pub trait Step: Send {
    /// Short title shown in the step list, e.g. "Reinstall apps".
    fn title(&self) -> String;

    /// Works out what [`Step::run`] would do, without changing anything.
    fn preview(&mut self) -> Result<Preview>;

    /// Does the work. Only called after the user has seen the preview.
    fn run(&mut self, ctx: &StepContext) -> Result<StepReport>;

    /// When true and this step fails, the steps after it are skipped (for
    /// example: no restore point, no changes).
    fn stops_job_on_failure(&self) -> bool {
        false
    }
}

/// Appends timestamped lines to one or more log files.
#[derive(Default)]
pub struct JobLog {
    files: Mutex<Vec<File>>,
}

impl JobLog {
    /// A log that only goes to `tracing`.
    pub fn none() -> Self {
        JobLog::default()
    }

    /// Also appends to a file (creating it and its folder).
    pub fn add_file(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            crate::error::create_dir_all(parent)?;
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| Error::io("could not open log", path, e))?;
        self.files
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(file);
        Ok(())
    }

    pub fn write(&self, line: &str) {
        tracing::info!("{line}");
        let stamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
        let mut files = self.files.lock().unwrap_or_else(|e| e.into_inner());
        for f in files.iter_mut() {
            let _ = writeln!(f, "{stamp} {line}");
        }
    }
}

/// Handed to a running step for progress, logging and cancellation.
pub struct StepContext<'a> {
    index: usize,
    events: &'a Sender<Event>,
    cancel: &'a AtomicBool,
    log: &'a JobLog,
}

impl<'a> StepContext<'a> {
    pub fn new(
        index: usize,
        events: &'a Sender<Event>,
        cancel: &'a AtomicBool,
        log: &'a JobLog,
    ) -> Self {
        StepContext {
            index,
            events,
            cancel,
            log,
        }
    }

    /// Reports progress for this step (`fraction` from 0.0 to 1.0).
    pub fn progress(&self, fraction: f32, message: impl Into<String>) {
        let _ = self.events.send(Event::Progress {
            index: self.index,
            fraction: fraction.clamp(0.0, 1.0),
            message: message.into(),
        });
    }

    /// Writes a line to the job log and shows it in the UI log.
    pub fn log(&self, line: impl Into<String>) {
        let line = line.into();
        self.log.write(&line);
        let _ = self.events.send(Event::Log { line });
    }

    pub fn cancel_flag(&self) -> &AtomicBool {
        self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Returns [`Error::Cancelled`] if the user pressed Cancel.
    pub fn check_cancelled(&self) -> Result<()> {
        if self.is_cancelled() {
            Err(Error::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Runs steps one after another. A failed step is reported and the next one
/// still runs; cancelling stops after the current step.
pub fn run_job(
    mut steps: Vec<Box<dyn Step>>,
    events: Sender<Event>,
    cancel: Arc<AtomicBool>,
    log: JobLog,
) {
    let mut cancelled = false;
    let mut stopped: Option<String> = None;
    for (index, step) in steps.iter_mut().enumerate() {
        if let Some(why) = &stopped {
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Skipped(why.clone()),
            });
            continue;
        }
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            let _ = events.send(Event::StepFinished {
                index,
                result: StepResult::Skipped("Cancelled".into()),
            });
            continue;
        }
        let _ = events.send(Event::StepStarted { index });
        log.write(&format!("step started: {}", step.title()));
        let ctx = StepContext::new(index, &events, &cancel, &log);
        let result = match step.run(&ctx) {
            Ok(report) => {
                log.write(&format!("step done: {} ({})", step.title(), report.summary));
                StepResult::Done(report)
            }
            Err(Error::Cancelled) => {
                cancelled = true;
                log.write(&format!("step cancelled: {}", step.title()));
                StepResult::Skipped("Cancelled".into())
            }
            Err(e) => {
                log.write(&format!("step failed: {}: {e}", step.title()));
                if step.stops_job_on_failure() {
                    stopped = Some(format!("Skipped because \"{}\" failed", step.title()));
                }
                StepResult::Failed(e.to_string())
            }
        };
        let _ = events.send(Event::StepFinished { index, result });
    }
    // The admin helper (if one was started) is for this job only.
    crate::elevate::end_session();
    log.write(if cancelled {
        "job cancelled"
    } else {
        "job finished"
    });
    let _ = events.send(Event::JobFinished { cancelled });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        name: &'static str,
        fail: bool,
    }

    impl Step for Fake {
        fn title(&self) -> String {
            self.name.into()
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, ctx: &StepContext) -> Result<StepReport> {
            ctx.progress(0.5, "half");
            if self.fail {
                Err(Error::msg("boom"))
            } else {
                Ok(StepReport::new("ok"))
            }
        }
    }

    #[test]
    fn failed_step_does_not_stop_the_job() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Fake {
                name: "a",
                fail: true,
            }),
            Box::new(Fake {
                name: "b",
                fail: false,
            }),
        ];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(events.contains(&Event::StepFinished {
            index: 0,
            result: StepResult::Failed("boom".into())
        }));
        assert!(events.contains(&Event::StepFinished {
            index: 1,
            result: StepResult::Done(StepReport::new("ok"))
        }));
        assert_eq!(
            events.last(),
            Some(&Event::JobFinished { cancelled: false })
        );
    }

    #[test]
    fn cancel_skips_remaining_steps() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![Box::new(Fake {
            name: "a",
            fail: false,
        })];
        run_job(steps, tx, Arc::new(AtomicBool::new(true)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(matches!(
            events[0],
            Event::StepFinished {
                result: StepResult::Skipped(_),
                ..
            }
        ));
        assert_eq!(events.last(), Some(&Event::JobFinished { cancelled: true }));
    }

    struct Gate;

    impl Step for Gate {
        fn title(&self) -> String {
            "gate".into()
        }
        fn stops_job_on_failure(&self) -> bool {
            true
        }
        fn preview(&mut self) -> Result<Preview> {
            Ok(Preview::default())
        }
        fn run(&mut self, _: &StepContext) -> Result<StepReport> {
            Err(Error::msg("no restore point"))
        }
    }

    #[test]
    fn a_gate_step_failing_skips_the_rest() {
        let (tx, rx) = std::sync::mpsc::channel();
        let steps: Vec<Box<dyn Step>> = vec![
            Box::new(Gate),
            Box::new(Fake {
                name: "b",
                fail: false,
            }),
        ];
        run_job(steps, tx, Arc::new(AtomicBool::new(false)), JobLog::none());
        let events: Vec<Event> = rx.iter().collect();
        assert!(events.contains(&Event::StepFinished {
            index: 1,
            result: StepResult::Skipped("Skipped because \"gate\" failed".into())
        }));
        assert!(!events.contains(&Event::StepStarted { index: 1 }));
    }
}
