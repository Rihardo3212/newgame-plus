//! Settings and About, plus the in-app updater (PLAN.md 5.10): the daily
//! check at startup, the banner on Home and the update itself.

use std::cell::RefCell;

use ngplus_core::profile::{self, ProfileEntry};
use ngplus_core::settings::Settings;
use ngplus_core::update::{self, Release};
use slint::{ComponentHandle, SharedString};

use super::jobrun;
use super::util::model;
use crate::{AppState, AppWindow, CreditRow, ProfileRow, Screen, SettingsState};

thread_local! {
    /// The newer release found by the last check.
    static PENDING: RefCell<Option<Release>> = const { RefCell::new(None) };
    static PROFILES: RefCell<Vec<ProfileEntry>> = const { RefCell::new(Vec::new()) };
}

const CREDITS: [(&str, &str, &str); 6] = [
    (
        "Slint",
        "The user interface toolkit (royalty-free license)",
        "https://slint.dev",
    ),
    (
        "Ludusavi",
        "Finds and backs up game saves, by mtkennerly (MIT)",
        "https://github.com/mtkennerly/ludusavi",
    ),
    (
        "Windows Package Manager",
        "winget, which reinstalls your apps (Microsoft, MIT)",
        "https://github.com/microsoft/winget-cli",
    ),
    (
        "Inter",
        "Body font by Rasmus Andersson (SIL Open Font License)",
        "https://rsms.me/inter/",
    ),
    (
        "Space Grotesk",
        "Heading font by Florian Karsten (SIL Open Font License)",
        "https://github.com/floriankarsten/space-grotesk",
    ),
    (
        "Rust",
        "The language, and the open-source crates listed in Cargo.lock",
        "https://www.rust-lang.org",
    ),
];

pub fn init(ui: &AppWindow) {
    let state = ui.global::<SettingsState>();
    state.set_credits(model(
        CREDITS
            .iter()
            .map(|(name, what, url)| CreditRow {
                name: (*name).into(),
                what: (*what).into(),
                url: (*url).into(),
            })
            .collect(),
    ));
    state.on_open(|url| super::open_url(&url));
    state.on_open_logs(|| {
        if let Ok(dir) = ngplus_core::paths::log_dir() {
            super::open_url(&dir.display().to_string());
        }
    });

    let weak = ui.as_weak();
    state.on_set_auto_check(move |on| {
        let mut s = Settings::load();
        s.check_for_updates = on;
        save(&s);
        if let Some(ui) = weak.upgrade() {
            ui.global::<SettingsState>().set_auto_check(on);
        }
    });

    let weak = ui.as_weak();
    state.on_set_prereleases(move |on| {
        let mut s = Settings::load();
        s.include_prereleases = Some(on);
        save(&s);
        if let Some(ui) = weak.upgrade() {
            ui.global::<SettingsState>().set_prereleases(on);
        }
    });

    let weak = ui.as_weak();
    state.on_check_now(move || {
        if let Some(ui) = weak.upgrade() {
            check(&ui, true);
        }
    });

    let weak = ui.as_weak();
    state.on_choose_profile(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let Some(entry) = PROFILES.with(|p| p.borrow().get(i as usize).cloned()) else {
            return;
        };
        let mut s = Settings::load();
        s.select_profile(&entry);
        save(&s);
        tracing::info!(profile = entry.profile.name, "profile selected");
        fill_profiles(&ui, format!("Now using {}.", entry.profile.name));
        super::refresh_home(&ui);
    });

    let weak = ui.as_weak();
    state.on_import_profile(move || {
        let weak = weak.clone();
        std::thread::spawn(move || {
            let Some(file) = rfd::FileDialog::new()
                .set_title("Import a NewGame+ profile")
                .add_filter("Profile", &["toml"])
                .pick_file()
            else {
                return;
            };
            let problems = profile::Profile::load(&file)
                .map(|p| p.check())
                .unwrap_or_default();
            let message = match profile::import_profile(&file) {
                Ok(path) => {
                    let mut text = format!(
                        "Imported as {}. Click Use to switch to it.",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    );
                    if !problems.is_empty() {
                        text.push_str(&format!(" Skipped when it runs: {}.", problems.join("; ")));
                    }
                    text
                }
                Err(e) => format!("That file isn't a profile NewGame+ can read: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |ui| fill_profiles(&ui, message));
        });
    });

    let weak = ui.as_weak();
    state.on_export_profile(move || {
        let weak = weak.clone();
        let active = Settings::load().load_profile();
        std::thread::spawn(move || {
            let name: String = active
                .name
                .chars()
                .map(|c| if c.is_alphanumeric() { c } else { '-' })
                .collect();
            // The Save dialog asks before replacing an existing file.
            let Some(file) = rfd::FileDialog::new()
                .set_title("Export the profile")
                .add_filter("Profile", &["toml"])
                .set_file_name(format!("{name}.toml"))
                .save_file()
            else {
                return;
            };
            let message = match profile::export_profile(&active, &file) {
                Ok(()) => format!("Saved {} to {}.", active.name, file.display()),
                Err(e) => format!("Couldn't save the profile: {e}"),
            };
            let _ = weak.upgrade_in_event_loop(move |ui| fill_profiles(&ui, message));
        });
    });

    let app = ui.global::<AppState>();
    let weak = ui.as_weak();
    app.on_show_notes(move || {
        if let Some(ui) = weak.upgrade() {
            ui.set_current_screen(Screen::Settings);
        }
    });
    let weak = ui.as_weak();
    app.on_update_now(move || {
        if let Some(ui) = weak.upgrade() {
            update_now(&ui);
        }
    });
}

fn save(s: &Settings) {
    if let Err(e) = s.save() {
        tracing::warn!(%e, "could not save settings");
    }
}

pub fn on_enter(ui: &AppWindow) {
    let s = Settings::load();
    let state = ui.global::<SettingsState>();
    state.set_auto_check(s.check_for_updates);
    state.set_prereleases(s.wants_prereleases());
    if state.get_update_status().is_empty() {
        state.set_update_status(
            match s
                .last_update_check
                .as_deref()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
            {
                Some(t) => format!("Last checked {}", ngplus_core::backup_dir::ago(t)),
                None => "Not checked yet".to_string(),
            }
            .into(),
        );
    }
    fill_profiles(ui, String::new());
}

fn fill_profiles(ui: &AppWindow, message: String) {
    let entries = profile::list_profiles();
    let active = Settings::load().load_profile();
    let rows = entries
        .iter()
        .map(|e| ProfileRow {
            name: e.profile.name.as_str().into(),
            place: match &e.path {
                Some(p) => p
                    .parent()
                    .map(|d| ngplus_core::paths::contract_env(&d.display().to_string()))
                    .unwrap_or_default()
                    .into(),
                None => "Built in".into(),
            },
            active: e.profile.name == active.name,
        })
        .collect();
    PROFILES.with(|p| *p.borrow_mut() = entries);
    let state = ui.global::<SettingsState>();
    state.set_profiles(model(rows));
    state.set_profile_status(message.into());
}

/// The startup check: at most once a day, silent when offline.
pub fn check_at_startup(ui: &AppWindow) {
    check(ui, false);
}

fn check(ui: &AppWindow, force: bool) {
    let state = ui.global::<SettingsState>();
    if state.get_checking() {
        return;
    }
    if force {
        state.set_checking(true);
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut settings = Settings::load();
        let result = update::check(&mut settings, force).map_err(|e| e.to_string());
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let state = ui.global::<SettingsState>();
            state.set_checking(false);
            match result {
                Ok(Some(release)) => {
                    tracing::info!(tag = release.tag_name, "update available");
                    state.set_update_status(
                        format!(
                            "{} is available. Update from the banner on Home.",
                            release.tag_name
                        )
                        .into(),
                    );
                    show_available(&ui, release);
                }
                Ok(None) if force => {
                    state.set_update_status("You have the newest version.".into());
                }
                Ok(None) => {}
                Err(e) => {
                    // Offline or GitHub unreachable: never a problem at startup.
                    tracing::info!(%e, "update check skipped");
                    if force {
                        state.set_update_status(format!("Couldn't check: {e}").into());
                    }
                }
            }
        });
    });
}

