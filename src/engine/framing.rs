// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Suggests how a photo could be cropped, and by how much it leans: only ever as an offer. What's
//! in the photo comes from the two models that find faces and animals for People; how to frame it
//! is plain counting: whole heads and bodies, room in the way someone looks, nothing cut in half.

use image::{GrayImage, RgbImage};
use std::path::Path;

use super::edit::Crop;
use super::faces::{self, MODELS};
use super::fetch::{self, File};
use super::pets;

/// What it needs, 20 MB: People has it already.
fn files() -> [&'static File; 2] {
    [&MODELS[0], &MODELS[2]]
}

pub fn ready(dir: &Path) -> bool {
    files().iter().all(|f| fetch::has(dir, f))
}

pub fn get(dir: &Path, who: &str, far: &mut dyn FnMut(f32) -> bool) -> Result<(), String> {
    fetch::fetch(dir, &files(), who, far)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum What {
    Person,
    Animal,
    Thing,
}

/// Something in the photo, in parts of its width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seen {
    pub what: What,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub sure: f32,
    /// A person's or an animal's: how high the eyes are, and where it looks: -1 left to 1 right.
    pub eyes: Option<(f32, f32)>,
}

impl Seen {
    fn area(&self) -> f32 {
        (self.x1 - self.x0).max(0.0) * (self.y1 - self.y0).max(0.0)
    }

    /// The part of it that's in there.
    fn within(&self, c: &Crop) -> f32 {
        let w = self.x1.min(c.x + c.w) - self.x0.max(c.x);
        let h = self.y1.min(c.y + c.h) - self.y0.max(c.y);
        w.max(0.0) * h.max(0.0) / self.area().max(1e-6)
    }
}

pub struct Eyes {
    faces: faces::Plan,
    things: faces::Plan,
}

impl Eyes {
    pub fn open(dir: &Path) -> Result<Eyes, String> {
        Ok(Eyes {
            faces: faces::finds(dir)?,
            things: pets::finds(dir)?,
        })
    }

    pub fn look(&self, img: &RgbImage) -> Result<Vec<Seen>, String> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let faces = faces::look(&self.faces, img).map_err(|e| e.to_string())?;
        let (rows, k) = pets::look(&self.things, img).map_err(|e| e.to_string())?;
        let mut all = read(&rows, (k * w, k * h));
        for f in faces {
            // (hardly to be seen: nobody would frame it by that)
            if f.h < h.min(w) * 0.02 {
                continue;
            }
            let [a, b, nose, ..] = f.points;
            let (mid, apart) = ((a.0 + b.0) / 2.0, (a.0 - b.0).abs().max(f.w * 0.12));
            let eyes = (
                (a.1 + b.1) / 2.0 / h,
                ((nose.0 - mid) / apart * 1.8).clamp(-1.0, 1.0),
            );
            let (x, y) = ((f.x + f.w / 2.0) / w, (f.y + f.h / 2.0) / h);
            // whose it is: the smallest one with the face in its upper part
            let whose = all
                .iter_mut()
                .filter(|s| {
                    s.what == What::Person
                        && (s.x0..=s.x1).contains(&x)
                        && (s.y0..=s.y0 + (s.y1 - s.y0) * 0.7).contains(&y)
                        && s.eyes.is_none()
                })
                .min_by(|a, b| a.area().total_cmp(&b.area()));
            // (with the hair)
            let top = ((f.y - f.h * 0.35) / h).max(0.0);
            match whose {
                Some(s) => {
                    s.eyes = Some(eyes);
                    s.y0 = s.y0.min(top);
                    s.x0 = s.x0.min(f.x / w).max(0.0);
                    s.x1 = s.x1.max((f.x + f.w) / w).min(1.0);
                }
                // (a face alone: with the shoulders)
                None => all.push(Seen {
                    what: What::Person,
                    x0: ((f.x - f.w * 0.7) / w).max(0.0),
                    y0: top,
                    x1: ((f.x + f.w * 1.7) / w).min(1.0),
                    y1: ((f.y + f.h * 2.2) / h).min(1.0),
                    sure: f.sure,
                    eyes: Some(eyes),
                }),
            }
        }
        Ok(all)
    }
}

