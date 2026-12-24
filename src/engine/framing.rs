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

/// What draws the eye in a photo, in a grid: what differs in colour and light from what's around
/// it, and where the detail is. For photos of a place, a flower or a sky, where no model finds a
/// thing.
pub struct Pull {
    w: usize,
    h: usize,
    /// Added up from the top left, one row and one column more than the grid: of any part in one
    /// step. All of it is 1.
    sums: Vec<f32>,
    /// Where the photo falls into an upper and a lower part, like at a horizon.
    level: Option<f32>,
}

impl Pull {
    pub fn new(img: &RgbImage) -> Pull {
        const LONG: u32 = 72;
        const FINE: u32 = 4;
        let long = img.width().max(img.height()).max(1);
        let side = |v: u32| ((v * LONG) as f32 / long as f32).round().max(4.0) as u32;
        let (w, h) = (side(img.width()), side(img.height()));
        let filter = image::imageops::FilterType::Triangle;
        let fine = image::imageops::resize(img, w * FINE, h * FINE, filter);
        let small = image::imageops::resize(&fine, w, h, filter);
        let (w, h) = (w as usize, h as usize);
        // light, and two that say which colour (so that a red flower counts, also in the shade)
        let c: Vec<[f32; 3]> = small
            .pixels()
            .map(|p| {
                let [r, g, b] = p.0.map(|v| (f32::from(v) / 255.0).powf(0.8));
                [0.3 * r + 0.6 * g + 0.1 * b, r - g, (r + g) / 2.0 - b]
            })
            .collect();
        let mut pull = vec![0.0f32; w * h];
        for r in [2usize, 5, 12] {
            let near: Vec<Vec<f32>> = (0..3)
                .map(|i| super::sky::blurred(c.iter().map(|v| v[i]).collect(), w, h, r))
                .collect();
            for (n, p) in pull.iter_mut().enumerate() {
                let d = |i: usize| (c[n][i] - near[i][n]).powi(2);
                *p += (d(0) + 2.0 * d(1) + 2.0 * d(2)).sqrt();
            }
        }
        // (how much there is to see in each: out of focus there's nothing)
        let grey = image::DynamicImage::ImageRgb8(fine).into_luma8();
        let g = |x: u32, y: u32| f32::from(grey.get_pixel(x, y)[0]) / 255.0;
        let detail = (0..w * h)
            .map(|n| {
                let (x0, y0) = ((n % w) as u32 * FINE, (n / w) as u32 * FINE);
                let mut sum = 0.0;
                for y in y0..(y0 + FINE).min(grey.height() - 1) {
                    for x in x0..(x0 + FINE).min(grey.width() - 1) {
                        sum += (g(x + 1, y) - g(x, y)).abs() + (g(x, y + 1) - g(x, y)).abs();
                    }
                }
                sum
            })
            .collect::<Vec<f32>>();
        let even = |v: Vec<f32>| {
            let mut all = v.clone();
            let top = all.len() * 97 / 100;
            let (_, t, _) = all.select_nth_unstable_by(top.min(v.len() - 1), f32::total_cmp);
            let t = t.max(1e-4);
            v.into_iter()
                .map(move |v| (v / t).min(1.0))
                .collect::<Vec<_>>()
        };
        let (pull, detail) = (even(pull), even(detail));
        let both = pull.iter().zip(&detail).map(|(p, d)| 0.65 * p + 0.35 * d);
        let both = super::sky::blurred(both.collect(), w, h, 1);
        // (what's the same all over draws nobody; and what's in the middle was meant)
        let mut all = both.clone();
        let at = all.len() * 45 / 100;
        let (_, usual, _) = all.select_nth_unstable_by(at, f32::total_cmp);
        let usual = *usual * 0.9;
        let mut cells: Vec<f32> = both
            .iter()
            .enumerate()
            .map(|(n, v)| {
                let x = ((n % w) as f32 + 0.5) / w as f32 - 0.5;
                let y = ((n / w) as f32 + 0.5) / h as f32 - 0.5;
                (v - usual).max(0.02) * (1.0 - 1.1 * (x * x + y * y))
            })
            .collect();
        let sum: f32 = cells.iter().sum();
        cells.iter_mut().for_each(|v| *v /= sum);
        let mut sums = vec![0.0f32; (w + 1) * (h + 1)];
        for y in 0..h {
            let mut row = 0.0;
            for x in 0..w {
                row += cells[y * w + x];
                sums[(y + 1) * (w + 1) + x + 1] = sums[y * (w + 1) + x + 1] + row;
            }
        }
        Pull {
            w,
            h,
            sums,
            level: horizon(&c, w, h),
        }
    }

