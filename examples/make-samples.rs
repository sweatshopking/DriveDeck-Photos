// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Makes a folder of 72 made-up photos to try Photos with, in several formats and folders, over eight months:
//! `cargo run --example make-samples -- <new folder>`. It never writes into a folder that's there. (With more in them, like faces
//! and places, but only on Linux: tools/make-photo-library.py.)
use image::{Rgb, RgbImage};
use std::time::{Duration, SystemTime};
fn picture(n: u32, w: u32, h: u32) -> RgbImage {
    let f = |v: f32| (v.clamp(0.0, 1.0) * 255.0) as u8;
    let (hue, line) = (
        (n * 47 % 360) as f32 / 57.3,
        0.45 + (n * 13 % 30) as f32 / 100.0,
    );
    let (sx, sy) = (
        0.15 + (n * 29 % 70) as f32 / 100.0,
        0.12 + (n * 17 % 20) as f32 / 100.0,
    );
    RgbImage::from_fn(w, h, |x, y| {
        let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
        let hill =
            line + 0.07 * (u * 9.0 + n as f32).sin() + 0.03 * (u * 31.0 + n as f32 * 2.0).sin();
        if v < hill {
            let d = ((u - sx).powi(2) * 2.0 + (v - sy).powi(2)).sqrt();
            let s = if d < 0.05 {
                1.0
            } else {
                (0.10 / d).min(0.6) * 0.6
            };
            Rgb([
                f(0.35 + 0.35 * hue.sin() + v * 0.5 + s),
                f(0.45 + 0.2 * (hue + 2.0).sin() + v * 0.4 + s),
                f(0.75 + 0.2 * (hue + 4.0).sin() + s * 0.5),
            ])
        } else {
            let k = (v - hill) * 1.4;
            let g = ((x * 7919 + y * 104729 + n) % 17) as f32 / 400.0;
            Rgb([
                f(0.18 + 0.15 * hue.cos() + g - k * 0.1),
                f(0.42 - k * 0.3 + g),
                f(0.16 + 0.1 * hue.sin() + g),
            ])
        }
    })
}
fn main() {
    let to = std::path::PathBuf::from(std::env::args().nth(1).expect("where to"));
    std::fs::create_dir(&to).expect("a new folder");
    let dirs = [
        "",
        "Ferien Zürich",
        "Ferien Zürich/Tag 2",
        "日本 2026",
        "Camera",
        "Été 50%",
    ];
    let now = SystemTime::now();
    for n in 0..72u32 {
        let dir = to.join(dirs[(n % 6) as usize]);
        std::fs::create_dir_all(&dir).unwrap();
        let (w, h) = [(1600, 1067), (1067, 1600), (1600, 900), (1200, 1200)][(n % 4) as usize];
        let ext = [
            "jpg", "jpg", "jpg", "jpg", "png", "webp", "tif", "jpeg", "gif", "bmp",
        ][(n % 10) as usize];
        let f = dir.join(format!("Bild {n:03}.{ext}"));
        let img = if ext == "gif" {
            picture(n, w / 4, h / 4)
        } else {
            picture(n, w, h)
        };
        img.save(&f).unwrap();
        let when =
            now - Duration::from_secs(u64::from(n / 3) * 86400 * 11 + u64::from(n % 3) * 3600);
        std::fs::File::options()
            .write(true)
            .open(&f)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    println!("72 photos in {}", to.display());
}