/// Everything the second model found (see `pets::read`), each thing once. `size`: of the photo, as
/// the model saw it.
fn read(rows: &[f32], (w, h): (f32, f32)) -> Vec<Seen> {
    const LONG: usize = 85;
    let mut found: Vec<(usize, Seen)> = Vec::new();
    let mut at = 0;
    for step in [8usize, 16, 32] {
        let wide = pets::SIDE / step;
        let s = step as f32;
        for i in 0..wide * wide {
            let Some(r) = rows.get(at..at + LONG) else {
                break;
            };
            at += LONG;
            let best = r[5..].iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
            let Some((kind, much)) = best else { continue };
            let sure = r[4] * much;
            if sure < 0.4 {
                continue;
            }
            let what = match kind {
                0 => What::Person,
                14..=23 => What::Animal,
                // (benches, chairs, sofas, beds, tables and toilets are where things are)
                13 | 56 | 57 | 59 | 60 | 61 => continue,
                _ => What::Thing,
            };
            let (cx, cy) = (
                (r[0] + (i % wide) as f32) * s,
                (r[1] + (i / wide) as f32) * s,
            );
            let (fw, fh) = (r[2].exp() * s, r[3].exp() * s);
            let seen = Seen {
                what,
                x0: ((cx - fw / 2.0) / w).clamp(0.0, 1.0),
                y0: ((cy - fh / 2.0) / h).clamp(0.0, 1.0),
                x1: ((cx + fw / 2.0) / w).clamp(0.0, 1.0),
                y1: ((cy + fh / 2.0) / h).clamp(0.0, 1.0),
                sure,
                eyes: None,
            };
            if seen.area() > 0.0004 {
                found.push((kind, seen));
            }
        }
    }
    found.sort_by(|a, b| b.1.sure.total_cmp(&a.1.sure));
    let mut out: Vec<(usize, Seen)> = Vec::new();
    for (kind, f) in found {
        let same = out.iter().any(|(k, o)| {
            let c = Crop {
                x: o.x0,
                y: o.y0,
                w: o.x1 - o.x0,
                h: o.y1 - o.y0,
            };
            let both = f.within(&c) * f.area();
            *k == kind && both / (f.area() + o.area() - both) > 0.45
        });
        if !same {
            out.push((kind, f));
        }
    }
    out.into_iter().map(|(_, s)| s).collect()
}

/// The shape of a suggested crop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    AsItIs,
    FourFive,
    Square,
    Wide,
}

