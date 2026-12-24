// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Takes something out of a photo and fills in what could have been behind it: with LaMa, a small
//! model by Roman Suvorov and others (big-lama, Apache 2.0). On this PC only.
//!
//! It looks at a window around what's painted over, at its own size (512), and only what was
//! painted over changes. Its colours are the photo's own: it goes on with the numbers around the
//! hole, so there's nothing to convert, whatever profile they're meant in.

use drivedeck_core::tr;
use image::{GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};
use std::path::Path;
use tract_cores::multithread::{Executor, multithread_tract_scope};
use tract_fill::prelude::*;

use super::edit::Mark;
use super::fetch::File;

/// What it's called in the steps of an edit.
pub const NAME: &str = "big-lama";
/// Its numbers, as they've been shared since 2022. How they go together is in
/// `assets/models/eraser.onnx` (made and compared with the original by tools/make-eraser.py),
/// which says where in this file each of them is.
pub const FILES: [File; 1] = [File {
    name: "big-lama.pt",
    link: "https://github.com/Sanster/models/releases/download/add_big_lama/big-lama.pt",
    sum: "344c77bbcb158f17dd143070d1e789f38a66c04202311ae3a258ef66667a9ea9",
    size: 205_669_692,
}];
const PLAN: &[u8] = include_bytes!("../../assets/models/eraser.onnx");
const SIDE: u32 = 512;

pub struct Eraser {
    plan: Arc<TypedRunnableModel>,
    cores: Executor,
}

impl Eraser {
    /// Takes a few seconds, and 600 MB of memory for as long as it's there.
    pub fn open(dir: &Path) -> Result<Self, String> {
        let plan = || -> TractResult<_> {
            let onnx = tract_fill::onnx();
            let how = onnx.proto_model_for_read(&mut &PLAN[..])?;
            onnx.parse(&how, dir.to_str())?
                .model
                .into_optimized()?
                .into_runnable()
        };
        let n = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Self {
            plan: plan().map_err(|e| tr!("The files can't be used: {}", e))?,
            cores: Executor::multithread(n.min(16)),
        })
    }

    /// `hole`: anything but black is filled in. Both are `SIDE` each way.
    pub fn fill(&self, img: &RgbImage, hole: &GrayImage) -> Option<RgbImage> {
        let side = SIDE as usize;
        let picture = tract_ndarray::Array4::from_shape_fn((1, 3, side, side), |(_, c, y, x)| {
            f32::from(img.get_pixel(x as u32, y as u32)[c]) / 255.0
        });
        let mask = tract_ndarray::Array4::from_shape_fn((1, 1, side, side), |(_, _, y, x)| {
            f32::from(u8::from(hole.get_pixel(x as u32, y as u32)[0] > 0))
        });
        let of = tvec!(Tensor::from(picture).into(), Tensor::from(mask).into());
        let out = multithread_tract_scope(self.cores.clone(), || self.plan.run(of)).ok()?;
        let out = out.first()?.to_plain_array_view::<f32>().ok()?;
        if out.shape() != [1, 3, side, side] || out.iter().any(|v| !v.is_finite()) {
            return None;
        }
        Some(RgbImage::from_fn(SIDE, SIDE, |x, y| {
            Rgb([0, 1, 2].map(|c| {
                let v = out[[0, c, y as usize, x as usize]];
                (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
            }))
        }))
    }
}

/// What's there instead of something that was taken out: kept with the step, so that the photo
/// never changes because the model did.
pub struct Patch {
    /// Where it goes, in the pixels of a photo of the size `of`.
    pub at: (u32, u32),
    pub of: (u32, u32),
    /// In the photo's own colours. See-through where the photo stays as it was.
    pub picture: RgbaImage,
    /// The same as sRGB, for the screen. None: they're the same.
    pub shown: Option<RgbaImage>,
    /// What was painted over, and what filled it in.
    pub marks: Vec<Mark>,
    pub by: &'static str,
}

/// (one is only ever the same as itself: two that look alike are still two steps)
impl PartialEq for Patch {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl std::fmt::Debug for Patch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (w, h) = self.picture.dimensions();
        write!(f, "{w} × {h} at {:?} by {}", self.at, self.by)
    }
}

