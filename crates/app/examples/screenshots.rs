//! Renders every screen of the real app window to PNG files, for the README
//! and for checking layouts against the mockups in `design/`.
//!
//! ```text
//! cargo run -p ngplus --example screenshots [output-dir]
//! ```
//!
//! The default output folder is `docs/screenshots`.

use std::path::PathBuf;
use std::time::Duration;

use slint::ComponentHandle;

slint::include_modules!();

/// (screen, file name, stage of the Before or After screen)
const SCREENS: [(Screen, &str, i32); 9] = [
    (Screen::Home, "home", 0),
    (Screen::BeforeReset, "before-reset", 0),
    (Screen::BeforeReset, "ready-to-reset", 3),
    (Screen::AfterReset, "after-reset", 0),
    (Screen::AfterReset, "after-reset-choose", 1),
    (Screen::Debloat, "debloat-optimize", 0),
    (Screen::Drivers, "drivers", 0),
    (Screen::Health, "pc-health", 0),
    (Screen::Settings, "settings", 0),
];

fn main() -> anyhow::Result<()> {
    let out_dir = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("docs/screenshots"));
    std::fs::create_dir_all(&out_dir)?;

    let ui = AppWindow::new()?;
    ui.global::<AppState>()
        .set_version(format!("v{}", ngplus_core::VERSION).into());
    fill_demo(&ui);
    ui.window().set_size(slint::LogicalSize::new(1200.0, 820.0));
    ui.show()?;

    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let mut index = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(600),
        move || {
            let Some(ui) = weak.upgrade() else { return };
            // Each tick: save the screen shown on the previous tick, then show the next one.
            if index > 0 {
                let (_, name, _) = SCREENS[index - 1];
                let path = out_dir.join(format!("{name}.png"));
                match ui.window().take_snapshot() {
                    Ok(buffer) => {
                        let image = image::RgbaImage::from_raw(
                            buffer.width(),
                            buffer.height(),
                            buffer.as_bytes().to_vec(),
                        )
                        .expect("snapshot buffer has the right size");
                        image.save(&path).expect("failed to save screenshot");
                        println!("saved {}", path.display());
                    }
                    Err(e) => eprintln!("snapshot failed: {e}"),
                }
            }
            if index == SCREENS.len() {
                let _ = slint::quit_event_loop();
                return;
            }
            let (screen, _, stage) = SCREENS[index];
            // Switch away first, so the screen is rebuilt for the new stage.
            ui.set_current_screen(Screen::Home);
            let stage_of = |s: Screen| if screen == s { stage } else { 0 };
            ui.global::<BeforeState>()
                .set_stage(stage_of(Screen::BeforeReset));
            ui.global::<AfterState>()
                .set_stage(stage_of(Screen::AfterReset));
            // Show the Settings update button, but no banner on Home.
            let app = ui.global::<AppState>();
            app.set_update_available(screen == Screen::Settings);
            app.set_update_version("v0.14.0".into());
            ui.set_current_screen(screen);
            index += 1;
        },
    );

    slint::run_event_loop()?;
    Ok(())
}