/// Up to three crops, the best first. `size`: the photo's, in pixels.
pub fn crops(seen: &[Seen], (w, h): (u32, u32)) -> Vec<(Shape, Crop)> {
    let photo = w as f32 / h.max(1) as f32;
    // who or what it's about: the biggest, and those nearly as big
    let weight = |s: &Seen| {
        let kind = match s.what {
            What::Person => 1.0,
            What::Animal => 0.95,
            What::Thing => 0.5,
        };
        let (dx, dy) = ((s.x0 + s.x1) / 2.0 - 0.5, (s.y0 + s.y1) / 2.0 - 0.5);
        s.area().sqrt() * kind * s.sure.sqrt() * (1.0 - 0.5 * dx.hypot(dy))
    };
    let most = seen.iter().map(weight).fold(0.0, f32::max);
    let (main, rest): (Vec<Seen>, Vec<Seen>) = seen.iter().partition(|s| weight(s) >= most * 0.5);
    // (so small that it's a photo of something else)
    if main.is_empty() || most < 0.09 {
        return Vec::new();
    }
    let all = |f: fn(&Seen) -> f32, by: fn(f32, f32) -> f32| main.iter().map(f).reduce(by);
    let (Some(x0), Some(y0), Some(x1), Some(y1)) = (
        all(|s| s.x0, f32::min),
        all(|s| s.y0, f32::min),
        all(|s| s.x1, f32::max),
        all(|s| s.y1, f32::max),
    ) else {
        return Vec::new();
    };
    let eyes: Vec<_> = main.iter().filter_map(|s| s.eyes).collect();
    let mean = |f: fn(&(f32, f32)) -> f32| {
        (!eyes.is_empty()).then(|| eyes.iter().map(f).sum::<f32>() / eyes.len() as f32)
    };
    let (high, looks) = (mean(|e| e.0), mean(|e| e.1).unwrap_or(0.0));
    let touches = |v: f32| !(0.012..=0.988).contains(&v);

    let score = |c: &Crop| -> Option<f32> {
        // all of them inside, and not close to a side that isn't the photo's own
        let room = [
            ((x0 - c.x) / c.w, touches(x0)),
            ((y0 - c.y) / c.h, touches(y0)),
            ((c.x + c.w - x1) / c.w, touches(x1)),
            ((c.y + c.h - y1) / c.h, touches(y1)),
        ];
        for (m, at_side) in room {
            if m < -0.004 || (m < 0.04 && !at_side) {
                return None;
            }
        }
        let area = c.w * c.h;
        if area < 0.12 {
            return None;
        }
        let off = |v: f32, best: f32, by: f32| ((v - best) / by).powi(2);
        let fill = ((x1 - x0) / c.w).max((y1 - y0) / c.h);
        let mut s = -off(fill, 0.66, 0.3);
        // where from left to right: with room to look into, else a third, a half or two thirds
        let at = ((x0 + x1) / 2.0 - c.x) / c.w;
        let best = if looks.abs() > 0.3 {
            0.5 - 0.14 * looks.signum()
        } else {
            [1.0 / 3.0, 0.5, 2.0 / 3.0]
                .into_iter()
                .min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs()))
                .unwrap_or(0.5)
        };
        s -= 0.6 * off(at, best, 0.16);
        s -= 0.5
            * match high {
                Some(e) => off((e - c.y) / c.h, 0.36, 0.16),
                None => off(((y0 + y1) / 2.0 - c.y) / c.h, 0.54, 0.16),
            };
        // (too much sky over a head, too)
        s -= off(room[1].0.max(0.22), 0.22, 0.12) * 0.5;
        for r in &rest {
            let part = r.within(c);
            let cut = part.min(1.0 - part) * 2.0;
            s -= 2.0 * cut * r.sure * (r.area() / area).sqrt().min(0.5);
        }
        s -= off(area.min(0.3), 0.3, 0.12) * 0.5;
        Some(s)
    };

    let mut out: Vec<(f32, Shape, Crop)> = Vec::new();
    for (shape, ratio) in [
        (Shape::AsItIs, photo),
        (Shape::FourFive, 0.8),
        (Shape::Square, 1.0),
        (Shape::Wide, 16.0 / 9.0),
    ] {
        if shape != Shape::AsItIs && (ratio / photo).ln().abs() < 0.07 {
            continue;
        }
        // (width by height, in parts of the photo)
        let r = ratio / photo;
        let full = if r >= 1.0 { (1.0, 1.0 / r) } else { (r, 1.0) };
        let mut best: Option<(f32, Crop)> = None;
        for size in 0..24 {
            let k = 1.0 - size as f32 * 0.03;
            let (cw, ch) = (full.0 * k, full.1 * k);
            for i in 0..=20 {
                for j in 0..=20 {
                    let c = Crop {
                        x: (1.0 - cw) * i as f32 / 20.0,
                        y: (1.0 - ch) * j as f32 / 20.0,
                        w: cw,
                        h: ch,
                    };
                    if let Some(s) = score(&c)
                        && best.is_none_or(|(b, _)| s > b)
                    {
                        best = Some((s, c));
                    }
                }
            }
        }
        // (nearly the whole photo is no suggestion)
        if let Some((s, c)) = best
            && s > -1.4
            && !(shape == Shape::AsItIs && c.w * c.h > 0.86)
        {
            out.push((s, shape, c));
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.truncate(3);
    out.into_iter().map(|(_, s, c)| (s, c)).collect()
}

/// How far to straighten a photo for its long lines to be level, in degrees to the right. None:
/// it's level, or nothing in it says what is.
pub fn leans(img: &GrayImage) -> Option<f32> {
    const MOST: f32 = 8.0;
    const STEP: f32 = 0.2;
    /// A line is at least this much of the picture's side.
    const LEAST: f32 = 0.07;
    let long = img.width().max(img.height());
    if long < 64 {
        return None;
    }
    let side = |v: u32| (v * 640 / long).max(8);
    let img = image::imageops::resize(
        img,
        side(img.width()),
        side(img.height()),
        image::imageops::FilterType::Triangle,
    );
    let img = image::imageops::fast_blur(&img, 0.8);
    let (w, h) = img.dimensions();
    let at = |x: u32, y: u32| f32::from(img.get_pixel(x, y)[0]);
    // edges: where, how steep, and how far from level (or upright) the line there is
    let mut edges = Vec::new();
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let gx = at(x + 1, y - 1) + 2.0 * at(x + 1, y) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2.0 * at(x - 1, y)
                - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2.0 * at(x, y + 1) + at(x + 1, y + 1)
                - at(x - 1, y - 1)
                - 2.0 * at(x, y - 1)
                - at(x + 1, y - 1);
            let steep = gx.hypot(gy);
            if steep < 60.0 {
                continue;
            }
            let level = gy.abs() > gx.abs();
            // (the line runs across the steepest way)
            let a = if level { -gx / gy } else { gy / gx }.atan().to_degrees();
            if a.abs() < MOST + 3.0 {
                edges.push((x as f32, y as f32, steep.min(250.0) / 250.0, level, a));
            }
        }
    }
    let n = (MOST * 2.0 / STEP) as i32;
    let far = (w + h) as usize * 2;
    // how much of them lies on long straight lines, for every angle
    let count = |i: i32| {
        let a = -MOST + i as f32 * STEP;
        let (s, c) = a.to_radians().sin_cos();
        let mut lines = vec![0.0f32; far * 2];
        for &(x, y, much, level, of) in &edges {
            let near = 1.0 - (of - a).abs() / 2.5;
            if near > 0.0 {
                let (v, first) = if level {
                    (y * c - x * s, 0)
                } else {
                    (x * c + y * s, far)
                };
                lines[first + (v + far as f32 / 2.0) as usize] += much * near;
            }
        }
        // (a shorter one could be anything)
        let long = |v: &f32, side: u32| (v - side as f32 * LEAST).max(0.0).powi(2);
        let level: f32 = lines[..far].iter().map(|v| long(v, w)).sum();
        let upright: f32 = lines[far..].iter().map(|v| long(v, h)).sum();
        (level, upright)
    };
    let both: Vec<(f32, f32)> = (0..=n).map(count).collect();
    let much: Vec<f32> = both.iter().map(|(l, u)| l + u * 0.7).collect();
    let most = |of: &dyn Fn(usize) -> f32| {
        let i = (0..both.len()).max_by(|a, b| of(*a).total_cmp(&of(*b)))?;
        Some((i as i32, of(i)))
    };
    let of = |i: i32| -MOST + i as f32 * STEP;
    let (best, top) = most(&|i| much[i])?;
    let enough = |v: f32, side: u32| v >= (side as f32 * LEAST).powi(2);
    if best == 0 || best == n || !enough(top, w.min(h)) {
        return None;
    }
    // (lines that lean both ways: a street or a tower seen from below)
    let other = much
        .iter()
        .enumerate()
        .filter(|(i, _)| (of(*i as i32) - of(best)).abs() > 1.6)
        .map(|(_, v)| *v)
        .fold(0.0, f32::max);
    if other > top * 0.6 {
        return None;
    }
    // (a wall seen from the side has lines that lean, but its corners are upright)
    let (level, upright) = (most(&|i| both[i].0)?, most(&|i| both[i].1)?);
    if enough(level.1, w) && enough(upright.1, h) && (of(level.0) - of(upright.0)).abs() > 1.0 {
        return None;
    }
    // (between the steps)
    let (l, r) = (much[best as usize - 1], much[best as usize + 1]);
    let bend = l - 2.0 * top + r;
    let more = if bend < 0.0 {
        (l - r) / (2.0 * bend)
    } else {
        0.0
    };
    let a = -of(best) - more.clamp(-1.0, 1.0) * STEP;
    let a = (a * 10.0).round() / 10.0;
    (a.abs() >= 0.5).then_some(a)
}

