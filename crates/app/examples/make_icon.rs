//! Draws the app icon (`assets/logo.svg`: a green rounded square with a
//! dark plus) at the sizes Windows uses and writes `assets/ngplus.ico`.
//!
//! ```text
//! cargo run -p ngplus --example make_icon
//! ```

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::{ExtendedColorType, Rgba, RgbaImage};

const SIZES: [u32; 8] = [16, 20, 24, 32, 40, 48, 64, 256];
const GREEN: [u8; 3] = [0x4A, 0xDE, 0x80];
const DARK: [u8; 3] = [0x06, 0x20, 0x12];
/// Samples per pixel side, for smooth edges.
const SS: u32 = 8;

/// What is at (x, y) in the 256-unit logo: 0 = nothing, 1 = green, 2 = plus.
fn sample(x: f32, y: f32) -> u8 {
    // Rounded square, radius 68.
    let r = 68.0;
    let cx = x.clamp(r, 256.0 - r);
    let cy = y.clamp(r, 256.0 - r);
    if !(0.0..256.0).contains(&x) || !(0.0..256.0).contains(&y) {
        return 0;
    }
    if (x - cx).powi(2) + (y - cy).powi(2) > r * r {
        return 0;
    }
    // Plus: two strokes from 64 to 192, width 30, round caps.
    let half = 15.0;
    let near = |a: f32, b: f32| {
        let along = a.clamp(64.0, 192.0);
        (a - along).powi(2) + (b - 128.0).powi(2) <= half * half
    };
    if near(x, y) || near(y, x) { 2 } else { 1 }
}

fn render(size: u32) -> RgbaImage {
    let mut img = RgbaImage::new(size, size);
    let scale = 256.0 / size as f32;
    for py in 0..size {
        for px in 0..size {
            let (mut green, mut dark) = (0u32, 0u32);
            for sy in 0..SS {
                for sx in 0..SS {
                    let x = (px as f32 + (sx as f32 + 0.5) / SS as f32) * scale;
                    let y = (py as f32 + (sy as f32 + 0.5) / SS as f32) * scale;
                    match sample(x, y) {
                        1 => green += 1,
                        2 => dark += 1,
                        _ => {}
                    }
                }
            }
            let covered = green + dark;
            if covered == 0 {
                continue;
            }
            let mix =
                |i: usize| ((GREEN[i] as u32 * green + DARK[i] as u32 * dark) / covered) as u8;
            let alpha = (covered * 255 / (SS * SS)) as u8;
            img.put_pixel(px, py, Rgba([mix(0), mix(1), mix(2), alpha]));
        }
    }
    img
}

fn main() -> anyhow::Result<()> {
    let frames = SIZES
        .iter()
        .map(|&s| IcoFrame::as_png(render(s).as_raw(), s, s, ExtendedColorType::Rgba8))
        .collect::<Result<Vec<_>, _>>()?;
    let file = std::fs::File::create("assets/ngplus.ico")?;
    IcoEncoder::new(file).encode_images(&frames)?;
    println!("wrote assets/ngplus.ico");
    Ok(())
}