impl Patch {
    /// Puts it into the photo, or into a smaller copy of it.
    pub fn put(&self, img: &mut RgbaImage, for_screen: bool) {
        let from = self.shown.as_ref().filter(|_| for_screen);
        let from = from.unwrap_or(&self.picture);
        self.each(img, from, |to, p| {
            let a = u32::from(p[3]);
            for c in 0..3 {
                to[c] = ((u32::from(p[c]) * a + u32::from(to[c]) * (255 - a) + 127) / 255) as u8;
            }
        });
    }

    /// The same place in a photo's HDR layer goes on like what's around it: else what's gone would
    /// still glow there.
    pub fn heal(&self, layer: &mut RgbaImage) {
        let mut hole = GrayImage::new(layer.width(), layer.height());
        let mut any = false;
        let mut wide = RgbaImage::new(layer.width(), layer.height());
        self.each(&mut wide, &self.picture, |to, p| to[3] = p[3]);
        for (h, p) in hole.pixels_mut().zip(wide.pixels()) {
            h[0] = if p[3] > 0 { 255 } else { 0 };
            any |= p[3] > 0;
        }
        if any {
            // (a layer is often four times smaller: one more pixel, for what shines over the edge)
            go_on(layer, &grown(&hole, 2));
        }
    }

    /// Every pixel of `img` it covers, with what it has there.
    fn each(&self, img: &mut RgbaImage, from: &RgbaImage, f: impl Fn(&mut Rgba<u8>, Rgba<u8>)) {
        let (w, h) = img.dimensions();
        let (sx, sy) = (
            f64::from(w) / f64::from(self.of.0),
            f64::from(h) / f64::from(self.of.1),
        );
        if (w, h) == self.of {
            for (x, y, p) in from.enumerate_pixels() {
                if let Some(to) = img.get_pixel_mut_checked(self.at.0 + x, self.at.1 + y)
                    && p[3] > 0
                {
                    f(to, *p);
                }
            }
            return;
        }
        // (made about as small as it'll be first, so that no pixel is left out)
        let size = |v: u32, s: f64| ((f64::from(v) * s).round() as u32).max(1);
        let (nw, nh) = (size(from.width(), sx), size(from.height(), sy));
        let small = image::imageops::resize(from, nw, nh, image::imageops::FilterType::Triangle);
        let (x0, y0) = (f64::from(self.at.0) * sx, f64::from(self.at.1) * sy);
        for y in y0.round() as u32..(y0.round() as u32 + nh).min(h) {
            for x in x0.round() as u32..(x0.round() as u32 + nw).min(w) {
                let p = *small.get_pixel(x - x0.round() as u32, y - y0.round() as u32);
                if p[3] > 0 {
                    f(img.get_pixel_mut(x, y), p);
                }
            }
        }
    }
}

/// The part of the photo it looks at, for something this big in there.
fn window((x0, y0, x1, y1): (u32, u32, u32, u32), (w, h): (u32, u32)) -> (u32, u32, u32, u32) {
    // (about as much around it as it's big itself: that's what the filling is made from)
    let big = (x1 - x0).max(y1 - y0);
    let side = (big * 2 + 32).max(SIDE);
    let along = |from: u32, to: u32, all: u32| {
        let side = side.min(all);
        let from = i64::from(from + to) / 2 - i64::from(side) / 2;
        (from.clamp(0, i64::from(all - side)) as u32, side)
    };
    let ((x, ww), (y, wh)) = (along(x0, x1, w), along(y0, y1, h));
    (x, y, ww, wh)
}

/// Takes out what's painted over. `photo`: all of it, in its own colours, `icc` being which.
/// None: nothing of the photo was painted over, or the model had no answer.
pub fn erase(photo: &RgbaImage, icc: Option<&[u8]>, marks: &[Mark], by: &Eraser) -> Option<Patch> {
    erase_with(photo, icc, marks, NAME, |i, h| by.fill(i, h))
}

