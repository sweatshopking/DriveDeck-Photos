// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! OpenStreetMap's streets, in the dark look: around a photo's place in the viewer, and on the Map
//! page once it's close. Only what's looked at is asked for (their rules for apps say so). Tiles are kept on disk (OpenStreetMap asks apps to, and not to fetch the same one again
//! and again); the map data is © OpenStreetMap contributors, which the map always says.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use image::{Rgba, RgbaImage, imageops};

const TILE: u32 = 256;
const SERVER: &str = "https://tile.openstreetmap.org";
/// Who made the map, and what may be done with it.
pub const WHO: &str = "https://www.openstreetmap.org/copyright";
const AGENT: &str = concat!("DriveDeck-Photos/", env!("CARGO_PKG_VERSION"));
/// A kept tile is fetched again after this long.
const KEEP: Duration = Duration::from_secs(30 * 24 * 3600);
/// As much as is kept of them; what was fetched longest ago goes first.
const MOST: u64 = 300 << 20;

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

/// It refused or couldn't: left alone for a while.
static LATER: Mutex<Option<Instant>> = Mutex::new(None);
const WAIT: Duration = Duration::from_secs(120);

fn file_of(z: u32, x: i64, y: i64) -> Option<PathBuf> {
    let n = 1i64 << z;
    // (round the world as often as it takes, but not past the poles)
    let x = x.rem_euclid(n);
    (0..n)
        .contains(&y)
        .then(|| cache_dir().join(format!("{z}/{x}/{y}.png")))
}

/// The one that's kept, and whether it's new enough.
fn kept(file: &Path) -> Option<(RgbaImage, bool)> {
    let at = std::fs::metadata(file).and_then(|m| m.modified()).ok()?;
    // (a clock that was set back: it's fetched again)
    let fresh = SystemTime::now()
        .duration_since(at)
        .is_ok_and(|age| age < KEEP);
    Some((image::open(file).ok()?.into_rgba8(), fresh))
}

/// Asks for a tile and keeps it. None: it couldn't be had, or the kept one is still right.
fn fetch(z: u32, x: i64, y: i64, file: &Path) -> Option<RgbaImage> {
    let lock = || LATER.lock().unwrap_or_else(|e| e.into_inner());
    if !crate::settings::online() || lock().is_some_and(|t| Instant::now() < t) {
        return None;
    }
    let x = x.rem_euclid(1i64 << z);
    let got = get(&format!("{SERVER}/{z}/{x}/{y}.png"), file);
    if got.is_err() {
        *lock() = Some(Instant::now() + WAIT);
    }
    got.ok().flatten()
}

