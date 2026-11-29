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
    ui.set_version(format!("v{}", ngplus_core::VERSION).into());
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