fn show_available(ui: &AppWindow, release: Release) {
    let app = ui.global::<AppState>();
    app.set_update_available(true);
    app.set_update_version(release.tag_name.as_str().into());
    app.set_update_notes(release.notes().into());
    app.set_update_status(SharedString::new());
    let state = ui.global::<SettingsState>();
    state.set_notes_title(format!("What's new in {}", release.tag_name).into());
    state.set_notes(release.notes().into());
    PENDING.with(|p| *p.borrow_mut() = Some(release));
}

fn update_now(ui: &AppWindow) {
    let app = ui.global::<AppState>();
    if jobrun::is_running(ui) {
        app.set_update_status("Finish the running job first.".into());
        return;
    }
    let Some(release) = PENDING.with(|p| p.borrow().clone()) else {
        return;
    };
    app.set_update_busy(true);
    app.set_update_status(format!("Downloading {}…", release.tag_name).into());
    let screen = screen_key(ui.get_current_screen()).to_string();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let progress_weak = weak.clone();
        let tag = release.tag_name.clone();
        let mut shown = 0;
        let result = update::download_dir()
            .and_then(|dir| {
                update::download(&release, &dir, |done, total| {
                    let pct = (done * 100).checked_div(total).unwrap_or(0);
                    if pct >= shown + 5 {
                        shown = pct;
                        let text = format!("Downloading {tag}… {pct}%");
                        let _ = progress_weak.upgrade_in_event_loop(move |ui| {
                            ui.global::<AppState>().set_update_status(text.into());
                        });
                    }
                })
            })
            .and_then(|exe| update::install(&exe));
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let app = ui.global::<AppState>();
            match result {
                Ok(()) => {
                    tracing::info!(tag = release.tag_name, "updated; restarting");
                    app.set_update_status("Updated. Restarting…".into());
                    match update::restart(&["--open".to_string(), screen]) {
                        Ok(()) => {
                            let _ = slint::quit_event_loop();
                        }
                        Err(e) => {
                            app.set_update_busy(false);
                            app.set_update_available(false);
                            app.set_update_status(
                                format!("Updated. Start NewGame+ again to use it ({e}).").into(),
                            );
                        }
                    }
                }
                Err(e) => {
                    tracing::warn!(%e, "update failed");
                    app.set_update_busy(false);
                    app.set_update_status(
                        format!(
                            "Update failed, nothing was changed: {e}. You can get it from the Releases page."
                        )
                        .into(),
                    );
                }
            }
        });
    });
}

pub fn screen_key(screen: Screen) -> &'static str {
    match screen {
        Screen::Home => "home",
        Screen::BeforeReset => "before-reset",
        Screen::AfterReset => "after-reset",
        Screen::Debloat => "debloat",
        Screen::Drivers => "drivers",
        Screen::Health => "health",
        Screen::Settings => "settings",
    }
}

pub fn screen_from_key(key: &str) -> Option<Screen> {
    [
        Screen::Home,
        Screen::BeforeReset,
        Screen::AfterReset,
        Screen::Debloat,
        Screen::Drivers,
        Screen::Health,
        Screen::Settings,
    ]
    .into_iter()
    .find(|s| screen_key(*s) == key)
}
