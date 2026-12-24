// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Makes what the eraser filled in as sharp as the photo around it. The model works on a small
//! copy, so what it makes is soft in a big photo. It knows what belongs there, though, and the rest
//! of the photo knows how that looks up close: for every little part of the filling, the place
//! that looks most like it when it's just as soft is found, and its detail is used. Step by step, from
//! small to full size, each time looking also at what was made next to it, so that it goes
//! together. (After Wexler, Shechtman and Irani, 2007, and PatchMatch by Barnes and others, 2009.)

use image::imageops::{self, FilterType};
use image::{GrayImage, Rgb, RgbImage};

/// Half of a patch: it's 7 by 7 pixels.
const R: usize = 3;
const PATCH: usize = 2 * R + 1;
/// Patches are looked up for every second pixel, across and down: every pixel is in many.
const STEP: usize = 2;
/// How often all of them are looked up and put together, for each size.
const ROUNDS: usize = 4;

/// The biggest it works on, in pixels. (The rest of the way, as from 24 megapixels to 100, is
/// enlarged: it'd take minutes and many GB of memory, and phones make those up from fewer, too.)
const MOST: u64 = 26_000_000;

/// What fills the hole in `photo`, as big as that. `small`: the photo as the model gave it back,
/// smaller. `hole`: anything but black, as big as the photo.
pub(super) fn sharpen(photo: &RgbImage, hole: &GrayImage, small: &RgbImage) -> RgbImage {
    let (w, h) = photo.dimensions();
    let long = |(w, h): (u32, u32)| w.max(h) as f32;
    let up = long((w, h)) / long(small.dimensions()).max(1.0);
    // (about twice as big each time)
    let times = (up.log2() - 0.2).ceil().max(0.0) as i32;
    let mut made = small.clone();
    if times > 0 {
        livelier(&mut made, hole);
    }
    let mut from = None;
    for n in (0..times).rev() {
        let side = |v: u32| ((v as f32 * 0.5f32.powi(n)).round() as u32).max(1);
        let size = if n == 0 { (w, h) } else { (side(w), side(h)) };
        if u64::from(size.0) * u64::from(size.1) > MOST {
            break;
        }
        let Some((next, places)) = one_size_up(photo, hole, &made, size, from) else {
            break;
        };
        made = next;
        from = Some(places);
    }
    if made.dimensions() == (w, h) {
        made
    } else {
        imageops::resize(&made, w, h, FilterType::CatmullRom)
    }
}

/// Where in the photo each pixel's detail is from, at one size. (0, 0): nowhere, it's its own.
struct Places {
    w: usize,
    h: usize,
    of: Vec<(u32, u32)>,
}

/// What a patch is filled with: the middle of another, and how much the two differ.
type Like = (u32, u32, u32);

struct Level {
    w: usize,
    h: usize,
    /// The photo, with what's been made so far in the hole.
    sharp: Vec<u8>,
    /// The same, only as sharp as the size before.
    soft: Vec<u8>,
    inside: Vec<bool>,
    /// The middles of the patches with nothing of the hole in them.
    whole: Vec<bool>,
}

impl Level {
    fn differ(&self, of: &[u8], a: (usize, usize), b: (usize, usize), most: u32) -> u32 {
        let mut sum = 0;
        for y in 0..PATCH {
            let row = |(px, py): (usize, usize)| {
                let at = ((py + y - R) * self.w + px - R) * 3;
                &of[at..at + PATCH * 3]
            };
            let differ = |(a, b): (&u8, &u8)| u32::from(a.abs_diff(*b)).pow(2);
            sum += row(a).iter().zip(row(b)).map(differ).sum::<u32>();
            if sum >= most {
                break;
            }
        }
        sum
    }

    /// `first`: nothing sharp has been made yet, only what's soft can tell.
    fn cost(&self, a: (usize, usize), b: (usize, usize), first: bool, most: u32) -> u32 {
        let soft = self.differ(&self.soft, a, b, most);
        if first || soft >= most {
            return soft;
        }
        soft + self.differ(&self.sharp, a, b, most - soft)
    }
}

