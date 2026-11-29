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

const SCREENS: [(Screen, &str); 5] = [
    (Screen::Home, "home"),
    (Screen::BeforeReset, "before-reset"),
    (Screen::AfterReset, "after-reset"),
    (Screen::Debloat, "debloat-optimize"),
    (Screen::Health, "pc-health"),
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
                let (_, name) = SCREENS[index - 1];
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
            ui.set_current_screen(SCREENS[index].0);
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
    before.set_categories(m(vec![
        apps,
        saves,
        card("folders", "Folders", false),
        card("settings", "Settings", false),
    ]));
    before.set_total(r"Everything goes to E:\NewGamePlus".into());
    before.set_can_continue(true);

    let after = ui.global::<AfterState>();
    after.set_backups(m(vec![BackupRow {
        path: r"E:\NewGamePlus".into(),
        summary: "34 apps (2 manual) · 12 games (3.4 GB)".into(),
        when: "2 days ago".into(),
        pc: "GAMING-PC · Windows 11 24H2".into(),
    }]));
    after.set_backup_index(0);
}