    /// How much of it is left and above of there.
    fn upto(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (
            x.clamp(0.0, 1.0) * self.w as f32,
            y.clamp(0.0, 1.0) * self.h as f32,
        );
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w), (y0 + 1).min(self.h));
        let at = |x: usize, y: usize| self.sums[y * (self.w + 1) + x];
        let (fx, fy) = (x.fract(), y.fract());
        (at(x0, y0) * (1.0 - fx) + at(x1, y0) * fx) * (1.0 - fy)
            + (at(x0, y1) * (1.0 - fx) + at(x1, y1) * fx) * fy
    }

    fn within(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> f32 {
        self.upto(x1, y1) - self.upto(x0, y1) - self.upto(x1, y0) + self.upto(x0, y0)
    }

    /// The middle of it in there, in parts of that.
    fn middle(&self, c: &Crop) -> (f32, f32) {
        const N: usize = 8;
        let (mut x, mut y, mut all) = (0.0, 0.0, 1e-6);
        for i in 0..N {
            let (a, b) = (i as f32 / N as f32, (i + 1) as f32 / N as f32);
            let across = self.within(c.x + a * c.w, c.y, c.x + b * c.w, c.y + c.h);
            let down = self.within(c.x, c.y + a * c.h, c.x + c.w, c.y + b * c.h);
            x += across * (a + b) / 2.0;
            y += down * (a + b) / 2.0;
            all += across;
        }
        (x / all, y / all)
    }
}