fn one_size_up(
    photo: &RgbImage,
    hole: &GrayImage,
    made: &RgbImage,
    (w, h): (u32, u32),
    from: Option<Places>,
) -> Option<(RgbImage, Places)> {
    let filter = FilterType::Triangle;
    let real = if (w, h) == photo.dimensions() {
        photo.clone()
    } else {
        imageops::resize(photo, w, h, filter)
    };
    let gone = imageops::resize(hole, w, h, filter);
    // (all of it as soft as the filling is: only then can the two be compared)
    let (mw, mh) = made.dimensions();
    let mut last = imageops::resize(&real, mw, mh, filter);
    let was = imageops::resize(hole, mw, mh, filter);
    into(&mut last, made, &was);
    let soft = imageops::resize(&last, w, h, FilterType::CatmullRom);
    let mut sharp = real;
    into(&mut sharp, &soft, &gone);

    let (w, h) = (w as usize, h as usize);
    let inside: Vec<bool> = gone.pixels().map(|p| p[0] > 0).collect();
    let near = near_hole(&inside, w, h);
    let whole = |i: usize| {
        let (x, y) = (i % w, i / w);
        x >= R && y >= R && x + R < w && y + R < h && !near[i]
    };
    let whole: Vec<bool> = (0..w * h).map(whole).collect();
    let few = (w * h / 200_000).max(1);
    let any: Vec<(u32, u32)> = (0..w * h)
        .step_by(few)
        .filter(|i| whole[*i])
        .map(|i| ((i % w) as u32, (i / w) as u32))
        .collect();
    // (hardly anything left to take detail from)
    if any.len() < 50 {
        return None;
    }
    let mut level = Level {
        w,
        h,
        sharp: sharp.into_raw(),
        soft: soft.into_raw(),
        inside,
        whole,
    };
    let grid = Grid::new(&level, &near);
    let mut like = grid.start(&level, &any, from.as_ref());
    for round in 0..ROUNDS {
        for sweep in 0..if round == 0 { 4 } else { 2 } {
            grid.look(&level, &any, &mut like, round, sweep);
        }
        grid.together(&mut level, &like, round + 1 == ROUNDS);
    }
    let places = grid.places(&level, &like);
    let mut next = RgbImage::from_raw(w as u32, h as u32, level.sharp)?;
    keep_light(&mut next, &last, &gone);
    Some((next, places))
}

/// Puts `from` into the hole.
fn into(to: &mut RgbImage, from: &RgbImage, hole: &GrayImage) {
    for ((t, f), h) in to.pixels_mut().zip(from.pixels()).zip(hole.pixels()) {
        if h[0] > 0 {
            *t = *f;
        }
    }
}

