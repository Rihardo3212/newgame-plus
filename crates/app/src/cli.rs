//! Command line: `ngplus backup`, `ngplus restore` and friends. Every command
//! prints a preview first; `--preview` stops there, `--yes` skips the question.

use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anyhow::{Context, bail};
use clap::{Parser, Subcommand};
use ngplus_core::backup_dir::BackupDir;
use ngplus_core::folders::Conflict;
use ngplus_core::job::{self, Event, JobLog, Step, StepResult};
use ngplus_core::optimize::OptimizeChoice;
use ngplus_core::plan::{self, Part};
use ngplus_core::settings::Settings;
use ngplus_core::tweaks::{self, Preset};

#[derive(Parser, Debug)]
#[command(
    name = "ngplus",
    version,
    about = "NewGame+: fresh Windows, keep your progress.",
    long_about = "NewGame+ backs up your apps, game saves, folders and settings before a Windows \
                  reset and restores them after. Run without arguments to open the app."
)]
pub struct Args {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Back up to a drive or folder (Before reset).
    Backup {
        /// Drive letter (D:) or backup folder.
        #[arg(long)]
        to: String,
        /// Only these parts, comma separated: apps,saves,folders,settings.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        /// Show what would happen and stop.
        #[arg(long)]
        preview: bool,
        /// Don't ask before starting.
        #[arg(long, short)]
        yes: bool,
    },
    /// Restore from a backup folder (After reset).
    Restore {
        /// Backup folder, e.g. D:\NewGamePlus. Found automatically if left out.
        #[arg(long)]
        from: Option<PathBuf>,
        /// Only these parts, comma separated: apps,saves,folders,settings,drivers,debloat.
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
        /// When a restored file already exists and is different, keep both
        /// (the old one is renamed). By default such files are skipped.
        #[arg(long)]
        replace_existing: bool,
        /// Leave out these saved folders, comma separated (by name).
        #[arg(long, value_delimiter = ',')]
        skip_folders: Vec<String>,
        /// Debloat & Optimize preset: light, recommended or custom (custom =
        /// recommended plus the profile). Default: the profile's preset.
        #[arg(long)]
        preset: Option<String>,
    },
    /// Turn settings that NewGame+ changed back to how they were.
    Undo {
        /// Setting IDs, comma separated. Or use --all.
        #[arg(value_delimiter = ',')]
        ids: Vec<String>,
        /// Undo every setting NewGame+ changed.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Debloat & Optimize on its own: restore point, remove preinstalled
    /// apps, apply optimizations.
    Optimize {
        /// light, recommended or custom. Default: the profile's preset.
        #[arg(long)]
        preset: Option<String>,
        /// Put back every optimization and reinstall removed apps instead.
        #[arg(long)]
        undo_all: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Show this PC's hardware and the driver pages to open.
    Drivers,
    /// Internal: runs an admin job file written by the non-admin app.
    #[command(hide = true)]
    RunElevated { job: PathBuf },
}

fn parse_preset(name: &str) -> anyhow::Result<Preset> {
    Preset::from_name(name)
        .with_context(|| format!("unknown preset \"{name}\"; use light, recommended or custom"))
}

fn parse_parts(only: &[String], default: &[Part]) -> anyhow::Result<Vec<Part>> {
    if only.is_empty() {
        return Ok(default.iter().copied().filter(|p| p.available()).collect());
    }
    let mut parts = Vec::new();
    for key in only {
        let part = Part::from_key(key).with_context(|| format!("unknown part \"{key}\""))?;
        if !part.available() {
            bail!("\"{key}\" is not available in this version yet");
        }
        parts.push(part);
    }
    Ok(parts)
}

pub fn run(command: Command) -> anyhow::Result<ExitCode> {
    let settings = Settings::load();
    let profile = settings.load_profile();
    match command {
        Command::Backup {
            to,
            only,
            preview,
            yes,
        } => {
            let backup = if to.len() <= 3 && to.contains(':') {
                BackupDir::on_drive(&to)
            } else {
                BackupDir::new(PathBuf::from(&to))
            };
            ngplus_core::backup_dir::check_location(&backup)?;
            let parts = parse_parts(
                &only,
                &[Part::Apps, Part::Saves, Part::Folders, Part::Settings],
            )?;
            let steps = plan::backup_steps(&plan::BackupOptions {
                backup: backup.clone(),
                profile,
                parts,
            });
            run_steps(steps, preview, yes, Some(&backup), "backup")
        }
        Command::Restore {
            from,
            only,
            preview,
            yes,
            replace_existing,
            skip_folders,
            preset,
        } => {
            let backup = match from {
                Some(path) => BackupDir::new(path),
                None => ngplus_core::backup_dir::find_backups()
                    .into_iter()
                    .next()
                    .map(|f| f.dir)
                    .context("no NewGamePlus backup found on any drive; use --from")?,
            };
            if !backup.exists() {
                bail!(
                    "{} is not a NewGame+ backup (no manifest.toml)",
                    backup.root().display()
                );
            }
            println!("Restoring from {}", backup.root().display());
            let parts = parse_parts(
                &only,
                &[
                    Part::Apps,
                    Part::Saves,
                    Part::Folders,
                    Part::Settings,
                    Part::Drivers,
                    Part::Debloat,
                    Part::Snapshot,
                ],
            )?;
            let mut opts = plan::RestoreOptions::new(backup.clone(), profile, parts);
            opts.skip_folders = skip_folders;
            if replace_existing {
                opts.conflict = Conflict::KeepBoth;
            }
            if let Some(name) = preset {
                let preset = parse_preset(&name)?;
                opts.optimize = Some(OptimizeChoice::from_preset(preset, &opts.profile.optimize));
            }
            let steps = plan::restore_steps(&opts)?;
            run_steps(steps, preview, yes, Some(&backup), "restore")
        }
        Command::Undo {
            ids,
            all,
            preview,
            yes,
        } => {
            if !all && ids.is_empty() {
                bail!("name the settings to undo, or use --all");
            }
            let step = tweaks::SettingsUndo::new((!all).then_some(ids))?;
            run_steps(vec![Box::new(step)], preview, yes, None, "undo")
        }
        Command::Optimize {
            preset,
            undo_all,
            preview,
            yes,
        } => {
            let steps = if undo_all {
                ngplus_core::optimize::undo_all_steps()?
            } else {
                let preset = match preset {
                    Some(name) => parse_preset(&name)?,
                    None => ngplus_core::optimize::profile_preset(&profile.optimize),
                };
                println!("Preset: {}", preset.name());
                OptimizeChoice::from_preset(preset, &profile.optimize).steps()?
            };
            if steps.is_empty() {
                println!("Nothing to do.");
                return Ok(ExitCode::SUCCESS);
            }
            run_steps(steps, preview, yes, None, "optimize")
        }
        Command::Drivers => {
            let hw = ngplus_core::hardware::detect()?;
            for gpu in &hw.gpus {
                let note = if gpu.basic_driver {
                    " (no driver yet)"
                } else {
                    ""
                };
                println!("Graphics:    {}{note}", gpu.name);
            }
            println!("Processor:   {}", hw.cpu);
            println!("Motherboard: {}", hw.board());
            println!("PC:          {} {}", hw.pc_maker, hw.pc_model);
            println!();
            for s in ngplus_core::drivers::suggest(&hw) {
                let urgent = if s.urgent { " [needed]" } else { "" };
                println!("{}: {}{urgent}", s.component.label(), s.title);
                if !s.device.is_empty() {
                    println!("  for {}", s.device);
                }
                println!("  {}", s.detail);
                println!("  {}", s.url);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::RunElevated { job } => {
            ngplus_core::elevate::execute_job_file(&job)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_steps(
    mut steps: Vec<Box<dyn Step>>,
    preview_only: bool,
    yes: bool,
    backup: Option<&BackupDir>,
    job_name: &str,
) -> anyhow::Result<ExitCode> {
    let mut ok = true;
    for step in steps.iter_mut() {
        println!("\n== {} ==", step.title());
        match step.preview() {
            Ok(preview) => {
                println!("{}", preview.summary);
                for item in &preview.items {
                    let mark = match item.kind {
                        job::ItemKind::Add => "+",
                        job::ItemKind::Change => "~",
                        job::ItemKind::Remove => "-",
                        job::ItemKind::Manual => "!",
                        job::ItemKind::Warning => "!",
                        job::ItemKind::Info => " ",
                    };
                    let admin = if item.needs_admin { " [admin]" } else { "" };
                    println!("  {mark} {}  {}{admin}", item.label, item.detail);
                }
            }
            Err(e) => {
                ok = false;
                println!("  cannot run: {e}");
            }
        }
    }
    if preview_only {
        return Ok(ExitCode::SUCCESS);
    }
    if !ok {
        bail!("fix the problems above first");
    }
    if !yes {
        print!("\nStart? [y/N] ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if !answer.trim().eq_ignore_ascii_case("y") {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }

    let log = JobLog::none();
    if let Some(backup) = backup
        && let Err(e) = log.add_file(&backup.new_log_file(job_name))
    {
        eprintln!("note: {e}");
    }
    if let Ok(dir) = ngplus_core::paths::log_dir() {
        let _ = log.add_file(&dir.join(format!("{job_name}.log")));
    }
    let titles: Vec<String> = steps.iter().map(|s| s.title()).collect();
    let (tx, rx) = std::sync::mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker = std::thread::spawn(move || job::run_job(steps, tx, cancel, log));
    let mut failed = false;
    let mut manual = Vec::new();
    for event in rx {
        match event {
            Event::StepStarted { index } => println!("\n>> {}", titles[index]),
            Event::Progress { message, .. } if !message.is_empty() => println!("   {message}"),
            Event::Log { line } => println!("   {line}"),
            Event::StepFinished { index, result } => match result {
                StepResult::Done(report) => {
                    println!("   done: {}", report.summary);
                    for w in &report.warnings {
                        println!("   warning: {w}");
                    }
                    manual.extend(report.manual);
                }
                StepResult::Failed(e) => {
                    failed = true;
                    println!("   FAILED ({}): {e}", titles[index]);
                }
                StepResult::Skipped(why) => println!("   skipped: {why}"),
            },
            _ => {}
        }
    }
    let _ = worker.join();
    if !manual.is_empty() {
        println!("\nDo these yourself:");
        for m in manual {
            println!("  - {} ({})", m.name, m.detail);
        }
    }
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
