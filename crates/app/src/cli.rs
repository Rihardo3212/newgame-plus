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
use ngplus_core::health;
use ngplus_core::job::{self, Event, JobLog, Step, StepResult};
use ngplus_core::optimize::OptimizeChoice;
use ngplus_core::plan::{self, Part};
use ngplus_core::settings::Settings;
use ngplus_core::tweaks::{self, Preset};
use ngplus_core::usb;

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
    /// Internal: the screen to open (used when restarting after an update).
    #[arg(long, hide = true)]
    pub open: Option<String>,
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
    Drivers {
        /// Install the maker's driver app (NVIDIA app, Intel Driver &
        /// Support Assistant) with winget.
        #[arg(long)]
        install: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Game folders Steam, Epic and GOG know about (what a backup
    /// remembers). Read-only unless --undo is given.
    Launchers {
        /// Make Epic forget the games After reset re-linked (files stay).
        #[arg(long)]
        undo: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Prepare a Windows setup USB: skip the Microsoft account and privacy
    /// screens and open NewGame+ at the first sign-in.
    Usb {
        /// The setup USB, e.g. E:. Found automatically if there is only one.
        #[arg(long)]
        to: Option<String>,
        /// Name of the local account setup makes (no password; add one in
        /// Windows afterwards). Default: your current user name.
        #[arg(long)]
        account: Option<String>,
        /// Take NewGame+'s files off the USB again.
        #[arg(long)]
        remove: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// PC Health: what's new since the last snapshot. Read-only unless an
    /// option below is given.
    Health {
        /// Save a new snapshot (what "new" is measured against).
        #[arg(long)]
        snapshot: bool,
        /// Clear these, comma separated: temp, shader_directx, shader_nvidia,
        /// shader_amd, shader_intel. Or "all".
        #[arg(long, value_delimiter = ',')]
        clean: Vec<String>,
        /// Turn off everything new that PC Health can fix (startup entries,
        /// services to Manual, scheduled tasks), like the Disable buttons.
        #[arg(long)]
        fix_all: bool,
        /// Put back every change PC Health made.
        #[arg(long)]
        undo_all: bool,
        /// Check PC Health every week (a scheduled task for this user):
        /// on or off.
        #[arg(long, value_parser = ["on", "off"])]
        weekly: Option<String>,
        /// Internal: the weekly check. Opens NewGame+ on PC Health when
        /// something new shows up.
        #[arg(long, hide = true)]
        scheduled: bool,
        #[arg(long)]
        preview: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// Check for a newer version and install it (SHA-256 checked first).
    Update {
        /// Only say whether there is a newer version.
        #[arg(long)]
        check: bool,
        /// Download and install the newest release even if it isn't newer
        /// (for testing the updater).
        #[arg(long, hide = true)]
        reinstall: bool,
        #[arg(long, short)]
        yes: bool,
    },
    /// List, pick, import or export profiles.
    Profile {
        #[command(subcommand)]
        action: Option<ProfileAction>,
    },
    /// Internal: the admin helper a job starts with UAC; talks to the app
    /// over the named pipe it is given.
    #[command(hide = true)]
    ElevatedSession { pipe: String, parent: u32 },
}

#[derive(Subcommand, Debug)]
pub enum ProfileAction {
    /// Show the profiles (the active one is marked).
    List,
    /// Use this profile from now on (by name).
    Use { name: String },
    /// Copy a profile file into NewGame+ (never overwrites one).
    Import { file: PathBuf },
    /// Save the active profile to a file to share it.
    Export { file: PathBuf },
    /// Check a profile file: unknown settings, apps or presets, and folder
    /// paths that only fit one PC (for sharing in profiles/community).
    Check { file: PathBuf },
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
        Command::Drivers {
            install,
            preview,
            yes,
        } => {
            eprintln!(
                "Looking at your hardware… (the first time after Windows is installed this can take a few minutes)"
            );
            let hw = ngplus_core::hardware::detect()?;
            if install {
                let apps = ngplus_core::drivers::driver_apps(&ngplus_core::drivers::suggest(&hw));
                if apps.is_empty() {
                    println!(
                        "No driver app for this hardware; open the pages from `ngplus drivers`."
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                let steps: Vec<Box<dyn Step>> =
                    vec![Box::new(ngplus_core::drivers::DriverApps::with_apps(apps))];
                return run_steps(steps, preview, yes, None, "drivers");
            }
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
                if let Some(app) = &s.app {
                    println!("  install with: ngplus drivers --install ({})", app.id);
                }
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Health {
            snapshot,
            clean,
            fix_all,
            undo_all,
            weekly,
            scheduled,
            preview,
            yes,
        } => {
            if scheduled {
                return weekly_check();
            }
            let mut steps: Vec<Box<dyn Step>> = Vec::new();
            match weekly.as_deref() {
                Some("on") => steps.push(Box::new(ngplus_core::schedule::ScheduleCheckStep::new(
                    std::env::current_exe()?,
                ))),
                Some("off") => {
                    steps.push(Box::new(ngplus_core::schedule::UnscheduleCheckStep::new()))
                }
                _ => {}
            }
            if fix_all {
                let fixes = health::report()?.drift.fixes();
                if fixes.is_empty() {
                    println!("Nothing new to turn off.");
                } else {
                    steps.push(Box::new(health::HealthFixStep::new(fixes)?));
                }
            }
            if undo_all {
                steps.push(Box::new(health::HealthUndoStep::new(None)?));
            }
            if !clean.is_empty() {
                let ids: Vec<String> = if clean.iter().any(|c| c.eq_ignore_ascii_case("all")) {
                    health::data()
                        .cleanup
                        .iter()
                        .map(|t| t.id.clone())
                        .collect()
                } else {
                    for id in &clean {
                        if !health::data()
                            .cleanup
                            .iter()
                            .any(|t| t.id.eq_ignore_ascii_case(id))
                        {
                            bail!("unknown cleanup \"{id}\"");
                        }
                    }
                    clean
                };
                steps.push(Box::new(health::CleanupStep::new(&ids)));
            }
            if snapshot {
                steps.push(Box::new(health::SnapshotStep));
            }
            if !steps.is_empty() {
                return run_steps(steps, preview, yes, None, "health");
            }
            print_health(&health::report()?);
            Ok(ExitCode::SUCCESS)
        }
        Command::Update {
            check,
            reinstall,
            yes,
        } => run_update(check, reinstall, yes),
        Command::Launchers { undo, preview, yes } => {
            if undo {
                let step = ngplus_core::launchers::LaunchersUndo::new()?;
                return run_steps(vec![Box::new(step)], preview, yes, None, "launchers");
            }
            // A preview only reads; the backup folder is never written.
            let mut step = ngplus_core::launchers::LaunchersBackup::new(BackupDir::new(
                std::env::temp_dir().join("ngplus-launchers-preview"),
            ));
            let p = step.preview()?;
            println!("{}", p.summary);
            for item in p.items {
                println!("  {}  {}", item.label, item.detail);
            }
            Ok(ExitCode::SUCCESS)
        }
        Command::Usb {
            to,
            account,
            remove,
            preview,
            yes,
        } => {
            let root = usb_root(to)?;
            let step: Box<dyn Step> = if remove {
                Box::new(usb::UnprepareUsbStep::new(root))
            } else {
                let exe = std::env::current_exe().context("finding ngplus.exe")?;
                let account = account
                    .or_else(usb::suggested_account_name)
                    .context("give the new Windows account a name with --account NAME")?;
                let account = usb::check_account_name(&account).map_err(anyhow::Error::msg)?;
                Box::new(usb::PrepareUsbStep::new(root, exe, &account))
            };
            run_steps(vec![step], preview, yes, None, "usb")
        }
        Command::Profile { action } => run_profile(action.unwrap_or(ProfileAction::List)),
        Command::ElevatedSession { pipe, parent } => {
            ngplus_core::elevate::run_session(&pipe, parent)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn run_update(check_only: bool, reinstall: bool, yes: bool) -> anyhow::Result<ExitCode> {
    use ngplus_core::update;
    let mut settings = Settings::load();
    let current = update::current_version();
    let found = if reinstall {
        update::fetch_releases()?
            .into_iter()
            .filter(|r| !r.draft && r.installable())
            .filter(|r| settings.wants_prereleases() || !r.prerelease)
            .max_by_key(|r| r.version())
    } else {
        update::check(&mut settings, true)?
    };
    let Some(release) = found else {
        println!("NewGame+ v{current} is the newest version.");
        return Ok(ExitCode::SUCCESS);
    };
    println!("{} is available (you have v{current}).", release.tag_name);
    if !release.notes().is_empty() {
        println!(
            "
{}
",
            release.notes()
        );
    }
    if check_only {
        return Ok(ExitCode::SUCCESS);
    }
    if !yes {
        print!("Download and install it? [y/N] ");
        std::io::stdout().flush().ok();
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok();
        if !answer.trim().eq_ignore_ascii_case("y") {
            println!("Nothing was changed.");
            return Ok(ExitCode::SUCCESS);
        }
    }
    let dir = update::download_dir()?;
    let mut last = 0;
    let exe = update::download(&release, &dir, |done, total| {
        let pct = (done * 100).checked_div(total).unwrap_or(0);
        if pct >= last + 10 {
            last = pct;
            println!("   {pct}%");
        }
    })
    .with_context(|| format!("the update failed; get it from {}", update::RELEASES_PAGE))?;
    println!("Checksum OK.");
    update::install(&exe)?;
    println!(
        "Updated to {}. Start NewGame+ again to use it.",
        release.tag_name
    );
    Ok(ExitCode::SUCCESS)
}

fn run_profile(action: ProfileAction) -> anyhow::Result<ExitCode> {
    use ngplus_core::profile;
    let mut settings = Settings::load();
    let active = settings.load_profile();
    match action {
        ProfileAction::List => {
            for entry in profile::list_profiles() {
                let mark = if entry.profile.name == active.name {
                    "*"
                } else {
                    " "
                };
                let place = match &entry.path {
                    Some(p) => p.display().to_string(),
                    None => "built in".into(),
                };
                println!("{mark} {}  ({place})", entry.profile.name);
            }
        }
        ProfileAction::Use { name } => {
            let entry = profile::list_profiles()
                .into_iter()
                .find(|e| e.profile.name.eq_ignore_ascii_case(&name))
                .with_context(|| {
                    format!("no profile called \"{name}\"; see `ngplus profile list`")
                })?;
            settings.select_profile(&entry);
            settings.save()?;
            println!("Using {}.", entry.profile.name);
        }
        ProfileAction::Import { file } => {
            for problem in profile::Profile::load(&file)?.check() {
                println!("Note: {problem} (skipped when it runs)");
            }
            let path = profile::import_profile(&file)?;
            println!(
                "Imported to {}. Pick it with `ngplus profile use`.",
                path.display()
            );
        }
        ProfileAction::Export { file } => {
            if file.exists() {
                bail!("{} already exists; choose another name", file.display());
            }
            profile::export_profile(&active, &file)?;
            println!("Saved {} to {}.", active.name, file.display());
        }
        ProfileAction::Check { file } => {
            let p = profile::Profile::load(&file)?;
            let problems = p.check();
            if problems.is_empty() {
                println!("{} looks good.", p.name);
            } else {
                println!(
                    "{}: {}",
                    p.name,
                    ngplus_core::backup_dir::plural(problems.len(), "problem")
                );
                for problem in problems {
                    println!("  - {problem}");
                }
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn print_health(r: &health::HealthReport) {
    let gb = |b: u64| b as f64 / 1e9;
    println!(
        "Windows drive: {:.0} GB free of {:.0} GB{}",
        gb(r.now.disk_free),
        gb(r.now.disk_total),
        if r.now.low_disk() { "  [low]" } else { "" }
    );
    let Some(taken) = &r.baseline_taken else {
        println!("No snapshot yet. Take one with: ngplus health --snapshot");
        return;
    };
    println!(
        "Compared with the snapshot from {taken}
"
    );
    let d = &r.drift;
    for s in &d.startup {
        println!("New startup app: {} ({})", s.name, s.location);
    }
    for s in &d.services {
        println!("New automatic service: {} ({})", s.display, s.name);
    }
    for t in &d.tasks {
        println!("New scheduled task: {}", t.path);
    }
    for p in &d.programs {
        println!("New program: {} {}", p.name, p.version);
    }
    for a in &r.apps_back {
        println!("Removed app is back: {}", a.name);
    }
    for (_, name) in &r.tweaks_reset {
        println!("Optimization turned off again: {name}");
    }
    if r.issue_count() == 0 {
        println!("Nothing new since the snapshot.");
    }
    if !r.changes.is_empty() {
        println!(
            "
{} change(s) by PC Health can be undone (--undo-all).",
            r.changes.len()
        );
    }
}

/// The setup USB to use: the one given, or the only one plugged in.
fn usb_root(to: Option<String>) -> anyhow::Result<PathBuf> {
    if let Some(to) = to {
        let letter = to.trim_end_matches(['\\', '/']).to_ascii_uppercase();
        if letter.len() == 2 && letter.ends_with(':') {
            return Ok(PathBuf::from(format!("{letter}\\")));
        }
        return Ok(PathBuf::from(to));
    }
    let drives = ngplus_core::system::list_drives()?;
    let found = usb::find_install_usbs(&drives);
    match found.as_slice() {
        [one] => {
            println!("Using the setup USB {}", one.describe());
            Ok(one.root())
        }
        [] => bail!(
            "No Windows setup USB found. Make one with Microsoft's Media Creation Tool, or pass --to E:"
        ),
        many => bail!(
            "More than one setup USB: {}. Pick one with --to",
            many.iter()
                .map(|u| u.letter.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The scheduled weekly check: read-only. Opens the app on PC Health when
/// something new shows up.
fn weekly_check() -> anyhow::Result<ExitCode> {
    use ngplus_core::schedule;
    let report = health::report()?;
    if !report.has_baseline() {
        tracing::info!("weekly check: no snapshot yet");
        return Ok(ExitCode::SUCCESS);
    }
    let path = schedule::LastCheck::default_path()?;
    let now = chrono::Local::now().to_rfc3339();
    let open = schedule::record_check(&path, &report, &now)?;
    tracing::info!(issues = report.issue_count(), open, "weekly check");
    if open {
        std::process::Command::new(std::env::current_exe()?)
            .args(["--open", "health"])
            .spawn()?;
    }
    Ok(ExitCode::SUCCESS)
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