#[cfg(test)]
mod tests {
    use super::super::edit::Edit;
    use super::*;
    use image::{Luma, Rgba, RgbaImage};

    fn seen(what: What, x0: f32, y0: f32, x1: f32, y1: f32) -> Seen {
        Seen {
            what,
            x0,
            y0,
            x1,
            y1,
            sure: 0.9,
            eyes: None,
        }
    }

    #[test]
    fn whole_people_stay_in_with_room_to_look_into() {
        let size = (3000, 2000);
        let mut one = seen(What::Person, 0.42, 0.35, 0.56, 0.9);
        for (looks, more_right) in [(0.9, true), (-0.9, false)] {
            one.eyes = Some((0.42, looks));
            let all = crops(&[one], size);
            assert!((2..=3).contains(&all.len()), "{all:?}");
            for (shape, c) in &all {
                assert!(c.x >= 0.0 && c.y >= 0.0 && c.x + c.w <= 1.0001 && c.y + c.h <= 1.0001);
                assert!(one.within(c) > 0.99, "{c:?}");
                let ratio = c.w * 3000.0 / (c.h * 2000.0);
                let want = match shape {
                    Shape::AsItIs => 1.5,
                    Shape::FourFive => 0.8,
                    Shape::Square => 1.0,
                    Shape::Wide => 16.0 / 9.0,
                };
                assert!((ratio / want - 1.0).abs() < 0.01, "{shape:?} {ratio}");
                let (left, right) = (one.x0 - c.x, c.x + c.w - one.x1);
                assert_eq!(right > left, more_right, "{looks} {c:?}");
            }
        }
    }

    #[test]
    fn nobody_is_cut_in_half() {
        let main = seen(What::Person, 0.3, 0.2, 0.45, 0.9);
        let other = seen(What::Person, 0.8, 0.5, 0.86, 0.75);
        for (_, c) in crops(&[main, other], (3000, 2000)) {
            let part = other.within(&c);
            assert!(!(0.1..0.9).contains(&part), "{part} {c:?}");
        }
    }