/// The row where what's above and what's below differ most, if they do from one side to the other.
fn horizon(c: &[[f32; 3]], w: usize, h: usize) -> Option<f32> {
    let rows: Vec<[f32; 3]> = (0..h)
        .map(|y| {
            let mut m = [0.0; 3];
            for v in &c[y * w..(y + 1) * w] {
                (0..3).for_each(|i| m[i] += v[i] / w as f32);
            }
            m
        })
        .collect();
    let far = |a: [f32; 3], b: [f32; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let n = (h / 12).max(1);
    let mean = |r: &[[f32; 3]]| {
        let mut m = [0.0; 3];
        r.iter()
            .for_each(|v| (0..3).for_each(|i| m[i] += v[i] / r.len() as f32));
        m
    };
    let step = |y: usize| far(mean(&rows[y - n..y]), mean(&rows[y..y + n]));
    let best = (n..=h - n).max_by(|a, b| step(*a).total_cmp(&step(*b)))?;
    // (nearly everywhere, not only on average: a roof isn't a horizon)
    let there = (0..w)
        .filter(|x| {
            let col = |y: usize| c[y * w + x];
            let (up, down): (Vec<_>, Vec<_>) = (
                (best - n..best).map(col).collect(),
                (best..best + n).map(col).collect(),
            );
            far(mean(&up), mean(&down)) > 0.1
        })
        .count();
    (there > w * 7 / 10).then_some(best as f32 / h as f32)
}

/// Up to three crops, the best first: about who or what is in the photo, if that's clear, and else
/// about what draws the eye. `size`: the photo's, in pixels.
pub fn crops(seen: &[Seen], pull: &Pull, size: (u32, u32)) -> Vec<(Shape, Crop)> {
    let mut out = around(seen, size);
    for (s, shape, c) in by_eye(seen, pull, size) {
        if out.iter().all(|(_, o, _)| *o != shape) {
            // (after those that are about someone)
            out.push((s - 10.0, shape, c));
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.truncate(3);
    out.into_iter().map(|(_, s, c)| (s, c)).collect()
}

/// The shapes that aren't nearly the photo's own already, as width by height in parts of it.
fn shapes((w, h): (u32, u32)) -> impl Iterator<Item = (Shape, (f32, f32))> {
    let photo = w as f32 / h.max(1) as f32;
    [
        (Shape::AsItIs, photo),
        (Shape::FourFive, 0.8),
        (Shape::Square, 1.0),
        (Shape::Wide, 16.0 / 9.0),
    ]
    .into_iter()
    .filter(move |(s, ratio)| *s == Shape::AsItIs || (ratio / photo).ln().abs() >= 0.06)
    .map(move |(s, ratio)| {
        let r = ratio / photo;
        (s, if r >= 1.0 { (1.0, 1.0 / r) } else { (r, 1.0) })
    })
}

/// The best place for a crop, of all sizes and places.
fn best(full: (f32, f32), sizes: u32, score: impl Fn(&Crop) -> Option<f32>) -> Option<(f32, Crop)> {
    let mut best: Option<(f32, Crop)> = None;
    for size in 0..sizes {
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
    best
}

/// Crops that keep what draws the eye and leave out what doesn't.
fn by_eye(seen: &[Seen], pull: &Pull, size: (u32, u32)) -> Vec<(f32, Shape, Crop)> {
    if size.0.min(size.1) < 16 {
        return Vec::new();
    }
    let off = |v: f32, best: f32, by: f32| ((v - best) / by).powi(2);
    let third = |v: f32| {
        [1.0 / 3.0, 0.5, 2.0 / 3.0]
            .iter()
            .map(|t| (v - t).abs())
            .fold(1.0, f32::min)
    };
    let score = |c: &Crop| -> Option<f32> {
        let kept = pull.within(c.x, c.y, c.x + c.w, c.y + c.h);
        let area = c.w * c.h;
        // (more than half of what there is to see gone: that's another photo)
        if area < 0.2 || kept < 0.58 {
            return None;
        }
        // (what's worth seeing stays in, and what's dull may go)
        let mut s = 2.4 * kept - 0.9 * area;
        // (nothing worth seeing right at the side: it would be cut)
        let (bx, by) = (c.w * 0.04, c.h * 0.04);
        let inner = pull.within(c.x + bx, c.y + by, c.x + c.w - bx, c.y + c.h - by);
        s -= 0.8 * (kept - inner) / kept.max(0.05);
        let (x, y) = pull.middle(c);
        s -= 1.2 * (third(x) + third(y));
        if let Some(l) = pull.level {
            let at = (l - c.y) / c.h;
            // (a horizon goes at a third, not through the middle and not along the side)
            s -= 0.35
                * off(
                    (at - 1.0 / 3.0).abs().min((at - 2.0 / 3.0).abs()),
                    0.0,
                    0.17,
                )
                .min(1.5);
        }
        for r in seen {
            let part = r.within(c);
            // (nobody is cut, or left out who's more than someone far away)
            let much = match r.what {
                What::Thing => 0.5,
                _ => 1.6,
            };
            let gone = (1.0 - part) + 2.0 * part.min(1.0 - part);
            s -= much * gone * r.sure * r.area().sqrt().min(0.4) * 2.5;
        }
        Some(s)
    };
    let whole = score(&Crop::ALL).unwrap_or(0.0);
    shapes(size)
        .filter_map(|(shape, full)| {
            let (s, c) = best(full, 17, score)?;
            // (the same shape only when it's clearly better than the whole photo)
            let least = if shape == Shape::AsItIs {
                whole + 0.12
            } else {
                whole - 0.75
            };
            (s > least && c.w * c.h < 0.93).then_some((s, shape, c))
        })
        .collect()
}

/// Crops around someone or something.
fn around(seen: &[Seen], size: (u32, u32)) -> Vec<(f32, Shape, Crop)> {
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
    for (shape, full) in shapes(size) {
        // (nearly the whole photo is no suggestion)
        if let Some((s, c)) = best(full, 24, score)
            && s > -1.4
            && !(shape == Shape::AsItIs && c.w * c.h > 0.86)
        {
            out.push((s, shape, c));
        }
    }
    out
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

    fn about(all: &[Seen], size: (u32, u32)) -> Vec<(Shape, Crop)> {
        around(all, size)
            .into_iter()
            .map(|(_, s, c)| (s, c))
            .collect()
    }

    #[test]
    fn a_photo_of_a_place_gets_suggestions_too() {
        // (a dull sky, a darker ground, and one red flower to the right)
        let img = RgbImage::from_fn(600, 400, |x, y| {
            let far = (x as f32 - 420.0).hypot(y as f32 - 250.0);
            image::Rgb(match () {
                _ if far < 40.0 => [210, 30, 40],
                _ if y < 140 => [170, 185, 205],
                _ => [90, 110, 70],
            })
        });
        let pull = Pull::new(&img);
        assert!((pull.level.unwrap() - 0.35).abs() < 0.03);
        assert!((pull.within(0.0, 0.0, 1.0, 1.0) - 1.0).abs() < 1e-3);
        let all = crops(&[], &pull, (3000, 2000));
        assert_eq!(all.len(), 3, "{all:?}");
        for (_, c) in &all {
            assert!(c.x >= 0.0 && c.y >= 0.0 && c.x + c.w <= 1.0001 && c.y + c.h <= 1.0001);
            assert!(c.x < 0.62 && c.x + c.w > 0.78, "{c:?}");
            assert!(c.y < 0.52 && c.y + c.h > 0.73, "{c:?}");
        }
        // nothing at all to see, or hardly a photo: no matter what, it doesn't fall over
        for (w, h) in [(300, 200), (1, 1), (1, 900), (900, 2)] {
            let p = Pull::new(&RgbImage::new(w, h));
            crops(&[], &p, (w, h));
        }
    }

    #[test]
    fn whole_people_stay_in_with_room_to_look_into() {
        let size = (3000, 2000);
        let mut one = seen(What::Person, 0.42, 0.35, 0.56, 0.9);
        for (looks, more_right) in [(0.9, true), (-0.9, false)] {
            one.eyes = Some((0.42, looks));
            let all = about(&[one], size);
            assert!((2..=4).contains(&all.len()), "{all:?}");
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
        for (_, c) in about(&[main, other], (3000, 2000)) {
            let part = other.within(&c);
            assert!(!(0.1..0.9).contains(&part), "{part} {c:?}");
        }
    }

    #[test]
    fn nothing_to_go_by_nothing_offered() {
        assert!(about(&[], (3000, 2000)).is_empty());
        let far = seen(What::Animal, 0.5, 0.5, 0.53, 0.53);
        assert!(about(&[far], (3000, 2000)).is_empty());
        let all = seen(What::Person, 0.0, 0.0, 1.0, 1.0);
        assert!(about(&[all], (3000, 2000)).is_empty());
        assert!(about(&[seen(What::Person, 0.4, 0.4, 0.6, 0.6)], (0, 0)).len() < 5);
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
        let next = std::sync::atomic::AtomicUsize::new(0);
        let rows = std::sync::Mutex::new(std::collections::BTreeMap::new());
        std::thread::scope(|t| {
            for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
                t.spawn(|| {
                    while let Some((n, p)) = {
                        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        all.get(n).map(|p| (n, p))
                    } {
                        let Ok(img) = image::open(p) else { continue };
                        let img = img.into_rgb8();
                        let what = eyes.look(&img).unwrap();
                        let pull = Pull::new(&img);
                        let c = crops(&what, &pull, img.dimensions());
                        let first = around(&what, img.dimensions()).len();
                        let name = p.file_name().unwrap().to_string_lossy().into_owned();
                        println!("== {n} {name}: {} ({first} about someone)", c.len());
                        let mut row = RgbImage::new(480, 122);
                        let mut x = 0;
                        let mut put = |i: &RgbImage| {
                            let k = 118.0 / i.height() as f32;
                            let w = ((i.width() as f32 * k) as u32).min(210);
                            let s = image::imageops::thumbnail(i, w, w * i.height() / i.width());
                            image::imageops::replace(&mut row, &s, x, 0);
                            x += i64::from(s.width()) + 5;
                        };
                        put(&img);
                        for (_, c) in &c {
                            let (w, h) = (img.width() as f32, img.height() as f32);
                            let (cx, cy) = ((c.x * w) as u32, (c.y * h) as u32);
                            let (cw, ch) = ((c.w * w) as u32, (c.h * h) as u32);
                            put(&image::imageops::crop_imm(&img, cx, cy, cw, ch).to_image());
                        }
                        rows.lock().unwrap().insert(n, row);
                    }
                });
            }
        });
        let rows = rows.into_inner().unwrap();
        let mut sheet = RgbImage::new(1920, rows.len().div_ceil(4) as u32 * 122);
        for (i, r) in rows.values().enumerate() {
            image::imageops::replace(&mut sheet, r, i as i64 % 4 * 480, i as i64 / 4 * 122);
        }
        sheet.save(var("DDP_OUT")).unwrap();
    }
}
