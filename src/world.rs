// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The map inside the app: the whole world at Natural Earth's finest detail (1:10 million, public
//! domain), drawn here, so nobody is told where a photo was taken. Coasts, lakes, rivers, towns,
//! main roads and borders; not streets. tools/make-map.py makes the file and describes it.

use std::io::Read;

use image::RgbaImage;
use tiny_skia::{
    Color, FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform,
};

use crate::places::Places;

static WORLD: &[u8] = include_bytes!("../data/map.ddp");
const HEAD: usize = 16;
const ENTRY: usize = 12;
/// Degrees along a cell's side.
const CELL: f64 = 5.0;
const KM_PER_DEGREE: f64 = 111.2;

/// The colours, darkest first: water, land, built-up, lakes; then the lines' (with their widths).
const SEA: [u8; 4] = [16, 22, 30, 255];
const AREAS: [[u8; 4]; 3] = [[38, 42, 48, 255], [58, 60, 64, 255], SEA];
const LINES: [([u8; 4], f32); 4] = [
    ([44, 74, 98, 255], 1.6),
    ([98, 94, 82, 255], 1.8),
    ([90, 98, 110, 150], 1.4),
    ([150, 160, 174, 220], 2.0),
];

/// A town's name, where it goes on the map (its dot).
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    pub x: f32,
    pub y: f32,
    pub name: String,
}

/// What a map shows: its middle, and how far across.
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub lat: f64,
    pub lon: f64,
    pub km: f64,
    pub w: u32,
    pub h: u32,
}

impl View {
    /// Pixels per degree, along and up. (True to shape at the middle, which is what a map this
    /// small needs; near the poles a degree along is kept from vanishing.)
    fn scale(&self) -> (f64, f64) {
        let up = f64::from(self.w) / self.km * KM_PER_DEGREE;
        (up * self.lat.to_radians().cos().max(0.05), up)
    }

    /// Half the map, in degrees along and up.
    fn half(&self) -> (f64, f64) {
        let (sx, sy) = self.scale();
        (
            (f64::from(self.w) / 2.0 / sx).min(180.0),
            f64::from(self.h) / 2.0 / sy,
        )
    }

    fn point(&self, lat: f64, lon: f64) -> (f32, f32) {
        let (sx, sy) = self.scale();
        (
            (f64::from(self.w) / 2.0 + (lon - self.lon) * sx) as f32,
            (f64::from(self.h) / 2.0 - (lat - self.lat) * sy) as f32,
        )
    }
}

/// A layer's number, and points as longitude and latitude.
type Shape = (u8, Vec<(f64, f64)>);

/// One cell's shapes.
fn cell(row: i16, col: i16) -> Option<Vec<Shape>> {
    let count = u32::from_le_bytes(WORLD.get(8..12)?.try_into().ok()?) as usize;
    let blocks = HEAD + count * ENTRY;
    let index = WORLD.get(HEAD..blocks)?.as_chunks::<ENTRY>().0;
    let key = |e: &[u8; ENTRY]| {
        (
            i16::from_le_bytes([e[0], e[1]]),
            i16::from_le_bytes([e[2], e[3]]),
        )
    };
    let e = &index[index.binary_search_by_key(&(row, col), key).ok()?];
    let n = |i: usize| u32::from_le_bytes(e[i..i + 4].try_into().unwrap()) as usize;
    let mut b = Vec::new();
    flate2::read::ZlibDecoder::new(WORLD.get(blocks + n(4)..blocks + n(4) + n(8))?)
        .read_to_end(&mut b)
        .ok()?;
    let mut at = 0;
    let number = |at: &mut usize| {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let c = *b.get(*at)?;
            *at += 1;
            v |= u64::from(c & 127) << shift;
            shift += 7;
            if c < 128 || shift > 56 {
                return Some(v);
            }
        }
    };
    let mut out = Vec::new();
    while at < b.len() {
        let layer = b[at];
        at += 1;
        let points = number(&mut at)?;
        let (mut x, mut y) = (0i64, 0i64);
        let mut path = Vec::new();
        for _ in 0..points {
            // (zigzag: small numbers either side of nothing stay small)
            let mut signed = || number(&mut at).map(|v| (v >> 1) as i64 ^ -((v & 1) as i64));
            x += signed()?;
            y += signed()?;
            path.push((x as f64 / 1e4, y as f64 / 1e4));
        }
        out.push((layer, path));
    }
    Some(out)
}

