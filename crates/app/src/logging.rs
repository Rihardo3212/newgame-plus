//! Logging setup: console (debug builds) plus a daily log file in
//! `%LOCALAPPDATA%\NewGamePlus\logs`.

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::{EnvFilter, fmt, layer::SubscriberExt, util::SubscriberInitExt};

/// Starts logging. Keep the returned guard alive until the app exits so
/// buffered lines are flushed to the log file.
///
/// Logging problems never stop the app: if the log folder can't be created,
/// it logs to the console only and says why.
pub fn init() -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    // Colour only where it shows as colour: not in a file (`> log.txt`) or
    // an old console without colour support.
    let console = fmt::layer()
        .with_ansi(crate::console::stderr_supports_color())
        .with_writer(std::io::stderr);

    let file = ngplus_core::paths::log_dir()
        .map_err(|e| e.to_string())
        .and_then(|dir| {
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            Ok(tracing_appender::rolling::daily(dir, "ngplus.log"))
        });

    match file {
        Ok(appender) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            tracing_subscriber::registry()
                .with(filter)
                .with(console)
                .with(fmt::layer().with_ansi(false).with_writer(writer))
                .init();
            Some(guard)
        }
        Err(reason) => {
            tracing_subscriber::registry()
                .with(filter)
                .with(console)
                .init();
            tracing::warn!(%reason, "file logging disabled");
            None
        }
    }
}

/// Sends panics to the log as well as stderr, so crashes in the windowed
/// (no console) release build leave a trace.
pub fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!(%info, "panic");
        default_hook(info);
    }));
}
