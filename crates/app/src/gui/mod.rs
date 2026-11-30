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

    // The window only exists once the event loop runs, so fit it from there.
    // On a busy PC Windows may size the window a moment later, so look a few
    // times; once it fits, a check does nothing.
    for ms in [50, 400, 1500] {
        let weak = ui.as_weak();
        slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
            if let Some(ui) = weak.upgrade() {
                fit_to_screen(&ui);
            }
        });
    }
    ui.run()?;
    tracing::info!("exiting");
    Ok(ExitCode::SUCCESS)
}

/// The window asks for more room than a small screen (1024x768, or a laptop
/// with large scaling) has; there it is made as big as the free part of the
/// screen (without the taskbar) and placed in it.
fn fit_to_screen(ui: &AppWindow) {
    let Some((x, y, w, h)) = work_area() else {
        return;
    };
    let window = ui.window();
    if window.is_maximized() || window.is_fullscreen() {
        return;
    }
    let scale = window.scale_factor();
    let size = window.size(); // physical pixels
    // Room for the title bar and frame, which the size doesn't include.
    let frame_w = (16.0 * scale) as i32;
    let frame_h = (40.0 * scale) as i32;
    let max_w = (w - frame_w).max(1) as u32;
    let max_h = (h - frame_h).max(1) as u32;
    tracing::debug!(work = ?(w, h), window = ?(size.width, size.height), scale, "screen");
    if size.width <= max_w && size.height <= max_h {
        return;
    }
    let new = slint::PhysicalSize::new(size.width.min(max_w), size.height.min(max_h));
    tracing::info!(
        from = ?(size.width, size.height),
        to = ?(new.width, new.height),
        "window made to fit the screen"
    );
    window.set_size(new);
    window.set_position(slint::PhysicalPosition::new(x + frame_w / 2, y));
}

/// The free part of the main screen (without the taskbar), in pixels.
#[cfg(windows)]
fn work_area() -> Option<(i32, i32, i32, i32)> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SystemParametersInfoW};
    let mut r = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: SPI_GETWORKAREA writes one RECT to the pointer it is given.
    #[allow(unsafe_code)]
    let ok = unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut r as *mut RECT).cast(), 0) };
    (ok != 0 && r.right > r.left && r.bottom > r.top)
        .then(|| (r.left, r.top, r.right - r.left, r.bottom - r.top))
}

#[cfg(not(windows))]
fn work_area() -> Option<(i32, i32, i32, i32)> {
    None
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