/// Fills the screens with made-up example data, so the screenshots show
/// something useful. None of this comes from the PC running the example.
fn fill_demo(ui: &AppWindow) {
    use slint::{ModelRc, SharedString, VecModel};
    fn m<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
        ModelRc::new(VecModel::from(v))
    }
    fn s(v: &[&str]) -> ModelRc<SharedString> {
        m(v.iter().map(|x| SharedString::from(*x)).collect())
    }
    fn card(key: &str, title: &str, available: bool) -> CategoryCard {
        CategoryCard {
            key: key.into(),
            title: title.into(),
            available,
            checked: true,
            ..Default::default()
        }
    }

    let app = ui.global::<AppState>();
    app.set_last_backup(r"E:\NewGamePlus · 2 days ago".into());

    let before = ui.global::<BeforeState>();
    before.set_drive_names(s(&["E: · Games · 812 GB free of 1.8 TB"]));
    before.set_drive_index(0);
    before.set_target(r"Saved to E:\NewGamePlus".into());
    let mut apps = card("apps", "Apps", true);
    apps.count = "34 found".into();
    apps.chips = s(&["Steam", "Discord", "Firefox"]);
    apps.more = "+31".into();
    apps.note = "32 via winget · ".into();
    apps.warn = "2 need a manual install".into();
    let mut saves = card("saves", "Game saves", true);
    saves.count = "12 found".into();
    saves.chips = s(&["Elden Ring", "Hades II", "Celeste"]);
    saves.more = "+9".into();
    saves.note = "3.4 GB · found by Ludusavi".into();
    let mut folders = card("folders", "Folders", true);
    folders.count = "3 chosen".into();
    folders.note = "18.2 GB · 9412 files".into();
    let mut settings = card("settings", "Settings", true);
    settings.count = "4 found".into();
    settings.chips = s(&["Dark mode", "File extensions"]);
    settings.more = "+2".into();
    settings.note = "Turned on again after the reset, plus 1 from your profile".into();
    before.set_categories(m(vec![apps, saves, folders, settings]));
    let row = |label: &str, detail: &str| CheckRow {
        id: label.into(),
        label: label.into(),
        detail: detail.into(),
        checked: true,
        enabled: true,
        warn: false,
    };
    before.set_folders(m(vec![
        row("Documents", "4.1 GB · 3210 files"),
        row("Pictures", "12.6 GB · 5980 files"),
        row("Projects", "1.5 GB · 222 files"),
    ]));
    before.set_total(r"Everything goes to E:\NewGamePlus".into());
    before.set_can_continue(true);

    let ready = ui.global::<ReadyState>();
    ready.set_summary(
        r"34 apps, 12 games, 3 folders, 4 settings (21.6 GB), saved to E:\NewGamePlus.".into(),
    );
    ready.set_backup_drive("E:".into());
    ready.set_exe_path(r"E:\NewGamePlus\ngplus.exe".into());
    ready.set_iso_path(r"E:\ISO\Win11_24H2_English_x64.iso".into());
    ready.set_iso_detail("5.4 GB".into());
    ready.set_disk("C: · Example NVMe SSD · 954 GB".into());
    ready.set_usb_drive("F: ESD-USB · 28.9 GB".into());
    ready.set_usb_account("Alex".into());

    let after = ui.global::<AfterState>();
    after.set_backups(m(vec![BackupRow {
        path: r"E:\NewGamePlus".into(),
        summary: "34 apps (2 manual) · 12 games (3.4 GB)".into(),
        when: "2 days ago".into(),
        pc: "GAMING-PC · Windows 11 24H2".into(),
    }]));
    after.set_backup_index(0);
    after.set_source(r"From E:\NewGamePlus · backed up 2 days ago".into());
    let after_card = |key: &str, title: &str, count: &str, note: &str| {
        let mut c = card(key, title, true);
        c.count = count.into();
        c.note = note.into();
        c
    };
    after.set_categories(m(vec![
        after_card(
            "apps",
            "Reinstall apps",
            "32 of 34",
            "Untick apps on the right to skip them.",
        ),
        after_card(
            "saves",
            "Restore game saves",
            "12 games",
            "3.4 GB · put back where each game expects them, by Ludusavi",
        ),
        after_card(
            "folders",
            "Restore folders",
            "3 of 3",
            "18.2 GB · put back where they were; files already there are left alone",
        ),
        after_card(
            "settings",
            "Apply settings",
            "5 settings",
            "Only the ones not on yet are changed. Each one can be undone.",
        ),
        after_card(
            "drivers",
            "Driver suggestions",
            "",
            "Links to the right driver pages for this PC, listed at the end. Nothing is installed.",
        ),
        after_card(
            "debloat",
            "Debloat & optimize",
            "19 changes",
            "8 settings and 11 apps to remove. A restore point is made first; everything can be undone from Debloat & Optimize.",
        ),
    ]));
    after.set_folders(m(vec![
        row("Documents", "4.1 GB · 3210 files"),
        row("Pictures", "12.6 GB · 5980 files"),
        row("Projects", "1.5 GB · 222 files"),
    ]));
    let apps = ["Steam", "Discord", "Firefox", "7-Zip", "VLC media player"];
    after.set_apps(m(apps.iter().map(|a| row(a, "")).collect()));
    after.set_presets(s(&["Light", "Recommended", "Custom"]));

    let opt = |label: &str, detail: &str, checked: bool, admin: bool| OptRow {
        id: label.into(),
        label: label.into(),
        detail: detail.into(),
        checked,
        enabled: !detail.starts_with("already") && !detail.starts_with("left"),
        admin,
        warn: SharedString::new(),
    };
    let group = |title: &str, count: &str, note: &str, rows: Vec<OptRow>| OptGroup {
        title: title.into(),
        count: count.into(),
        note: note.into(),
        rows: m(rows),
    };
    let debloat = ui.global::<DebloatState>();
    debloat.set_groups(m(vec![
        group(
            "Remove apps",
            "6 of 7",
            "Store, App Installer, Windows Security and the Xbox parts games need are protected.",
            vec![
                opt("Microsoft News", "", true, false),
                OptRow {
                    warn: "Not in the Store any more; undo can't bring it back.".into(),
                    ..opt("Solitaire Collection", "", true, false)
                },
                opt("Clipchamp", "", true, false),
                opt("Feedback Hub", "", true, false),
                opt("Copilot", "", true, false),
                opt("Microsoft To Do", "", true, false),
                opt("Outlook (new)", "", false, false),
            ],
        ),
        group(
            "Privacy & ads",
            "5 of 6",
            "On Home and Pro the lowest diagnostic data level is Required; Windows doesn't allow less.",
            vec![
                opt("Turn off the advertising ID", "DisabledByGroupPolicy not set → 1", true, true),
                opt("No tailored experiences", "already on", false, false),
                opt("No web results in Search", "ConnectedSearchUseWeb not set → 0", true, true),
                opt("Required diagnostic data only", "AllowTelemetry not set → 1", true, true),
                opt("Turn off Recall snapshots", "DisableAIDataAnalysis not set → 1", true, false),
                opt("Turn off the telemetry service", "DiagTrack: Automatic → Disabled", false, true),
            ],
        ),
        group(
            "Performance",
            "1 of 2",
            "The power plan is left alone on laptops, to save battery.",
            vec![
                opt("High performance power plan", "Balanced → High performance", true, false),
                opt("No apps in the background", "LetAppsRunInBackground not set → 2", false, true),
            ],
        ),
    ]));
    debloat.set_change_count(12);

    let drivers = ui.global::<DriversState>();
    let hw = |label: &str, value: &str| HwRow {
        label: label.into(),
        value: value.into(),
    };
    drivers.set_hardware(m(vec![
        hw(
            "Graphics",
            "NVIDIA GeForce RTX 4070 · driver from 2026-10-01",
        ),
        hw("Processor", "Intel Core i5-14600K"),
        hw("Motherboard", "MSI PRO Z790-A"),
    ]));
    let sug = |component: &str, title: &str, device: &str, detail: &str, urgent: bool| DriverRow {
        component: component.into(),
        title: title.into(),
        device: device.into(),
        detail: detail.into(),
        url: SharedString::new(),
        urgent,
        app: match title {
            "NVIDIA app" => "XP8CLZL93F5Z4P".into(),
            "Intel Driver & Support Assistant" => "Intel.IntelDriverAndSupportAssistant".into(),
            _ => SharedString::new(),
        },
    };
    drivers.set_suggestions(m(vec![
        sug(
            "First",
            "Windows Update",
            "",
            "Run it first and install everything, including optional driver updates. It handles most drivers on its own.",
            false,
        ),
        sug(
            "Graphics",
            "NVIDIA app",
            "NVIDIA GeForce RTX 4070",
            "Installs the latest GeForce driver and keeps it up to date.",
            false,
        ),
        sug(
            "Chipset",
            "Intel Driver & Support Assistant",
            "Intel Core i5-14600K",
            "Checks Intel chipset, Wi-Fi and Bluetooth drivers.",
            false,
        ),
        sug(
            "Motherboard",
            "MSI support",
            "MSI PRO Z790-A",
            "Search for \"PRO Z790-A\" for audio, network and Wi-Fi drivers.",
            false,
        ),
    ]));
    debloat.set_can_undo(true);

    let app = ui.global::<AppState>();
    app.set_fresh_install("Snapshot 23 days ago".into());
    app.set_health("6 new things".into());
    app.set_health_warn(true);

    let health = ui.global::<HealthState>();
    let hr = |label: &str, detail: &str, action: &str| HealthRow {
        label: label.into(),
        detail: detail.into(),
        action: action.into(),
    };
    let hg = |title: &str, rows: Vec<HealthRow>| HealthGroup {
        title: title.into(),
        count: rows.len().to_string().into(),
        rows: m(rows),
    };
    health.set_has_baseline(true);
    health.set_weekly_on(true);
    health.set_weekly_status("On · checked 2 days ago, 6 findings".into());
    health.set_title("6 new things since your snapshot".into());
    health.set_subtitle("Compared with the snapshot from 2026-11-06, 23 days ago".into());
    health.set_groups(m(vec![
        hg(
            "New startup apps",
            vec![
                hr(
                    "Example Game Launcher",
                    "HKCU Run · starts with Windows",
                    "Disable",
                ),
                hr("Example Chat", "HKCU Run · starts with Windows", "Disable"),
            ],
        ),
        hg(
            "New background services",
            vec![hr(
                "Example Updater Service",
                "Automatic · running",
                "Set to Manual",
            )],
        ),
        hg(
            "New scheduled tasks",
            vec![hr(
                "ExampleUpdateTaskMachineUA",
                r"Scheduled task · \ExampleUpdateTaskMachineUA",
                "Disable",
            )],
        ),
        hg(
            "New programs",
            vec![hr(
                "Example Game Launcher",
                "Example Inc. · 18.2.0",
                "Open uninstaller",
            )],
        ),
    ]));
    health.set_apps_back("Windows Update brought back 1 removed app".into());
    health.set_apps_back_detail("Microsoft News was reinstalled".into());
    health.set_disk_free("61 GB".into());
    health.set_disk_total("free of 234 GB".into());
    health.set_disk_used(0.74);
    let cr = |label: &str, size: &str, checked: bool| CleanRow {
        label: label.into(),
        size: size.into(),
        checked,
        enabled: true,
    };
    health.set_cleanup(m(vec![
        cr("Temp files", "3.1 GB", true),
        cr("DirectX shader cache", "640 MB", true),
        cr("NVIDIA shader cache", "520 MB", true),
    ]));
    health.set_clean_label("Free 4.3 GB".into());
    health.set_clean_enabled(true);
    health.set_history(m(vec![HistoryRow {
        what: "Example Toolbar won't start with Windows".into(),
        when: "5 days ago".into(),
    }]));

    let settings = ui.global::<SettingsState>();
    settings.set_prereleases(true);
    settings.set_update_status("v0.14.0 is available.".into());
    settings.set_notes_title("What's new".into());
    settings.set_notes("Added: the weekly PC Health check.".into());
    let pr = |name: &str, place: &str, active: bool| ProfileRow {
        name: name.into(),
        place: place.into(),
        active,
    };
    settings.set_profiles(m(vec![
        pr("Default", "Built in", true),
        pr("Gaming", "Built in", false),
    ]));
    let cr = |name: &str, what: &str| CreditRow {
        name: name.into(),
        what: what.into(),
        url: SharedString::new(),
    };
    settings.set_credits(m(vec![
        cr("Slint", "The user interface toolkit (royalty-free license)"),
        cr(
            "Ludusavi",
            "Finds and backs up game saves, by mtkennerly (MIT)",
        ),
        cr(
            "Windows Package Manager",
            "winget, which reinstalls your apps (Microsoft, MIT)",
        ),
        cr(
            "Inter",
            "Body font by Rasmus Andersson (SIL Open Font License)",
        ),
        cr(
            "Space Grotesk",
            "Heading font by Florian Karsten (SIL Open Font License)",
        ),
        cr(
            "Rust",
            "The language, and the open-source crates listed in Cargo.lock",
        ),
    ]));
}