/// The same, filled in by something else: `by` is what that's called. It gets a picture and a hole
/// of `SIDE` each way.
pub fn erase_with(
    photo: &RgbaImage,
    icc: Option<&[u8]>,
    marks: &[Mark],
    by: &'static str,
    fill: impl Fn(&RgbImage, &GrayImage) -> Option<RgbImage>,
) -> Option<Patch> {
    use image::imageops::{self, FilterType};
    let (w, h) = photo.dimensions();
    let (fw, fh) = (w as f32, h as f32);
    let short = fw.min(fh);
    let (mut x0, mut y0, mut x1, mut y1) = (fw, fh, 0f32, 0f32);
    for m in marks {
        let r = m.width * short / 2.0;
        for (x, y) in &m.points {
            x0 = x0.min(x * fw - r);
            y0 = y0.min(y * fh - r);
            x1 = x1.max(x * fw + r);
            y1 = y1.max(y * fh + r);
        }
    }
    let (x0, y0) = (x0.max(0.0), y0.max(0.0));
    let (x1, y1) = (x1.min(fw), y1.min(fh));
    if x1 - x0 < 1.0 || y1 - y0 < 1.0 {
        return None;
    }
    let whole = |a: f32| a as u32;
    let bounds = (
        whole(x0),
        whole(y0),
        whole(x1.ceil()).min(w),
        whole(y1.ceil()).min(h),
    );
    let (wx, wy, ww, wh) = window(bounds, (w, h));

    // what's painted over, not finer than anyone paints
    let k = (1024.0 / ww.max(wh) as f32).min(1.0);
    let of = |v: u32| ((v as f32 * k).round() as u32).max(1);
    let painted = painted(
        marks,
        (fw * k, fh * k),
        (wx as f32 * k, wy as f32 * k),
        (of(ww), of(wh)),
    )?;
    // (a little more than that: nobody follows an edge exactly)
    let more = (ww.max(wh) as f32 * k / 110.0).max(3.0) as u32;
    let core = grown(&painted, more);
    let hole = grown(&core, more);
    let soft = imageops::fast_blur(&core, more as f32 * 0.45);

    // the window at the size it knows, the rest of the square mirrored
    let s = SIDE as f32 / ww.max(wh) as f32;
    let s = s.min(1.0);
    let of = |v: u32| ((v as f32 * s).round() as u32).clamp(1, SIDE);
    let (sw, sh) = (of(ww), of(wh));
    let part = imageops::crop_imm(photo, wx, wy, ww, wh).to_image();
    let part = image::DynamicImage::ImageRgba8(part).into_rgb8();
    let small = if (sw, sh) == (ww, wh) {
        part.clone()
    } else {
        imageops::resize(&part, sw, sh, FilterType::Triangle)
    };
    let small_hole = imageops::resize(&hole, sw, sh, FilterType::Triangle);
    let mirrored = |v: u32, n: u32| {
        let v = v % (2 * n);
        if v < n { v } else { 2 * n - 1 - v }
    };
    let square = RgbImage::from_fn(SIDE, SIDE, |x, y| {
        *small.get_pixel(mirrored(x, sw), mirrored(y, sh))
    });
    let square_hole = GrayImage::from_fn(SIDE, SIDE, |x, y| {
        *small_hole.get_pixel(mirrored(x, sw), mirrored(y, sh))
    });
    let filled = fill(&square, &square_hole)?;
    let filled = imageops::crop_imm(&filled, 0, 0, sw, sh).to_image();
    // (made small, and as sharp as the photo again)
    let wide_hole = imageops::resize(&hole, ww, wh, FilterType::Triangle);
    let mut filled = super::texture::sharpen(&part, &wide_hole, &filled);
    let cover = if (ww, wh) == soft.dimensions() {
        soft
    } else {
        imageops::resize(&soft, ww, wh, FilterType::Triangle)
    };
    grain(&mut filled, &part, &wide_hole);

    // only as much of it as there's something to see in
    let (mut a0, mut b0, mut a1, mut b1) = (ww, wh, 0, 0);
    for (x, y, p) in cover.enumerate_pixels() {
        if p[0] > 0 {
            (a0, b0, a1, b1) = (a0.min(x), b0.min(y), a1.max(x + 1), b1.max(y + 1));
        }
    }
    if a0 >= a1 {
        return None;
    }
    let picture = RgbaImage::from_fn(a1 - a0, b1 - b0, |x, y| {
        let Rgb([r, g, b]) = *filled.get_pixel(a0 + x, b0 + y);
        Rgba([r, g, b, cover.get_pixel(a0 + x, b0 + y)[0]])
    });
    let shown = icc.is_some().then(|| {
        let i = image::DynamicImage::ImageRgba8(picture.clone());
        super::colours::to_srgb(i, icc).into_rgba8()
    });
    Some(Patch {
        at: (wx + a0, wy + b0),
        of: (w, h),
        shown: shown.filter(|s| *s != picture),
        picture,
        marks: marks.to_vec(),
        by,
    })
}

