//! "Ready to reset": shown after a backup. Helps reinstall Windows (ISO,
//! Reset this PC or USB) without doing it for the user.

use std::cell::RefCell;
use std::path::PathBuf;

use ngplus_core::backup_dir::BackupDir;
use ngplus_core::paths::format_bytes;
use ngplus_core::reset_guide::{self, IsoFile, MountedIso};
use ngplus_core::system::DriveKind;
use slint::{ComponentHandle, SharedString};

use super::open_url;
use crate::{AppWindow, ReadyState};

#[derive(Default)]
struct Ready {
    backup: Option<BackupDir>,
    iso: Option<PathBuf>,
    mounted: Option<MountedIso>,
}

thread_local! {
    static STATE: RefCell<Ready> = RefCell::new(Ready::default());
}

fn with<R>(f: impl FnOnce(&mut Ready) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

pub fn init(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let links = reset_guide::links();

    let download = links.windows_download.clone();
    state.on_open_download(move || open_url(&download));
    let recovery = links.recovery_settings.clone();
    state.on_open_recovery(move || open_url(&recovery));

    let weak = ui.as_weak();
    state.on_browse_iso(move || {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title("Choose a Windows ISO")
                .add_filter("Disk image", &["iso"])
                .pick_file();
            let Some(path) = picked else { return };
            let _ = weak.upgrade_in_event_loop(move |ui| {
                let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                set_iso(
                    &ui,
                    Some(IsoFile {
                        path,
                        size,
                        modified: None,
                    }),
                );
            });
        });
    });

    let weak = ui.as_weak();
    state.on_mount_or_start(move || {
        if let Some(ui) = weak.upgrade() {
            mount_or_start(&ui);
        }
    });
}

/// Fills the screen for a finished backup and looks for ISOs and the
/// Windows disk in the background.
pub fn enter(ui: &AppWindow, backup: BackupDir) {
    let state = ui.global::<ReadyState>();
    let manifest = backup.read_manifest().ok();
    let contents = manifest
        .as_ref()
        .map(|m| m.contents_summary())
        .unwrap_or_default();
    let bytes = manifest.as_ref().map(|m| m.total_bytes()).unwrap_or(0);
    let size = if bytes > 0 {
        format!(" ({})", format_bytes(bytes))
    } else {
        String::new()
    };
    state.set_summary(format!("{contents}{size}, saved to {}.", backup.root().display()).into());
    state.set_backup_drive(
        ngplus_core::paths::drive_of(backup.root())
            .unwrap_or_default()
            .into(),
    );
    state.set_exe_path(
        backup
            .root()
            .join("ngplus.exe")
            .display()
            .to_string()
            .into(),
    );
    state.set_iso_error(SharedString::new());
    state.set_iso_busy(false);
    state.set_disk("Finding the Windows drive…".into());
    with(|s| {
        s.backup = Some(backup.clone());
        s.iso = None;
        s.mounted = None;
    });
    set_iso(ui, None);
    state.set_searching(true);

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let disk = match reset_guide::system_disk() {
            Ok(d) => d.describe(),
            Err(e) => {
                tracing::warn!(%e, "system disk");
                format!(
                    "{} (the drive Windows is on)",
                    ngplus_core::paths::windows_drive()
                )
            }
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_disk(disk.into());
        });
    });

    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Only local and USB drives; network drives can be slow.
        let letters: Vec<String> = ngplus_core::system::list_drives()
            .unwrap_or_default()
            .into_iter()
            .filter(|d| matches!(d.kind, DriveKind::Local | DriveKind::Removable))
            .map(|d| d.letter)
            .collect();
        let isos = reset_guide::find_isos(Some(&backup), &letters);
        tracing::info!(found = isos.len(), "ISO search");
        let _ = weak.upgrade_in_event_loop(move |ui| {
            ui.global::<ReadyState>().set_searching(false);
            // Keep an ISO the user picked with Browse meanwhile.
            if with(|s| s.iso.is_none()) {
                set_iso(&ui, isos.into_iter().next());
            }
        });
    });
}

fn set_iso(ui: &AppWindow, iso: Option<IsoFile>) {
    let state = ui.global::<ReadyState>();
    state.set_iso_mounted(false);
    state.set_iso_error(SharedString::new());
    match iso {
        Some(iso) => {
            state.set_iso_path(iso.path.display().to_string().into());
            let hint = if iso.looks_like_windows() {
                ""
            } else {
                " · the name doesn't say Windows; it's checked before setup starts"
            };
            state.set_iso_detail(format!("{}{hint}", format_bytes(iso.size)).into());
            with(|s| {
                s.iso = Some(iso.path);
                s.mounted = None;
            });
        }
        None => {
            state.set_iso_path(SharedString::new());
            state.set_iso_detail(SharedString::new());
            with(|s| {
                s.iso = None;
                s.mounted = None;
            });
        }
    }
}

/// First click: mounts the ISO (read-only), checks it is Windows 11 setup,
/// then starts setup. Later clicks start setup again.
fn mount_or_start(ui: &AppWindow) {
    let state = ui.global::<ReadyState>();
    let (iso, mounted) = with(|s| (s.iso.clone(), s.mounted.clone()));
    let Some(iso) = iso else { return };
    state.set_iso_busy(true);
    state.set_iso_error(SharedString::new());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| {
            let mounted = match mounted {
                Some(m) => m,
                None => reset_guide::mount_iso(&iso)?,
            };
            tracing::info!(iso = %iso.display(), drive = mounted.drive, version = mounted.version, "ISO mounted");
            if mounted.build.is_some_and(|b| b < 22000) {
                return Ok((mounted, false));
            }
            reset_guide::start_setup(&mounted)?;
            tracing::info!("Windows setup started");
            Ok::<_, ngplus_core::error::Error>((mounted, true))
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<ReadyState>();
            state.set_iso_busy(false);
            match result {
                Ok((mounted, started)) => {
                    state.set_iso_mounted(true);
                    state.set_iso_detail(
                        format!("{} · mounted as {}", mounted.describe(), mounted.drive).into(),
                    );
                    if !started {
                        state.set_iso_error(
                            "This ISO is an older Windows. Download Windows 11 instead.".into(),
                        );
                    }
                    with(|s| s.mounted = Some(mounted));
                }
                Err(e) => {
                    tracing::warn!(%e, "ISO");
                    state.set_iso_error(e.to_string().into());
                }
            }
        });
    });
}
