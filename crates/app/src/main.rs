// Release builds are a windowed app with no console window.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cli;
mod console;
mod gui;
mod logging;

use clap::Parser;
use ngplus_core::{APP_NAME, VERSION};

slint::include_modules!();

fn main() -> std::process::ExitCode {
    let args = cli::Args::parse_from(console::args_for_clap());
    let _log_guard = logging::init();
    logging::install_panic_hook();
    tracing::info!(version = VERSION, "starting {APP_NAME}");

    let result = match args.command {
        Some(command) => {
            console::attach();
            cli::run(command)
        }
        None => gui::run(args.open.as_deref()),
    };
    match result {
        Ok(code) => code,
        Err(e) => {
            tracing::error!("{e:#}");
            eprintln!("error: {e:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