/// An error: it isn't there to ask, or doesn't want to be asked now.
fn get(url: &str, file: &Path) -> Result<Option<RgbaImage>, ()> {
    static ASKS: LazyLock<ureq::Agent> = LazyLock::new(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .build()
            .into()
    });
    let mut ask = ASKS.get(url).header("User-Agent", AGENT);
    if let Ok(at) = std::fs::metadata(file).and_then(|m| m.modified())
        && at <= SystemTime::now()
    {
        let at = chrono::DateTime::<chrono::Utc>::from(at);
        let at = at.format("%a, %d %b %Y %H:%M:%S GMT").to_string();
        ask = ask.header("If-Modified-Since", at);
    }
    let mut r = match ask.call() {
        Ok(r) if r.status() == 304 => {
            let _ = std::fs::File::open(file).and_then(|f| f.set_modified(SystemTime::now()));
            return Ok(None);
        }
        Ok(r) if r.status() == 200 => r,
        Ok(r) if r.status() == 404 => return Ok(None),
        _ => return Err(()),
    };
    let bytes = r.body_mut().with_config().limit(2 << 20).read_to_vec();
    let bytes = bytes.map_err(|_| ())?;
    // (anything else, like a hotel's sign-in page, would be there for a month)
    let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png);
    let img = img.map_err(|_| ())?.into_rgba8();
    if img.dimensions() != (TILE, TILE) {
        return Err(());
    }
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let new = file.with_extension(format!("{}.new", NUMBER.fetch_add(1, Ordering::Relaxed)));
    let _ = file.parent().map(std::fs::create_dir_all);
    let done = std::fs::write(&new, &bytes).and_then(|()| std::fs::rename(&new, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    Ok(Some(img))
}

fn tile(z: u32, x: i64, y: i64) -> Option<RgbaImage> {
    let file = file_of(z, x, y)?;
    match kept(&file) {
        Some((img, true)) => Some(img),
        // (offline: an older kept tile is still better than none)
        old => fetch(z, x, y, &file).or(old.map(|o| o.0)),
    }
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
    darken(&mut out);
    Some(out)
}

/// The dark look: OpenStreetMap's light map turned down and cooled, so it doesn't glare.
fn darken(img: &mut RgbaImage) {
    for p in img.pixels_mut() {
        let [r, g, b, a] = p.0;
        let l = 0.30 * f32::from(r) + 0.59 * f32::from(g) + 0.11 * f32::from(b);
        let dark = 255.0 - l; // (light land becomes dark, roads light)
        let mix =
            |c: u8, tint: f32| ((dark * 0.62 + f32::from(c) * 0.16 + tint).clamp(0.0, 255.0)) as u8;
        *p = Rgba([mix(r, 4.0), mix(g, 10.0), mix(b, 16.0), a]);
    }
}

/// The closeness whose tiles are nearest to so many dots for a degree along.
pub fn level(per_degree: f64) -> u32 {
    let z = (per_degree * 360.0 / f64::from(TILE)).log2().round();
    z.clamp(0.0, 19.0) as u32
}

/// How many dots a degree along has there.
pub fn per_degree(z: u32) -> f64 {
    f64::from(TILE) * f64::from(1u32 << z) / 360.0
}

/// The tiles of a `w` × `h` map, those in its middle first, and where each goes on it.
fn around((lat, lon): (f64, f64), z: u32, (w, h): (u32, u32)) -> Vec<((i64, i64), (i64, i64))> {
    let side = f64::from(TILE);
    let (cx, cy) = tile_xy(lat, lon, z);
    let (left, top) = (
        (cx * side - f64::from(w) / 2.0).round() as i64,
        (cy * side - f64::from(h) / 2.0).round() as i64,
    );
    let each = i64::from(TILE);
    let all = |from: i64, long: u32| {
        from.div_euclid(each)..=(from + i64::from(long) - 1).div_euclid(each)
    };
    let mut out: Vec<_> = all(top, h)
        .flat_map(|y| all(left, w).map(move |x| (x, y)))
        .filter(|(_, y)| (0..1i64 << z).contains(y))
        .map(|(x, y)| ((x, y), (x * each - left, y * each - top)))
        .collect();
    out.sort_by(|a, b| {
        let far = |t: (i64, i64)| (t.0 as f64 + 0.5 - cx).hypot(t.1 as f64 + 0.5 - cy);
        far(a.0).total_cmp(&far(b.0))
    });
    out
}

/// Streets for a `w` × `h` map with its middle there, see-through where there are none (yet).
/// `show` hears of it each time there's more to see; `on` says whether it's still wanted.
pub fn streets(
    middle: (f64, f64),
    z: u32,
    size: (u32, u32),
    on: &(dyn Fn() -> bool + Sync),
    show: &mut dyn FnMut(&RgbaImage),
) {
    static TIDY: std::sync::Once = std::sync::Once::new();
    TIDY.call_once(|| crate::online::trim(&cache_dir(), MOST));
    let mut out = RgbaImage::new(size.0, size.1);
    let mut put = |mut t: RgbaImage, at: (i64, i64)| {
        darken(&mut t);
        imageops::replace(&mut out, &t, at.0, at.1);
        out.clone()
    };
    let (mut last, mut missing) = (None, Vec::new());
    for ((x, y), at) in around(middle, z, size) {
        if !on() {
            return;
        }
        let Some(file) = file_of(z, x, y) else {
            continue;
        };
        let old = kept(&file);
        if !old.as_ref().is_some_and(|o| o.1) {
            missing.push(((x, y), at, file));
        }
        if let Some((t, _)) = old {
            last = Some(put(t, at));
        }
    }
    if let Some(all) = last.take() {
        show(&all);
    }
    // (a few at a time: a browser asks for more at once)
    let next = AtomicUsize::new(0);
    let (tell, hear) = std::sync::mpsc::channel();
    std::thread::scope(|s| {
        for _ in 0..4 {
            let (tell, next, missing) = (tell.clone(), &next, &missing);
            s.spawn(move || {
                while let Some(((x, y), at, file)) = missing
                    .get(next.fetch_add(1, Ordering::Relaxed))
                    .filter(|_| on())
                {
                    if let Some(t) = fetch(z, *x, *y, file) {
                        let _ = tell.send((t, *at));
                    }
                }
            });
        }
        drop(tell);
        let mut shown = Instant::now();
        while let Ok((t, at)) = hear.recv() {
            last = Some(put(t, at));
            if shown.elapsed() > Duration::from_millis(300)
                && let Some(all) = last.take()
            {
                show(&all);
                shown = Instant::now();
            }
        }
    });
    if let Some(all) = last {
        show(&all);
    }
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

    #[test]
    fn a_map_is_covered_by_its_tiles_the_middle_ones_first() {
        let at = (-36.85, 174.76);
        let all = around(at, 14, (1900, 1100));
        let (x, y) = tile_xy(at.0, at.1, 14);
        assert_eq!(all[0].0, (x as i64, y as i64));
        let mut covered = image::GrayImage::new(1900, 1100);
        for (_, (l, t)) in &all {
            for y in (*t).max(0)..(t + 256).min(1100) {
                for x in (*l).max(0)..(l + 256).min(1900) {
                    covered.get_pixel_mut(x as u32, y as u32)[0] += 1;
                }
            }
        }
        assert!(covered.pixels().all(|p| p[0] == 1), "each dot by just one");
        // (none that isn't seen)
        assert!(
            all.iter()
                .all(|(_, (l, t))| *l > -256 && *t > -256 && *l < 1900 && *t < 1100)
        );
        // (over the date line it goes on, past the poles it doesn't)
        assert!(
            around((-17.0, 179.999), 14, (800, 600))
                .iter()
                .any(|t| t.0.0 >= 1 << 14)
        );
        assert!(file_of(3, 8, 1) == file_of(3, 0, 1) && file_of(3, 1, 8).is_none());
    }

    #[test]
    fn the_nearest_closeness_is_taken() {
        for z in 0..=19 {
            assert_eq!(level(per_degree(z)), z);
            assert_eq!(level(per_degree(z) * 1.3), z);
        }
        assert_eq!((level(0.001), level(1e12)), (0, 19));
    }

    #[test]
    fn what_isnt_a_map_is_never_taken_for_one() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("1.png");
        std::fs::write(&f, "<html>Sign in to this hotel</html>").unwrap();
        assert!(kept(&f).is_none());
        RgbaImage::new(TILE, TILE).save(&f).unwrap();
        assert!(kept(&f).is_some_and(|k| k.1));
        let old = SystemTime::now() - KEEP - Duration::from_secs(1);
        std::fs::File::open(&f).unwrap().set_modified(old).unwrap();
        assert!(kept(&f).is_some_and(|k| !k.1), "there, but old");
    }

    #[test]
    fn asks_as_the_map_server_wants_and_keeps_only_maps() {
        use std::io::{Read, Write};
        let mut png = std::io::Cursor::new(Vec::new());
        let map = RgbaImage::from_pixel(TILE, TILE, Rgba([9, 8, 7, 255]));
        map.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let png = png.into_inner();
        let answers = [
            ("200 OK", png.clone()),
            ("304 Not Modified", vec![]),
            ("200 OK", b"<html>".to_vec()),
            ("429 Too Many Requests", vec![]),
            ("404 Not Found", vec![]),
        ];
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/1/0/0.png", l.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            answers.map(|(status, body)| {
                let (mut c, _) = l.accept().unwrap();
                let mut said = Vec::new();
                while !said.ends_with(b"\r\n\r\n") {
                    let mut b = [0];
                    c.read_exact(&mut b).unwrap();
                    said.push(b[0]);
                }
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                c.write_all(&[head.as_bytes(), &body].concat()).unwrap();
                String::from_utf8(said).unwrap().to_lowercase()
            })
        });
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("1/0/0.png");
        assert_eq!(get(&url, &file), Ok(Some(map)));
        let old = SystemTime::now() - 2 * KEEP;
        std::fs::File::open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(get(&url, &file), Ok(None), "it's still right");
        assert!(kept(&file).unwrap().1, "and counts as new again");
        assert_eq!(get(&url, &file), Err(()), "a sign-in page");
        assert_eq!(get(&url, &file), Err(()), "too much was asked");
        assert_eq!(get(&url, &file), Ok(None));
        assert_eq!(std::fs::read(&file).unwrap(), png, "the kept one stays");
        assert_eq!(std::fs::read_dir(d.path().join("1/0")).unwrap().count(), 1);
        let said = server.join().unwrap();
        assert!(
            said.iter()
                .all(|s| s.contains("user-agent: drivedeck-photos/"))
        );
        assert!(!said[0].contains("if-modified-since") && !said[0].contains("referer"));
        assert!(said[1].contains("if-modified-since: ") && said[1].contains(" gmt"));
    }
}