/// What the brush went over, and what it went all the way around: white. `photo` is as big as it is
/// here, and the window starts at `from`.
fn painted(
    marks: &[Mark],
    photo: (f32, f32),
    from: (f32, f32),
    (w, h): (u32, u32),
) -> Option<GrayImage> {
    use tiny_skia::*;
    let mut to = Pixmap::new(w, h)?;
    let mut paint = Paint {
        anti_alias: false,
        ..Paint::default()
    };
    paint.set_color_rgba8(255, 255, 255, 255);
    for m in marks {
        let stroke = Stroke {
            width: (m.width * photo.0.min(photo.1)).max(1.0),
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        if let Some(p) = m.path(photo.0, photo.1) {
            to.stroke_path(
                &p,
                &paint,
                &stroke,
                Transform::from_translate(-from.0, -from.1),
                None,
            );
        }
    }
    let mut out = GrayImage::from_fn(w, h, |x, y| Luma([to.pixel(x, y).map_or(0, |p| p.alpha())]));
    // (from the sides inwards: what can't be reached is inside something drawn around it)
    let mut open: Vec<(u32, u32)> = (0..w)
        .flat_map(|x| [(x, 0), (x, h - 1)])
        .chain((0..h).flat_map(|y| [(0, y), (w - 1, y)]))
        .collect();
    while let Some((x, y)) = open.pop() {
        let p = out.get_pixel_mut(x, y);
        if p[0] != 0 {
            continue;
        }
        p[0] = 1;
        for (dx, dy) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
            if let (Some(x), Some(y)) = (x.checked_add_signed(dx), y.checked_add_signed(dy))
                && x < w
                && y < h
            {
                open.push((x, y));
            }
        }
    }
    for p in out.pixels_mut() {
        p[0] = if p[0] == 1 { 0 } else { 255 };
    }
    Some(out)
}

/// White reaches this much further, in every direction.
fn grown(img: &GrayImage, by: u32) -> GrayImage {
    let (w, h) = img.dimensions();
    // (one way, then the other; how far the last and the next white are is enough)
    let along = |n: u32, white: &dyn Fn(u32) -> bool, set: &mut dyn FnMut(u32)| {
        let mut left = 0;
        for i in 0..n {
            left = if white(i) {
                by + 1
            } else {
                left.saturating_sub(1)
            };
            if left > 0 {
                set(i);
            }
        }
        left = 0;
        for i in (0..n).rev() {
            left = if white(i) {
                by + 1
            } else {
                left.saturating_sub(1)
            };
            if left > 0 {
                set(i);
            }
        }
    };
    let mut across = GrayImage::new(w, h);
    for y in 0..h {
        along(w, &|x| img.get_pixel(x, y)[0] > 127, &mut |x| {
            across.put_pixel(x, y, Luma([255]));
        });
    }
    let mut out = GrayImage::new(w, h);
    for x in 0..w {
        along(h, &|y| across.get_pixel(x, y)[0] > 127, &mut |y| {
            out.put_pixel(x, y, Luma([255]));
        });
    }
    out
}

/// How much every pixel differs from its neighbours, usually: a sensor's grain. (The middle of all of them:
/// edges and leaves are the few that differ more.)
fn roughness(img: &RgbImage, of: impl Fn(u32, u32) -> bool) -> f32 {
    let (w, h) = img.dimensions();
    let l = |x: u32, y: u32| {
        let p = img.get_pixel(x, y);
        (i32::from(p[0]) + 2 * i32::from(p[1]) + i32::from(p[2])) * 4
    };
    let mut all = Vec::new();
    let step = (((w * h) as f32 / 60_000.0).sqrt() as u32).max(1);
    for y in (1..h.max(2) - 1).step_by(step as usize) {
        for x in (1..w.max(2) - 1).step_by(step as usize) {
            if of(x, y) {
                let near = (l(x - 1, y) + l(x + 1, y) + l(x, y - 1) + l(x, y + 1)) / 4;
                all.push((l(x, y) - near).abs());
            }
        }
    }
    if all.len() < 50 {
        return 0.0;
    }
    let mid = all.len() / 2;
    let (_, m, _) = all.select_nth_unstable(mid);
    // (to what one pixel by itself has: its four neighbours have some too)
    *m as f32 / 16.0 * 1.4826 / 1.118
}