/// The map around a place. None without a real one.
pub fn render(v: View) -> Option<RgbaImage> {
    if !v.lat.is_finite() || !v.lon.is_finite() || v.lat.abs() > 90.0 || v.lon.abs() > 180.0 {
        return None;
    }
    let mut paths: [PathBuilder; 7] = std::array::from_fn(|_| PathBuilder::new());
    let (hx, hy) = v.half();
    let cells = |a: f64, b: f64| (a / CELL).floor() as i32..=(b / CELL).floor() as i32;
    for row in cells(v.lat - hy, v.lat + hy) {
        for col in cells(v.lon - hx, v.lon + hx) {
            // (over the date line: the cells of the other side, moved here)
            let real = (col + 36).rem_euclid(72) - 36;
            let moved = f64::from(col - real) * CELL;
            let Ok(r) = i16::try_from(row) else { continue };
            for (layer, points) in cell(r, real as i16).unwrap_or_default() {
                let Some(p) = paths.get_mut(usize::from(layer)) else {
                    continue;
                };
                for (i, &(lon, lat)) in points.iter().enumerate() {
                    let (x, y) = v.point(lat, lon + moved);
                    if i == 0 {
                        p.move_to(x, y)
                    } else {
                        p.line_to(x, y)
                    }
                }
                if layer < 3 {
                    p.close();
                }
            }
        }
    }
    let mut out = Pixmap::new(v.w, v.h)?;
    let colour = |c: [u8; 4]| Color::from_rgba8(c[0], c[1], c[2], c[3]);
    out.fill(colour(SEA));
    let mut paint = Paint {
        anti_alias: true,
        ..Default::default()
    };
    // (far out, lines this close together would be a smear: thinner)
    let thin = (400.0 / v.km).sqrt().clamp(0.4, 1.0) as f32;
    for (layer, path) in paths.into_iter().enumerate() {
        let Some(path) = path.finish() else { continue };
        if let Some(&c) = AREAS.get(layer) {
            paint.set_color(colour(c));
            // (every cell's piece in one path: no seams where they meet)
            out.fill_path(
                &path,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        } else {
            let (c, width) = LINES[layer - AREAS.len()];
            paint.set_color(colour(c));
            let stroke = Stroke {
                width: width * thin,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            };
            out.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    }
    // (opaque all over, so its premultiplied colours are plain ones)
    RgbaImage::from_raw(v.w, v.h, out.take())
}

/// The biggest towns' names that fit without touching each other or the photo's own dot.
pub fn labels(places: &mut Places, v: View) -> Vec<Label> {
    let (hx, hy) = v.half();
    let far = hx * v.lat.to_radians().cos().max(0.05) * KM_PER_DEGREE;
    let mut towns = places.towns_near(v.lat, v.lon, far.hypot(hy * KM_PER_DEGREE));
    towns.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| a.0.cmp(&b.0)));
    let (w, h) = (v.w as f32, v.h as f32);
    // (twice the size it's shown at: letters of about 11 by 26)
    let size = |name: &str| (name.chars().count() as f32 * 11.0 + 14.0, 26.0);
    // (kept free: the photo's dot, and the buttons in the top corners)
    let mut taken = vec![
        (w / 2.0 - 16.0, h / 2.0 - 16.0, 32.0, 32.0),
        (0.0, 0.0, 190.0, 64.0),
        (w - 130.0, 0.0, 130.0, 64.0),
    ];
    let mut out = Vec::new();
    for (name, lat, lon, _) in towns {
        let mut along = lon - v.lon;
        along -= (along / 360.0).round() * 360.0;
        let (x, y) = v.point(lat, v.lon + along);
        let (tw, th) = size(&name);
        let b = (x - 6.0, y - th / 2.0, tw, th);
        let inside = b.0 >= 4.0 && b.1 >= 4.0 && b.0 + b.2 <= w - 4.0 && b.1 + b.3 <= h - 4.0;
        let free = taken.iter().all(|t: &(f32, f32, f32, f32)| {
            b.0 + b.2 < t.0 || t.0 + t.2 < b.0 || b.1 + b.3 < t.1 || t.1 + t.3 < b.1
        });
        if inside && free {
            taken.push(b);
            out.push(Label { x, y, name });
            if out.len() == 9 {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, lon: f64, km: f64) -> View {
        View {
            lat,
            lon,
            km,
            w: 600,
            h: 240,
        }
    }

    fn is(p: &image::Rgba<u8>, c: [u8; 4]) -> bool {
        p.0.iter().zip(c).all(|(a, b)| a.abs_diff(b) < 4)
    }

    #[test]
    fn land_is_land_and_sea_is_sea() {
        // the middle of Australia, of the Tasman Sea, of Lake Superior, and Fiji over the date line
        let middle = |lat, lon, km| *render(at(lat, lon, km)).unwrap().get_pixel(300, 120);
        assert!(is(&middle(-24.0, 129.5, 50.0), AREAS[0]));
        assert!(is(&middle(-40.0, 160.0, 50.0), SEA));
        assert!(is(&middle(47.7, -87.5, 50.0), AREAS[2]));
        let m = render(at(-16.8, 179.95, 400.0)).unwrap();
        for side in [0..280, 320..600] {
            assert!(
                side.clone()
                    .any(|x| (0..240).any(|y| is(m.get_pixel(x, y), AREAS[0]))),
                "land on both sides of the date line"
            );
        }
        // no seam where cells meet: 25 S, 130 E is a corner of four
        let m = render(at(-25.0, 130.0, 30.0)).unwrap();
        assert!((290..310).all(|x| is(m.get_pixel(x, 100), AREAS[0])));
        // the ends of the world, and nonsense
        for (lat, lon) in [(90.0, 0.0), (-90.0, 180.0), (0.0, -180.0)] {
            assert!(render(at(lat, lon, 3000.0)).is_some());
        }
        assert!(render(at(f64::NAN, 0.0, 50.0)).is_none());
        assert!(render(at(0.0, 999.0, 50.0)).is_none());
    }

    #[test]
    fn names_the_towns_around_without_overlap() {
        let mut p = Places::towns().unwrap();
        let l = labels(&mut p, at(-16.75, 145.7, 120.0));
        assert!(l.iter().any(|l| l.name == "Cairns"), "{l:?}");
        assert!(l.len() <= 9);
        for (i, a) in l.iter().enumerate() {
            for b in &l[..i] {
                assert!((a.y - b.y).abs() > 25.0 || (a.x - b.x).abs() > 30.0);
            }
        }
        assert!(labels(&mut p, at(-40.0, -120.0, 120.0)).is_empty());
    }
}
