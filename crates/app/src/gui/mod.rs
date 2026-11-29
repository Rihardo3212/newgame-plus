//! The Slint window and the glue between it and `ngplus-core`.
//!
//! Rule: anything slow runs on a worker thread and posts results back with
//! `upgrade_in_event_loop`. The Slint event loop is never blocked.

mod after;
mod before;
mod debloat;
mod drivers;
mod health;
mod jobrun;
mod ready;
mod settings;
mod util;

use std::process::ExitCode;

use ngplus_core::backup_dir::{BackupDir, ago};
use ngplus_core::settings::Settings;
use slint::ComponentHandle;

use crate::{AppState, AppWindow, Screen};

pub fn run(open: Option<&str>) -> anyhow::Result<ExitCode> {
    let ui = AppWindow::new()?;
    let app = ui.global::<AppState>();
    app.set_version(format!("v{}", ngplus_core::VERSION).into());
    app.on_open_url(|url| open_url(&url));
    app.on_open_path(|path| open_url(&path));

    jobrun::init(&ui);
    before::init(&ui);
    after::init(&ui);
    ready::init(&ui);
    debloat::init(&ui);
    drivers::init(&ui);
    health::init(&ui);
    settings::init(&ui);
    refresh_home(&ui);

    let weak = ui.as_weak();
    ui.on_screen_changed(move |screen| {
        tracing::info!(?screen, "navigate");
        let Some(ui) = weak.upgrade() else { return };
        match screen {
            Screen::Home => refresh_home(&ui),
            Screen::BeforeReset => before::on_enter(&ui),
            Screen::AfterReset => after::on_enter(&ui),
            Screen::Debloat => debloat::on_enter(&ui),
            Screen::Drivers => drivers::on_enter(&ui),
            Screen::Health => health::on_enter(&ui),
            Screen::Settings => settings::on_enter(&ui),
        }
    });

    if let Some(screen) = open.and_then(settings::screen_from_key) {
        ui.set_current_screen(screen);
    }
    // Never blocks: runs on a worker thread and stays quiet when offline.
    settings::check_at_startup(&ui);

    ui.run()?;
    tracing::info!("exiting");
    Ok(ExitCode::SUCCESS)
}

/// Fills the Home status cards from settings and the last backup.
pub fn refresh_home(ui: &AppWindow) {
    let settings = Settings::load();
    let app = ui.global::<AppState>();
    app.set_profile_name(settings.load_profile().name.into());
    let last = settings
        .last_backup
        .as_deref()
        .map(BackupDir::new)
        .and_then(|dir| dir.read_manifest().ok().map(|m| (dir, m)));
    let text = match last {
        Some((dir, manifest)) => match manifest.updated_at() {
            Some(when) => format!("{} · {}", dir.root().display(), ago(when)),
            None => dir.root().display().to_string(),
        },
        None => "No backup yet".to_string(),
    };
    app.set_last_backup(text.into());
    health::fill_home(ui);
}

/// Opens a web link or a folder with the default program.
pub fn open_url(target: &str) {
    if target.is_empty() {
        return;
    }
    tracing::info!(target, "open");
    if let Err(e) = open::that_detached(target) {
        tracing::warn!(%e, target, "could not open");
    }
}