/// The filling is smoother than what a camera takes: it gets what's missing of the photo's grain.
fn grain(filled: &mut RgbImage, photo: &RgbImage, hole: &GrayImage) {
    let there = roughness(photo, |x, y| hole.get_pixel(x, y)[0] == 0);
    let here = roughness(filled, |x, y| hole.get_pixel(x, y)[0] == 255);
    let missing = (there * there - here * here).max(0.0).sqrt().min(7.0);
    if missing < 0.4 {
        return;
    }
    // (chance, but the same every time)
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut chance = || {
        let mut sum = 0.0;
        for _ in 0..4 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            sum += (seed >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        // (four of them together are as spread as 0.577)
        sum / 0.577
    };
    for (p, h) in filled.pixels_mut().zip(hole.pixels()) {
        if h[0] == 0 {
            continue;
        }
        let all = chance() * missing * 0.95;
        for c in &mut p.0 {
            let v = f32::from(*c) + all + chance() * missing * 0.3;
            *c = (v + 0.5).clamp(0.0, 255.0) as u8;
        }
    }
}

/// Fills a hole with what's around it, evenly: from ever smaller copies of the picture, where
/// it gets ever smaller, back up.
pub(super) fn go_on(img: &mut RgbaImage, hole: &GrayImage) {
    type Level = (u32, u32, Vec<[f32; 5]>);
    let (w, h) = img.dimensions();
    let first = img.pixels().zip(hole.pixels()).map(|(p, m)| {
        if m[0] > 0 {
            [0.0; 5]
        } else {
            let [r, g, b, a] = p.0.map(f32::from);
            [r, g, b, a, 1.0]
        }
    });
    let mut levels: Vec<Level> = vec![(w, h, first.collect())];
    while let Some((w, h, from)) = levels.last()
        && from.iter().any(|p| p[4] == 0.0)
        && *w.max(h) > 1
    {
        let (nw, nh) = (w.div_ceil(2), h.div_ceil(2));
        let mut to = vec![[0.0f32; 5]; (nw * nh) as usize];
        for (i, p) in from.iter().enumerate() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let t = &mut to[(y / 2 * nw + x / 2) as usize];
            for (t, p) in t.iter_mut().zip(p) {
                *t += p;
            }
        }
        for t in &mut to {
            let n = t[4];
            if n > 0.0 {
                t.iter_mut().for_each(|v| *v /= n);
            }
        }
        levels.push((nw, nh, to));
    }
    while levels.len() > 1 {
        let Some((sw, sh, small)) = levels.pop() else {
            break;
        };
        let Some((w, _, to)) = levels.last_mut() else {
            break;
        };
        for (i, p) in to.iter_mut().enumerate() {
            if p[4] > 0.0 {
                continue;
            }
            let (x, y) = (i as u32 % *w, i as u32 / *w);
            // (between the four nearest)
            let at = |v: u32, n: u32| {
                let v = ((v as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (n - 1) as f32);
                (v as u32, (v as u32 + 1).min(n - 1), v.fract())
            };
            let ((xa, xb, fx), (ya, yb, fy)) = (at(x, sw), at(y, sh));
            for (c, v) in p.iter_mut().enumerate().take(4) {
                let of = |x: u32, y: u32| small[(y * sw + x) as usize][c];
                let up = of(xa, ya) * (1.0 - fx) + of(xb, ya) * fx;
                let down = of(xa, yb) * (1.0 - fx) + of(xb, yb) * fx;
                *v = up * (1.0 - fy) + down * fy;
            }
            p[4] = 1.0;
        }
    }
    for ((p, m), v) in img.pixels_mut().zip(hole.pixels()).zip(&levels[0].2) {
        if m[0] > 0 {
            for c in 0..4 {
                p[c] = (v[c] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::edit::{Edit, Pen};
    use super::*;

    fn line(points: Vec<(f32, f32)>, width: f32) -> Mark {
        Mark {
            pen: Pen::Pen,
            colour: [0; 3],
            width,
            points,
        }
    }

    /// Stands in for the model: all one colour where the hole is.
    fn green(img: &RgbImage, hole: &GrayImage) -> Option<RgbImage> {
        let mut out = img.clone();
        for (p, h) in out.pixels_mut().zip(hole.pixels()) {
            if h[0] > 0 {
                *p = Rgb([0, 200, 0]);
            }
        }
        Some(out)
    }

    #[test]
    fn only_what_is_painted_over_changes() {
        let photo = RgbaImage::from_fn(1500, 1000, |x, y| {
            Rgba([(x % 251) as u8, (y % 241) as u8, 90, 255])
        });
        let marks = [line(vec![(0.2, 0.5), (0.24, 0.5)], 0.05)];
        let p = erase_with(&photo, None, &marks, "", green).unwrap();
        assert!(p.shown.is_none());
        let mut done = photo.clone();
        p.put(&mut done, false);
        let near = |p: &Rgba<u8>| p[0] < 25 && p[1] > 170 && p[2] < 25;
        for x in [280, 300, 330, 360, 380] {
            assert!(
                near(done.get_pixel(x, 500)),
                "{x} {:?}",
                done.get_pixel(x, 500)
            );
        }
        for (x, y, q) in done.enumerate_pixels() {
            if !(230..430).contains(&x) || !(430..570).contains(&y) {
                assert_eq!(q, photo.get_pixel(x, y), "{x} {y}");
            }
        }
        // a smaller copy changes at the same place
        let mut small = image::imageops::thumbnail(&photo, 750, 500);
        let was = small.clone();
        p.put(&mut small, true);
        assert!(near(small.get_pixel(165, 250)));
        assert_eq!(small.get_pixel(400, 250), was.get_pixel(400, 250));
        assert_eq!(small.get_pixel(165, 330), was.get_pixel(165, 330));
        // and it's a step of its own, that can go again
        let e = Edit {
            gone: vec![p.into()],
            ..Edit::default()
        };
        assert_eq!(e.steps().len(), 1);
        assert_eq!(e.apply(photo), done);
        assert!(e.without(0).is_nothing());
    }

    #[test]
    fn a_wide_colour_photo_is_filled_in_its_own_colours() {
        let p3 = super::super::colours::p3().unwrap();
        let photo = RgbaImage::from_pixel(700, 600, Rgba([200, 60, 60, 255]));
        let over = [line(vec![(0.5, 0.5)], 0.1)];
        let p = erase_with(&photo, Some(&p3), &over, "", green).unwrap();
        let (mut own, mut screen) = (photo.clone(), photo.clone());
        p.put(&mut own, false);
        p.put(&mut screen, true);
        // (the same green, in sRGB's numbers: it has less red than sRGB can say)
        assert!(own.get_pixel(350, 300)[1].abs_diff(200) < 8);
        assert!(screen.get_pixel(350, 300)[1] > own.get_pixel(350, 300)[1]);
        assert_eq!(own.get_pixel(10, 10), photo.get_pixel(10, 10));
    }

    #[test]
    fn what_is_drawn_around_goes_too() {
        let ring: Vec<_> = (0..=40)
            .map(|i| {
                let a = i as f32 / 40.0 * std::f32::consts::TAU;
                (0.5 + a.cos() * 0.2, 0.5 + a.sin() * 0.2)
            })
            .collect();
        let of = |m: Mark| painted(&[m], (400.0, 400.0), (0.0, 0.0), (400, 400)).unwrap();
        let all = of(line(ring.clone(), 0.01));
        assert_eq!(all.get_pixel(200, 200)[0], 255);
        assert_eq!(all.get_pixel(20, 200)[0], 0);
        let open = of(line(ring[..36].to_vec(), 0.01));
        assert_eq!(open.get_pixel(200, 200)[0], 0);
    }

    #[test]
    fn small_photos_edges_and_nothing_at_all() {
        let photo = RgbaImage::from_pixel(60, 20, Rgba([9, 9, 9, 255]));
        let p = erase_with(&photo, None, &[line(vec![(0.0, 0.0)], 0.4)], "", green).unwrap();
        assert_eq!((p.at, p.of), ((0, 0), (60, 20)));
        let away = [line(vec![(1.5, 1.5)], 0.1)];
        assert!(erase_with(&photo, None, &away, "", green).is_none());
        assert!(erase_with(&photo, None, &[], "", green).is_none());
        let all = [line(vec![(0.0, 0.5), (1.0, 0.5)], 3.0)];
        assert!(erase_with(&photo, None, &all, "", green).is_some());
        for (w, h) in [(8000, 6000), (6000, 300), (300, 200), (513, 512)] {
            for b in [
                (0, 0, 1, 1),
                (w - 1, h - 1, w, h),
                (0, 0, w, h),
                (w / 2, 0, w / 2 + 9, h),
            ] {
                let (x, y, ww, wh) = window(b, (w, h));
                assert!(x + ww <= w && y + wh <= h && ww > 0 && wh > 0);
                assert!(x <= b.0 && y <= b.1 && x + ww >= b.2 && y + wh >= b.3);
            }
        }
    }

    #[test]
    fn the_bright_layer_goes_on_evenly() {
        let mut layer = RgbaImage::from_fn(200, 100, |x, _| Rgba([(50 + x / 2) as u8; 4]));
        for y in 40..60 {
            for x in 90..110 {
                layer.put_pixel(x, y, Rgba([255; 4]));
            }
        }
        let photo = RgbaImage::from_pixel(800, 400, Rgba([9, 9, 9, 255]));
        let over = [line(vec![(0.5, 0.45), (0.5, 0.55)], 0.3)];
        let p = erase_with(&photo, None, &over, "", green).unwrap();
        p.heal(&mut layer);
        for (x, y) in [(100, 50), (92, 42), (108, 58)] {
            let v = layer.get_pixel(x, y)[0];
            assert!(v.abs_diff((50 + x / 2) as u8) < 12, "{x} {y}: {v}");
        }
        assert_eq!(layer.get_pixel(5, 5)[0], 52);
    }

    #[test]
    fn the_filling_gets_the_grain_of_the_photo() {
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 28) as u8
        };
        let photo = RgbImage::from_fn(300, 300, |_, _| Rgb([100 + noise(); 3]));
        let hole = GrayImage::from_fn(300, 300, |x, _| Luma([if x > 150 { 255 } else { 0 }]));
        let mut filled = RgbImage::from_pixel(300, 300, Rgb([107; 3]));
        grain(&mut filled, &photo, &hole);
        let of = |i: &RgbImage, right: bool| roughness(i, |x, _| (x > 150) == right);
        let (there, here) = (of(&photo, false), of(&filled, true));
        assert!((here / there - 1.0).abs() < 0.25, "{there} {here}");
        assert_eq!(filled.get_pixel(20, 20).0, [107; 3]);
    }

    /// DDP_ERASER: a folder with big-lama.pt; DDP_IMG, DDP_MASK, DDP_OUT.
    #[test]
    #[ignore = "needs 206 MB of files"]
    fn takes_something_out() {
        let var = |k: &str| std::path::PathBuf::from(std::env::var_os(k).unwrap());
        let e = Eraser::open(&var("DDP_ERASER")).unwrap();
        let img = image::open(var("DDP_IMG")).unwrap().into_rgba8();
        let marks: Vec<Mark> = std::env::var("DDP_MARKS")
            .unwrap()
            .split('/')
            .map(|m| {
                let v: Vec<f32> = m.split(',').map(|v| v.parse().unwrap()).collect();
                line(
                    v[1..]
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|p| (p[0], p[1]))
                        .collect(),
                    v[0],
                )
            })
            .collect();
        let t = std::time::Instant::now();
        let p = erase(&img, None, &marks, &e).unwrap();
        println!("{p:?} in {:?}", t.elapsed());
        let mut out = img;
        p.put(&mut out, false);
        image::DynamicImage::ImageRgba8(out)
            .into_rgb8()
            .save(var("DDP_OUT"))
            .unwrap();
    }
}
