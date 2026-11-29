//! Core logic for NewGame+.
//!
//! Everything that does real work (backups, restores, tweaks, health checks)
//! lives in this crate. It must never depend on the UI toolkit, so the same
//! code can drive both the Slint app and the command line.

pub mod paths;

/// Display name of the application.
pub const APP_NAME: &str = "NewGame+";

/// Version of the application, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