    #[test]
    fn nothing_to_go_by_nothing_offered() {
        assert!(crops(&[], (3000, 2000)).is_empty());
        let far = seen(What::Animal, 0.5, 0.5, 0.53, 0.53);
        assert!(crops(&[far], (3000, 2000)).is_empty());
        let all = seen(What::Person, 0.0, 0.0, 1.0, 1.0);
        assert!(crops(&[all], (3000, 2000)).is_empty());
        assert!(crops(&[seen(What::Person, 0.4, 0.4, 0.6, 0.6)], (0, 0)).len() < 4);
    }

    #[test]
    fn a_leaning_horizon_is_found() {
        let sea = |x: u32, y: u32| {
            let wave = ((x * 7 + y * 13) % 11) as u8;
            if y > 330 { 60 + wave } else { 190 - wave / 3 }
        };
        let level = RgbaImage::from_fn(900, 600, |x, y| {
            let v = sea(x, y);
            Rgba([v, v, v, 255])
        });
        let grey = |i: RgbaImage| image::DynamicImage::ImageRgba8(i).into_luma8();
        assert_eq!(leans(&grey(level.clone())), None);
        for by in [-5.0f32, -1.5, 2.0, 6.0] {
            let e = Edit {
                straighten: by,
                ..Edit::default()
            };
            let to = leans(&grey(e.shape(level.clone()))).unwrap();
            assert!((to + by).abs() < 0.3, "{by}: {to}");
        }
        let mut seed = 1u32;
        let noise = GrayImage::from_fn(600, 400, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            Luma([(seed >> 24) as u8])
        });
        assert_eq!(leans(&noise), None);
        assert_eq!(leans(&GrayImage::new(3, 900)), None);
    }

    /// DDP_MODELS: a folder with the two models; DDP_SET: photos; DDP_OUT: a picture.
    #[test]
    #[ignore = "needs 20 MB of files and photos"]
    fn suggestions_of_a_folder() {
        let var = |k: &str| std::path::PathBuf::from(std::env::var_os(k).unwrap());
        let eyes = Eyes::open(&var("DDP_MODELS")).unwrap();
        let mut all: Vec<_> = std::fs::read_dir(var("DDP_SET"))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .collect();
        all.sort();
        let mut rows = Vec::new();
        for p in all {
            let Ok(img) = image::open(&p) else { continue };
            let img = img.into_rgb8();
            let t = std::time::Instant::now();
            let what = eyes.look(&img).unwrap();
            let grey = image::DynamicImage::ImageRgb8(img.clone()).into_luma8();
            let lean = leans(&grey);
            let c = crops(&what, img.dimensions());
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            println!("== {name} leans {lean:?} in {:?}", t.elapsed());
            for s in &what {
                println!("   {s:.2?}");
            }
            // turned by a little, does it find its way back?
            let turned: Vec<_> = [-4.0f32, 3.0]
                .iter()
                .map(|by| {
                    let e = Edit {
                        straighten: *by,
                        ..Edit::default()
                    };
                    let i = image::DynamicImage::ImageRgb8(img.clone()).into_rgba8();
                    let i = image::DynamicImage::ImageRgba8(e.shape(i)).into_luma8();
                    leans(&i)
                })
                .collect();
            println!("   turned by -4 and 3: {turned:?}");
            let mut row = image::RgbImage::new(1000, 210);
            let mut x = 0;
            let mut put = |i: &RgbImage| {
                let k = 200.0 / i.height() as f32;
                let s =
                    image::imageops::thumbnail(i, ((i.width() as f32 * k) as u32).min(330), 200);
                image::imageops::replace(&mut row, &s, x, 0);
                x += i64::from(s.width()) + 8;
            };
            put(&img);
            for (_, c) in &c {
                let (w, h) = (img.width() as f32, img.height() as f32);
                let part = image::imageops::crop_imm(
                    &img,
                    (c.x * w) as u32,
                    (c.y * h) as u32,
                    (c.w * w) as u32,
                    (c.h * h) as u32,
                );
                put(&part.to_image());
            }
            if !c.is_empty() {
                rows.push(row);
            }
        }
        let mut sheet = RgbImage::new(2020, rows.len().div_ceil(2) as u32 * 210);
        for (i, r) in rows.iter().enumerate() {
            image::imageops::replace(&mut sheet, r, i as i64 % 2 * 1010, i as i64 / 2 * 210);
        }
        sheet.save(var("DDP_OUT")).unwrap();
    }
}
