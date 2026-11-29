// Release builds are a windowed app with no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod logging;

use ngplus_core::{APP_NAME, VERSION};

slint::include_modules!();

fn main() -> anyhow::Result<()> {
    let _log_guard = logging::init();
    logging::install_panic_hook();
    tracing::info!(version = VERSION, "starting {APP_NAME}");

    let ui = AppWindow::new()?;
    ui.set_version(format!("v{VERSION}").into());
    ui.on_screen_changed(|screen| tracing::info!(?screen, "navigate"));

    ui.run()?;
    tracing::info!("exiting");
    Ok(())
}
