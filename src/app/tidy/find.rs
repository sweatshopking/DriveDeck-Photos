// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the page for tidying up looks for by itself: where a photo without a place was most likely
//! taken, and which photos are too dark.

use crate::engine::edit::{self, Edit};
use image::RgbaImage;

type At = (f64, f64);

/// The photos just before and after say where it was, if they're this close in time, in seconds.
const BETWEEN: i64 = 2 * 3600;
/// Only one of them: closer than this, and then it's a guess.
const BESIDE: i64 = 20 * 60;
/// As far apart as those two may be, in km.
const APART: f64 = 2.0;

/// Where the photos without a place were taken, by those with one: the nearest's place, and whether
/// that's sure. `all`: which, when, and where.
pub fn places(all: &[(i64, i64, Option<At>)]) -> Vec<(i64, At, bool)> {
    let mut known: Vec<(i64, At)> = all.iter().filter_map(|a| Some((a.1, a.2?))).collect();
    known.sort_by_key(|k| k.0);
    let mut out = Vec::new();
    for (id, when, _) in all.iter().filter(|a| a.2.is_none()) {
        let next = known.partition_point(|k| k.0 < *when);
        let before = next.checked_sub(1).map(|i| known[i]);
        let after = known.get(next).copied();
        let off = |k: &(i64, At)| (k.0 - when).abs();
        let near = [before, after].into_iter().flatten().min_by_key(off);
        let Some(near) = near else { continue };
        let both = [before, after]
            .into_iter()
            .flatten()
            .all(|k| off(&k) <= BETWEEN && crate::places::km(k.1, near.1) <= APART);
        if before.is_some() && after.is_some() && both {
            out.push((*id, near.1, true));
        } else if off(&near) <= BESIDE {
            out.push((*id, near.1, false));
        }
    }
    out
}

/// Taken with too little light: most of it is dark, and making it brighter helps. Not a street at
/// night, whose lights show that it was lit as it should be.
pub fn is_dark(img: &RgbaImage) -> bool {
    let (mut sum, mut n) = (0.0f64, 0u32);
    for p in img.as_raw().as_chunks::<4>().0.iter().step_by(7) {
        sum += 0.299 * f64::from(p[0]) + 0.587 * f64::from(p[1]) + 0.114 * f64::from(p[2]);
        n += 1;
    }
    n > 0 && sum / f64::from(n) < 66.0 && edit::auto(img).exposure >= 0.22
}

/// How it is on the left, and how it would be on the right.
pub fn before_and_after(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    let light = edit::auto(img);
    let by = (w as f32 / img.width().max(1) as f32).max(h as f32 / img.height().max(1) as f32);
    let to = |v: u32, least: u32| ((v as f32 * by).round() as u32).max(least);
    let all = image::imageops::thumbnail(img, to(img.width(), w), to(img.height(), h));
    let (x, y) = ((all.width() - w) / 2, (all.height() - h) / 2);
    let mut out = image::imageops::crop_imm(&all, x, y, w, h).to_image();
    let after = Edit {
        light,
        ..Edit::default()
    }
    .apply(out.clone());
    for (x, y, p) in out.enumerate_pixels_mut() {
        if x.abs_diff(w / 2) < 1 {
            *p = image::Rgba([255; 4]);
        } else if x > w / 2 {
            *p = *after.get_pixel(x, y);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_comes_from_the_photos_around_it() {
        let (here, close, far) = ((47.60, -122.33), (47.605, -122.335), (48.4, -123.3));
        let hour = 3600;
        let all = [
            (1, 0, Some(here)),
            (2, hour, None),
            (3, hour + 600, Some(close)),
            // hours after the last one; and minutes before the next, which is elsewhere
            (4, 5 * hour, None),
            (5, 10 * hour - 300, None),
            (6, 10 * hour, Some(far)),
            // between two that are far from each other, close to the first
            (7, 10 * hour + 1000, None),
            (8, 11 * hour, Some(here)),
            // between them as well, close to neither
            (9, 10 * hour + 1800, None),
            // the last one
            (10, 20 * hour, None),
        ];
        assert_eq!(
            places(&all),
            [(2, close, true), (5, far, false), (7, far, false)]
        );
        assert!(places(&[(1, 0, None)]).is_empty() && places(&[]).is_empty());
    }

    #[test]
    fn dark_ones_are_found_but_not_the_night() {
        let of = |f: &dyn Fn(u32, u32) -> u8| {
            RgbaImage::from_fn(200, 150, |x, y| {
                let v = f(x, y);
                image::Rgba([v, v, (v as f32 * 0.9) as u8, 255])
            })
        };
        let dark = of(&|x, y| (10 + (x + y) % 60) as u8);
        let fine = of(&|x, y| (40 + (x + y) % 200) as u8);
        // (a street at night: black, with lamps)
        let night = of(&|x, y| if x % 40 < 6 && y % 50 < 8 { 250 } else { 6 });
        assert!(is_dark(&dark) && !is_dark(&fine) && !is_dark(&night));
        let both = before_and_after(&dark, 90, 80);
        assert_eq!(both.dimensions(), (90, 80));
        // (the same right half, as it was)
        let plain =
            image::imageops::crop_imm(&image::imageops::thumbnail(&dark, 107, 80), 8, 0, 90, 80)
                .to_image();
        let light = |of: &RgbaImage| -> u32 {
            let all = (50..85).flat_map(|x| (10..70).map(move |y| (x, y)));
            all.map(|(x, y)| u32::from(of.get_pixel(x, y)[0])).sum()
        };
        let (was, now) = (light(&plain), light(&both));
        assert!(now * 2 > was * 3, "{was} {now}");
    }
}