/// Light and colour stay what the model said: only the detail is from elsewhere.
fn keep_light(made: &mut RgbImage, last: &RgbImage, hole: &GrayImage) {
    let (w, h) = last.dimensions();
    let seen = imageops::resize(made, w, h, FilterType::Triangle);
    let mut off = image::ImageBuffer::<Rgb<f32>, Vec<f32>>::new(w, h);
    for ((o, l), s) in off.pixels_mut().zip(last.pixels()).zip(seen.pixels()) {
        for c in 0..3 {
            o[c] = (f32::from(l[c]) - f32::from(s[c])) * 0.6;
        }
    }
    let off = imageops::resize(&off, made.width(), made.height(), FilterType::Triangle);
    for ((m, o), h) in made.pixels_mut().zip(off.pixels()).zip(hole.pixels()) {
        if h[0] > 0 {
            for c in 0..3 {
                m[c] = (f32::from(m[c]) + o[c] + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Whether a patch around there has anything of the hole in it.
fn near_hole(inside: &[bool], w: usize, h: usize) -> Vec<bool> {
    let along = |from: &[bool], n: usize, line: &dyn Fn(usize) -> usize, to: &mut [bool]| {
        let mut left = 0;
        // (the end of the line first: what's R ahead counts too)
        for i in 0..n + R {
            left = if i < n && from[line(i)] {
                PATCH
            } else {
                left.saturating_sub(1)
            };
            if i >= R && left > 0 {
                to[line(i - R)] = true;
            }
        }
    };
    let (mut across, mut out) = (vec![false; w * h], vec![false; w * h]);
    for y in 0..h {
        along(inside, w, &|i| y * w + i, &mut across);
    }
    for x in 0..w {
        along(&across, h, &|i| i * w + x, &mut out);
    }
    out
}

/// The patches that have something of the hole in them.
struct Grid {
    w: usize,
    h: usize,
    need: Vec<bool>,
}

impl Grid {
    fn new(l: &Level, near: &[bool]) -> Self {
        let many = |n: usize| n.saturating_sub(2 * R).div_ceil(STEP);
        let (w, h) = (many(l.w), many(l.h));
        let need = (0..w * h).map(|i| {
            let (x, y) = Self::middle(i % w, i / w);
            near[y * l.w + x]
        });
        Grid {
            w,
            h,
            need: need.collect(),
        }
    }

    fn middle(x: usize, y: usize) -> (usize, usize) {
        (x * STEP + R, y * STEP + R)
    }

    /// Twice as far as at the size before, or anywhere.
    fn start(&self, l: &Level, any: &[(u32, u32)], from: Option<&Places>) -> Vec<Like> {
        let mut chance = Chance(0x9e37_79b9_7f4a_7c15);
        let before = |x: usize, y: usize| {
            let b = from?;
            let (kx, ky) = (l.w as f32 / b.w as f32, l.h as f32 / b.h as f32);
            let bx = ((x as f32 / kx) as usize).min(b.w - 1);
            let by = ((y as f32 / ky) as usize).min(b.h - 1);
            let (qx, qy) = b.of[by * b.w + bx];
            let to = |q: u32, v: usize, b: usize, k: f32| {
                (q as f32 * k + v as f32 - b as f32 * k).max(0.0) as usize
            };
            let (nx, ny) = (to(qx, x, bx, kx), to(qy, y, by, ky));
            let fine = qx > 0 && nx < l.w && ny < l.h && l.whole[ny * l.w + nx];
            fine.then_some((nx as u32, ny as u32))
        };
        (0..self.w * self.h)
            .map(|i| {
                if !self.need[i] {
                    return (0, 0, 0);
                }
                let (x, y) = Self::middle(i % self.w, i / self.w);
                let (x, y) = before(x, y).unwrap_or_else(|| any[chance.below(any.len())]);
                (x, y, u32::MAX)
            })
            .collect()
    }

    /// Looks for better ones: next to what its neighbours have, and then around that, further and
    /// closer. On all of the processor's cores, some rows each.
    fn look(&self, l: &Level, any: &[(u32, u32)], like: &mut [Like], round: usize, sweep: usize) {
        let rows = self.h.div_ceil(cores()).max(1);
        let old = &like.to_vec();
        std::thread::scope(|s| {
            for (part, like) in like.chunks_mut(rows * self.w).enumerate() {
                s.spawn(move || {
                    let seed = (part * 97 + sweep * 13 + round * 7 + 1) as u64;
                    let chance = Chance(0x1234_5678_9abc ^ (seed << 20));
                    self.look_in(l, any, like, old, (part * rows, round, sweep), chance);
                });
            }
        });
    }

    fn look_in(
        &self,
        l: &Level,
        any: &[(u32, u32)],
        like: &mut [Like],
        old: &[Like],
        (first_row, round, sweep): (usize, usize, usize),
        mut chance: Chance,
    ) {
        let n = like.len();
        let forward = sweep % 2 == 0;
        let ahead: i64 = if forward { -1 } else { 1 };
        for i in 0..n {
            let i = if forward { i } else { n - 1 - i };
            let (gx, gy) = (i % self.w, first_row + i / self.w);
            if !self.need[gy * self.w + gx] {
                continue;
            }
            let a = Self::middle(gx, gy);
            let mut best = like[i];
            if sweep == 0 {
                // (what's been made since then changes it)
                let b = (best.0 as usize, best.1 as usize);
                best.2 = l.cost(a, b, round == 0, u32::MAX);
            }
            let other = |x: i64, y: i64, best: &mut Like| {
                if x < 0 || y < 0 || x >= l.w as i64 || y >= l.h as i64 {
                    return;
                }
                let (qx, qy) = (x as usize, y as usize);
                if !l.whole[qy * l.w + qx] || (qx as u32, qy as u32) == (best.0, best.1) {
                    return;
                }
                let cost = l.cost(a, (qx, qy), round == 0, best.2);
                if cost < best.2 {
                    *best = (qx as u32, qy as u32, cost);
                }
            };
            for (dx, dy) in [(ahead, 0), (0, ahead), (-ahead, 0), (0, -ahead)] {
                let (nx, ny) = (gx as i64 + dx, gy as i64 + dy);
                if nx < 0 || ny < 0 || nx >= self.w as i64 || ny >= self.h as i64 {
                    continue;
                }
                let k = ny as usize * self.w + nx as usize;
                if !self.need[k] {
                    continue;
                }
                let here = k.checked_sub(first_row * self.w).and_then(|k| like.get(k));
                let (qx, qy, _) = *here.unwrap_or(&old[k]);
                let step = STEP as i64;
                other(
                    i64::from(qx) - dx * step,
                    i64::from(qy) - dy * step,
                    &mut best,
                );
            }
            let mut far = l.w.max(l.h) / if round == 0 { 2 } else { 8 };
            while far >= 1 {
                let mut off = || chance.below(2 * far + 1) as i64 - far as i64;
                let (x, y) = (i64::from(best.0) + off(), i64::from(best.1) + off());
                other(x, y, &mut best);
                far /= 2;
            }
            if round == 0 {
                for _ in 0..4 {
                    let (x, y) = any[chance.below(any.len())];
                    other(i64::from(x), i64::from(y), &mut best);
                }
            }
            like[i] = best;
        }
    }

    /// Every pixel of the hole: the mean of what the patches over it say, most of all those that
    /// fit well. The last time nearly only the nearest one, so that it stays sharp.
    fn together(&self, l: &mut Level, like: &[Like], last: bool) {
        let near = if last { 0.45 } else { 0.12 };
        let mut say = [[0.0f32; PATCH]; PATCH];
        for (y, row) in say.iter_mut().enumerate() {
            for (x, v) in row.iter_mut().enumerate() {
                let far = x.abs_diff(R).pow(2) + y.abs_diff(R).pow(2);
                *v = (-near * far as f32).exp();
            }
        }
        let mut costs: Vec<u32> = like
            .iter()
            .zip(&self.need)
            .filter(|(_, n)| **n)
            .map(|(m, _)| m.2)
            .collect();
        if costs.is_empty() {
            return;
        }
        let most = costs.len() * 3 / 4;
        let usual = (*costs.select_nth_unstable(most).1).max(1) as f32;
        let from = &l.sharp.clone();
        let (say, inside, w) = (&say, &l.inside, l.w);
        let rows = l.h.div_ceil(cores()).max(1);
        // (the patches over a pixel, along one side)
        let over =
            |v: usize, n: usize| v.saturating_sub(2 * R).div_ceil(STEP)..(v / STEP + 1).min(n);
        std::thread::scope(|s| {
            for (part, out) in l.sharp.chunks_mut(rows * w * 3).enumerate() {
                s.spawn(move || {
                    for (i, px) in out.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                        let (x, y) = (i % w, part * rows + i / w);
                        if !inside[y * w + x] {
                            continue;
                        }
                        let (mut sum, mut all) = ([0.0f32; 3], 0.0);
                        for gy in over(y, self.h) {
                            for gx in over(x, self.w) {
                                let k = gy * self.w + gx;
                                if !self.need[k] {
                                    continue;
                                }
                                let (ox, oy) = (x - gx * STEP, y - gy * STEP);
                                let (qx, qy, cost) = like[k];
                                let much = say[oy][ox] * (-(cost as f32) / usual).exp() + 1e-6;
                                let at = (qy as usize + oy - R) * w + qx as usize + ox - R;
                                for c in 0..3 {
                                    sum[c] += much * f32::from(from[at * 3 + c]);
                                }
                                all += much;
                            }
                        }
                        if all > 0.0 {
                            *px = sum.map(|v| (v / all + 0.5) as u8);
                        }
                    }
                });
            }
        });
    }

    fn places(&self, l: &Level, like: &[Like]) -> Places {
        let of = (0..l.w * l.h).map(|i| {
            let (x, y) = (i % l.w, i / l.w);
            let gx = (x.saturating_sub(R) / STEP).min(self.w - 1);
            let gy = (y.saturating_sub(R) / STEP).min(self.h - 1);
            let k = gy * self.w + gx;
            if !self.need[k] {
                return (0, 0);
            }
            let (ax, ay) = Self::middle(gx, gy);
            let to = |q: u32, v: usize, a: usize| (q as usize + v).saturating_sub(a) as u32;
            (to(like[k].0, x, ax), to(like[k].1, y, ay))
        });
        Places {
            w: l.w,
            h: l.h,
            of: of.collect(),
        }
    }
}

/// (chance, but the same every time)
struct Chance(u64);

impl Chance {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n.max(1)
    }
}

fn cores() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// The model's filling is flatter than what's around it, and flat places would be found for it
/// then. It gets as much light and dark as the places of the same colour have.
fn livelier(img: &mut RgbImage, hole: &GrayImage) {
    const MOST: f32 = 3.0;
    let (iw, ih) = img.dimensions();
    let hole = imageops::resize(hole, iw, ih, FilterType::Triangle);
    let (w, h) = (iw as usize, ih as usize);
    let inside: Vec<bool> = hole.pixels().map(|p| p[0] > 0).collect();
    let r = (w.max(h) / 64).max(1);
    let blur = |v: Vec<f32>, r: usize| super::sky::blurred(v, w, h, r);
    // (the mean of what's around, on the same side of the hole's edge)
    let around = |v: &[f32]| {
        let side = |of: bool| {
            let much = |i: &bool| f32::from(u8::from(*i == of));
            let part = v.iter().zip(&inside).map(|(v, i)| v * much(i)).collect();
            let all = blur(inside.iter().map(much).collect(), r);
            let part = blur(part, r).into_iter().zip(all);
            part.map(|(v, n)| v / n.max(1e-3)).collect::<Vec<f32>>()
        };
        let both = (side(true), side(false));
        let of = |(n, i): (usize, &bool)| if *i { both.0[n] } else { both.1[n] };
        inside.iter().enumerate().map(of).collect::<Vec<f32>>()
    };
    let colour: Vec<Vec<f32>> = (0..3)
        .map(|c| img.pixels().map(|p| f32::from(p[c])).collect())
        .collect();
    let mid: Vec<Vec<f32>> = colour.iter().map(|v| around(v)).collect();
    let off = |i: usize| (0..3).map(|c| (colour[c][i] - mid[c][i]).powi(2)).sum();
    let lively = around(&(0..w * h).map(off).collect::<Vec<f32>>());
    let step = (r / 2).max(2);
    let cells = |of: bool| {
        (step / 2..h)
            .step_by(step)
            .flat_map(|y| (step / 2..w).step_by(step).map(move |x| y * w + x))
            .filter(|i| inside[*i] == of)
            .collect::<Vec<usize>>()
    };
    let there = cells(false);
    if there.len() < 32 {
        return;
    }
    let (mut more, mut many) = (vec![0.0; w * h], vec![0.0; w * h]);
    for a in cells(true) {
        let mut near: Vec<(f32, f32)> = there
            .iter()
            .map(|b| {
                let differ: f32 = (0..3).map(|c| (mid[c][a] - mid[c][*b]).powi(2)).sum();
                let (dx, dy) = ((a % w).abs_diff(b % w), (a / w).abs_diff(b / w));
                // (of two that are as good, the closer one)
                let far = (dx * dx + dy * dy) as f32 / (w * h) as f32;
                (differ + far * 600.0, lively[*b])
            })
            .collect();
        near.select_nth_unstable_by(15, |a, b| a.0.total_cmp(&b.0));
        near[..16].sort_by(|a, b| a.1.total_cmp(&b.1));
        more[a] = (near[8].1 / lively[a].max(1.0)).sqrt().clamp(1.0, MOST);
        many[a] = 1.0;
    }
    let wide = |v: Vec<f32>| blur(blur(v, r * 2), r);
    let (more, many) = (wide(more), wide(many));
    for (i, p) in img.pixels_mut().enumerate() {
        if inside[i] {
            let k = (more[i] / many[i].max(1e-6)).clamp(1.0, MOST);
            for c in 0..3 {
                let v = mid[c][i] + k * (colour[c][i] - mid[c][i]);
                p[c] = (v + 0.5).clamp(0.0, 255.0) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    /// How much neighbours differ, in a part of it.
    fn fine(img: &RgbImage, (x0, y0, x1, y1): (u32, u32, u32, u32)) -> f32 {
        let mut sum = 0.0;
        for y in y0..y1 {
            for x in x0..x1 {
                let [a, b] = [img.get_pixel(x, y)[1], img.get_pixel(x + 1, y)[1]];
                sum += f32::from(a.abs_diff(b));
            }
        }
        sum / ((x1 - x0) * (y1 - y0)) as f32
    }

    #[test]
    fn the_filling_gets_the_photos_own_detail() {
        // (fine grass, darker towards the bottom)
        let mut chance = Chance(7);
        let photo = RgbImage::from_fn(700, 600, |_, y| {
            let v = 150 - (y / 8) as u8 + chance.below(70) as u8;
            Rgb([v / 2, v, v / 3])
        });
        let mut hole = GrayImage::new(700, 600);
        for (x, y, p) in hole.enumerate_pixels_mut() {
            let in_it = (250..450).contains(&x) && (200..400).contains(&y);
            *p = Luma([if in_it { 255 } else { 0 }]);
        }
        // what a model makes of it: the right colour, four times smaller, and flat
        let mut small = imageops::resize(&photo, 175, 150, FilterType::Triangle);
        let flat = imageops::fast_blur(&small, 6.0);
        let small_hole = imageops::resize(&hole, 175, 150, FilterType::Triangle);
        into(&mut small, &flat, &small_hole);
        let soft = imageops::resize(&small, 700, 600, FilterType::CatmullRom);
        let middle = (270, 220, 430, 380);
        let real = fine(&photo, middle);
        assert!(fine(&soft, middle) < real * 0.2);
        let made = sharpen(&photo, &hole, &small);
        assert_eq!(made.dimensions(), (700, 600));
        assert!(
            fine(&made, middle) > real * 0.6,
            "{} of {real}",
            fine(&made, middle)
        );
        // still as dark as it was to be, at the top and at the bottom of it
        let mean = |i: &RgbImage, y0: u32| {
            let part = imageops::crop_imm(i, 270, y0, 160, 30).to_image();
            part.pixels().map(|p| f32::from(p[1])).sum::<f32>() / 4800.0
        };
        for y in [210, 360] {
            assert!((mean(&made, y) - mean(&photo, y)).abs() < 6.0);
        }
        // and nothing around it is touched
        for (x, y) in [(10, 10), (240, 300), (460, 300)] {
            assert_eq!(made.get_pixel(x, y), photo.get_pixel(x, y));
        }
    }

    #[test]
    fn odd_sizes_and_nothing_to_go_by() {
        for (w, h) in [(1, 1), (3, 900), (900, 3), (40, 40), (1300, 9)] {
            let photo = RgbImage::from_pixel(w, h, Rgb([90, 80, 70]));
            let small = imageops::resize(&photo, w.div_ceil(3), h.div_ceil(3), FilterType::Nearest);
            for v in [0, 255] {
                let hole = GrayImage::from_pixel(w, h, Luma([v]));
                let made = sharpen(&photo, &hole, &small);
                assert_eq!(made.dimensions(), (w, h));
                assert!(made.pixels().all(|p| p[0].abs_diff(90) < 3));
            }
        }
        // (as small as the model saw it: nothing to do)
        let photo = RgbImage::from_pixel(50, 50, Rgb([1, 2, 3]));
        assert_eq!(sharpen(&photo, &GrayImage::new(50, 50), &photo), photo);
    }
}
