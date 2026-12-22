// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The little map in the viewer: OpenStreetMap's tiles around a photo's place, drawn in the dark
//! look. Tiles are kept on disk (OpenStreetMap asks apps to, and not to fetch the same one again
//! and again); the map data is © OpenStreetMap contributors, which the map always says.

use std::path::PathBuf;
use std::time::{Duration, SystemTime};

use image::{Rgba, RgbaImage, imageops};

const TILE: u32 = 256;
const SERVER: &str = "https://tile.openstreetmap.org";
const AGENT: &str = concat!("DriveDeck-Photos/", env!("CARGO_PKG_VERSION"));
/// A kept tile is fetched again after this long.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);

fn cache_dir() -> PathBuf {
    drivedeck_core::core::cache_home().join("drivedeck-photos/tiles")
}

/// Where a place falls on the map at zoom `z`, in tile units.
pub fn tile_xy(lat: f64, lon: f64, z: u32) -> (f64, f64) {
    let n = f64::from(1u32 << z);
    let lat = lat.clamp(-85.0511, 85.0511).to_radians();
    let x = (lon + 180.0) / 360.0 * n;
    let y = (1.0 - (lat.tan() + 1.0 / lat.cos()).ln() / std::f64::consts::PI) / 2.0 * n;
    (x, y)
}

fn tile(z: u32, x: i64, y: i64) -> Option<RgbaImage> {
    let n = 1i64 << z;
    if !(0..n).contains(&y) {
        return None;
    }
    let x = x.rem_euclid(n);
    let file = cache_dir().join(format!("{z}/{x}/{y}.png"));
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < KEEP);
    if !fresh && crate::settings::online() {
        let url = format!("{SERVER}/{z}/{x}/{y}.png");
        let got = ureq::get(&url)
            .config()
            .timeout_global(Some(std::time::Duration::from_secs(20)))
            .build()
            .header("User-Agent", AGENT)
            .call()
            .ok()
            .and_then(|mut r| r.body_mut().with_config().limit(2 << 20).read_to_vec().ok());
        if let Some(bytes) = got {
            if let Some(dir) = file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let tmp = file.with_extension("part");
            if std::fs::write(&tmp, &bytes).is_ok() {
                let _ = std::fs::rename(&tmp, &file);
            }
        }
        // (offline: an older kept tile is still better than none)
    }
    image::open(&file).ok().map(|i| i.to_rgba8())
}

/// A `w` × `h` map centred on the place, darkened to sit in the glass. None when no tile could
/// be had (offline, never fetched).
pub fn render(lat: f64, lon: f64, z: u32, w: u32, h: u32) -> Option<RgbaImage> {
    let (cx, cy) = tile_xy(lat, lon, z);
    let (px, py) = (cx * f64::from(TILE), cy * f64::from(TILE));
    let (left, top) = (px - f64::from(w) / 2.0, py - f64::from(h) / 2.0);
    let mut out = RgbaImage::from_pixel(w, h, Rgba([20, 22, 26, 255]));
    let mut any = false;
    let (tx0, ty0) = (
        (left / f64::from(TILE)).floor() as i64,
        (top / f64::from(TILE)).floor() as i64,
    );
    let (tx1, ty1) = (
        ((left + f64::from(w)) / f64::from(TILE)).floor() as i64,
        ((top + f64::from(h)) / f64::from(TILE)).floor() as i64,
    );
    for ty in ty0..=ty1 {
        for tx in tx0..=tx1 {
            if let Some(t) = tile(z, tx, ty) {
                let (ox, oy) = (
                    (tx as f64 * f64::from(TILE) - left) as i64,
                    (ty as f64 * f64::from(TILE) - top) as i64,
                );
                imageops::overlay(&mut out, &t, ox, oy);
                any = true;
            }
        }
    }
    if !any {
        return None;
    }
    // the dark look: OpenStreetMap's light map turned down and cooled, so it doesn't glare
    for p in out.pixels_mut() {
        let [r, g, b, a] = p.0;
        let l = 0.30 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b);
        let dark = 255.0 - l; // (light land becomes dark, roads light)
        let mix =
            |c: u8, tint: f32| ((dark * 0.62 + f32::from(c) * 0.16 + tint).clamp(0.0, 255.0)) as u8;
        *p = Rgba([mix(r, 4.0), mix(g, 10.0), mix(b, 16.0), a]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn places_land_on_the_right_tile() {
        // (0, 0) is the middle of the world; zoom 0 is one tile
        let (x, y) = tile_xy(0.0, 0.0, 0);
        assert!((x - 0.5).abs() < 1e-9 && (y - 0.5).abs() < 1e-9);
        // a known place: Auckland at zoom 10 is in tile 1009, 624
        let (x, y) = tile_xy(-36.85, 174.76, 10);
        assert_eq!((x as i64, y as i64), (1009, 624));
        assert!(
            tile(3, 0, -1).is_none() && tile(3, 0, 8).is_none(),
            "off the map: nothing fetched"
        );
    }
}
