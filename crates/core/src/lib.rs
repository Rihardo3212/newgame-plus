//! Core logic for NewGame+.
//!
//! Everything that does real work (backups, restores, tweaks, health checks)
//! lives in this crate. It must never depend on the UI toolkit, so the same
//! code can drive both the Slint app and the command line.

pub mod apps;
pub mod backup_dir;
pub mod debloat;
pub mod drivers;
pub mod elevate;
pub mod elevate_pipe;
pub mod error;
pub mod folders;
pub mod hardware;
pub mod health;
pub mod host;
pub mod job;
pub mod launchers;
pub mod optimize;
pub mod paths;
pub mod plan;
pub mod process;
pub mod profile;
pub mod registry;
pub mod reset_guide;
pub mod restore_point;
pub mod saves;
pub mod schedule;
pub mod settings;
pub mod system;
pub mod tweaks;
pub mod update;
pub mod usb;

pub use error::{Error, Result};

/// Display name of the application.
pub const APP_NAME: &str = "NewGame+";

/// Version of the application, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// GitHub repository the app is published from.
pub const REPO_OWNER: &str = "Rihardo3212";
pub const REPO_NAME: &str = "newgame-plus";
