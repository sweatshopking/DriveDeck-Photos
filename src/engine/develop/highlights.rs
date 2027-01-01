// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the craft-libs contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! Light that was too bright for one or two of the sensor's colours is worked out from the others, and
//! from the colour of what's around it: a cloud has its shape in those, and isn't pink. Where all three
//! were too bright, it's white.
//!
//! From craft-libs (github.com/storytold/craft-libs at 0fa6614, `crates/develop/src/sensor/highlight.rs`,
//! MIT or Apache-2.0, taken under the MIT licence: packaging/THIRD-PARTY.md). Changed here: it works on our
//! 16-bit picture, whose numbers have the white in them already, and what Photos has no use for is gone
//! (the mask of the sensor's dots, a white other than the camera's).
//!
//! How it does it: the colour comes from bright places nearby that weren't too bright, away from edges and
//! from the place itself, unless the place's own rim says it's another thing. Right past the rim the
//! rim's colour goes on. On the way from the first colour that's full to the last, it fades into white, pale
//! colours from the start: the little colour a pale sky has left there is as much a wrong guess as the sky's.

use super::rows;
use super::sensor::Straight;

/// From this part of the most there can be, a colour counts as too bright.
const CLIP: f32 = 0.99;
/// A pixel lends its colour the more, the nearer it comes to being full: not at all below the first, wholly from
/// the second on. Dark things (leaves against the sky) say nothing about the sky's colour.
const SOURCE_LO: f32 = 0.25;
const SOURCE_HI: f32 = 0.6;
/// Places at a strong edge lend none (a neighbour that's so many stops brighter or darker): they mix two things, and
/// have the lens's fringes.
const EDGE_LO: f32 = 0.15;
const EDGE_HI: f32 = 0.4;
/// So many cells (2 by 2 pixels) around a pixel that's too bright lend none either: their colours were
/// guessed partly from its dots.
const MARGIN: usize = 1;
/// How much the coarser guess counts against a cell's own colour.
const PRIOR: f32 = 0.01;
/// With less than `SUPPORT` of the surroundings to go by, up to `REACH` of the longer side away, the
/// colour fades to white.
const REACH: f32 = 1.0 / 4.0;
const SUPPORT: f32 = 0.05;
/// A colour that's nearly full counts more and more as one that is.
const FLOOR_LO: f32 = 0.75;
/// The rim is what's above `RIM_LO` of full without being full. Up to `NEAR_RIM` stops past it its colour goes on,
/// and over the next `DEPTH` stops it becomes that of the surroundings, so nothing jumps.
const RIM_LO: f32 = 0.85;
const NEAR_RIM: f32 = 0.03;
const DEPTH: f32 = 0.2;
/// The surroundings' colour counts less and less when both the pixel's own colours and its rim differ from it by so
/// many stops: then it's another thing's, like the leaves' below a pale sky.
const AGREE: (f32, f32) = (0.15, 0.4);
/// Below the first a colour is pale and goes over to white from the start, above the second only in the second half.
const PALE: (f32, f32) = (0.2, 0.4);
/// When even the least full colour comes this near to being full, it goes over to white: nothing jumps where all are
/// full at once, and a sensor that's full a little early doesn't make it pink.
const ALL_FULL: (f32, f32) = (0.92, 0.97);

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The picture as it's read here.
struct Seen<'a> {
    w: usize,
    h: usize,
    px: &'a [[u16; 3]],
    full: [f32; 3],
}

/// What a pixel's colours are (`q`), and what part of the most they can be (`p`).
#[derive(Clone, Copy)]
struct Pixel {
    q: [f32; 3],
    p: [f32; 3],
}

impl Pixel {
    fn new(px: [u16; 3], full: [f32; 3]) -> Self {
        let q = px.map(|v| f32::from(v) / 65535.0);
        Pixel {
            q,
            p: std::array::from_fn(|c| q[c] / full[c]),
        }
    }

    fn top(&self) -> f32 {
        self.p[0].max(self.p[1]).max(self.p[2])
    }

    fn clipped(&self) -> [bool; 3] {
        self.p.map(|v| v >= CLIP)
    }

    fn is_clipped(&self) -> bool {
        self.top() >= CLIP
    }

    fn all_full(&self) -> f32 {
        let least = self.p[0].min(self.p[1]).min(self.p[2]);
        smoothstep(ALL_FULL.0, ALL_FULL.1, least)
    }
}

impl Seen<'_> {
    /// The pixels of row `y` from `x` on, no more than `n`.
    fn some(&self, x: usize, y: usize, n: usize) -> impl Iterator<Item = Pixel> + '_ {
        let row = if y < self.h {
            &self.px[y * self.w..][..self.w]
        } else {
            &[]
        };
        let some = row.get(x..(x + n).min(row.len())).unwrap_or(&[]);
        some.iter().map(|p| Pixel::new(*p, self.full))
    }
}

/// One step of a pyramid: cells of some values, and last how much they count.
struct Level<const N: usize> {
    w: usize,
    h: usize,
    cells: Vec<[f32; N]>,
}

/// What a level says at the middle of pixel `(x, y)` of a grid that's `scale` times finer.
fn sample<const N: usize>(l: &Level<N>, scale: f32, x: usize, y: usize) -> [f32; N] {
    let fx = ((x as f32 + 0.5) / scale - 0.5).clamp(0.0, (l.w - 1) as f32);
    let fy = ((y as f32 + 0.5) / scale - 0.5).clamp(0.0, (l.h - 1) as f32);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(l.w - 1), (y0 + 1).min(l.h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let g = |x: usize, y: usize| &l.cells[y * l.w + x];
    let (a, b, c, d) = (g(x0, y0), g(x1, y0), g(x0, y1), g(x1, y1));
    std::array::from_fn(|k| {
        let top = a[k] + (b[k] - a[k]) * tx;
        let bottom = c[k] + (d[k] - c[k]) * tx;
        top + (bottom - top) * ty
    })
}

/// The colours that can be lent (red and blue as parts of the whole, and how much they count), for every 2 by
/// 2 pixels; and which cells have a pixel that's too bright within `MARGIN` in their row.
fn sources(img: &Seen) -> (Level<3>, Vec<bool>) {
    let (w, h) = (img.w.div_ceil(2), img.h.div_ceil(2));
    // (the colour, how bright it is, whether something's too bright)
    let found: Vec<([f32; 3], f32, bool)> = rows::made(w, h, |y, row: &mut [_]| {
        for (x, cell) in row.iter_mut().enumerate() {
            let (mut a, mut sum, mut n, mut hit) = ([0f32; 3], 0f32, 0usize, false);
            for p in img
                .some(2 * x, 2 * y, 2)
                .chain(img.some(2 * x, 2 * y + 1, 2))
            {
                let s = p.q[0] + p.q[1] + p.q[2];
                sum += s;
                n += 1;
                if p.is_clipped() {
                    hit = true;
                } else if p.top() > SOURCE_LO * CLIP && s > 1e-4 {
                    let b = smoothstep(SOURCE_LO, SOURCE_HI, p.top() / CLIP) / s;
                    a[0] += b * p.q[0];
                    a[1] += b * p.q[2];
                    a[2] += b * s;
                }
            }
            let k = 1.0 / n.max(1) as f32;
            *cell = (a.map(|v| v * k), (sum * k).max(1e-6), hit);
        }
    });
    let near: Vec<bool> = rows::made(w, h, |y, row: &mut [bool]| {
        let found = &found[y * w..][..w];
        for (x, near) in row.iter_mut().enumerate() {
            let about = &found[x.saturating_sub(MARGIN)..=(x + MARGIN).min(w - 1)];
            *near = about.iter().any(|c| c.2);
        }
    });
    let (edge_lo, edge_hi) = (EDGE_LO.exp2(), EDGE_HI.exp2());
    let cells = rows::made(w, h, |y, row: &mut [[f32; 3]]| {
        for (x, cell) in row.iter_mut().enumerate() {
            let (colour, l, _) = found[y * w + x];
            let (ya, yb) = (y.saturating_sub(MARGIN), (y + MARGIN).min(h - 1));
            if colour[2] <= 0.0 || (ya..=yb).any(|y| near[y * w + x]) {
                continue;
            }
            let (mut lo, mut hi) = (l, l);
            for y in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for (_, v, _) in &found[y * w..][x.saturating_sub(1)..=(x + 1).min(w - 1)] {
                    lo = lo.min(*v);
                    hi = hi.max(*v);
                }
            }
            let keep = 1.0 - smoothstep(edge_lo, edge_hi, (hi / l).max(l / lo));
            *cell = colour.map(|v| v * keep);
        }
    });
    (Level { w, h, cells }, near)
}

/// For every 4 by 4 pixels, the colour of those that are nearly too bright, the nearer the more. Not those
/// next to one that is: that's where the lens's fringes are.
fn rim(img: &Seen, margin: &(impl Fn(usize, usize) -> bool + Sync)) -> Level<4> {
    let (w, h) = (img.w.div_ceil(4), img.h.div_ceil(4));
    let cells = rows::made(w, h, |y, row: &mut [[f32; 4]]| {
        for (x, cell) in row.iter_mut().enumerate() {
            let (mut a, mut n) = ([0f32; 4], 0usize);
            for sy in 4 * y..4 * y + 4 {
                for (i, p) in img.some(4 * x, sy, 4).enumerate() {
                    n += 1;
                    let top = p.top() / CLIP;
                    if !(RIM_LO..1.0).contains(&top) || margin((4 * x + i) / 2, sy / 2) {
                        continue;
                    }
                    let k = ((top - RIM_LO) / (1.0 - RIM_LO)).powi(4);
                    for (a, q) in a.iter_mut().zip(p.q) {
                        *a += k * q;
                    }
                    a[3] += k;
                }
            }
            *cell = a.map(|v| v / n.max(1) as f32);
        }
    });
    Level { w, h, cells }
}

/// This level, and all the coarser ones up to a single cell.
fn pyramid<const N: usize>(first: Level<N>) -> Vec<Level<N>>
where
    [f32; N]: Default,
{
    let mut levels = vec![first];
    while let Some(l) = levels.last().filter(|l| l.w > 1 || l.h > 1) {
        let (w, h) = (l.w.div_ceil(2), l.h.div_ceil(2));
        let cells = rows::made(w, h, |y, row: &mut [[f32; N]]| {
            for (x, cell) in row.iter_mut().enumerate() {
                let (mut s, mut n) = ([0f32; N], 0usize);
                for y in 2 * y..(2 * y + 2).min(l.h) {
                    for c in &l.cells[y * l.w..][2 * x..(2 * x + 2).min(l.w)] {
                        for k in 0..N {
                            s[k] += c[k];
                        }
                        n += 1;
                    }
                }
                *cell = s.map(|v| v / n as f32);
            }
        });
        levels.push(Level { w, h, cells });
    }
    levels
}

/// From the coarsest down, every cell's own values are filled up with what the coarser one says. `empty` is
/// for when there's nothing at all. Of the finest only what's `needed`.
fn fill<const N: usize>(
    levels: &mut [Level<N>],
    empty: [f32; N],
    needed: impl Fn(usize, usize) -> bool + Sync,
) {
    let with = |cell: [f32; N], f: &dyn Fn(usize) -> f32| -> [f32; N] {
        std::array::from_fn(|k| if k + 1 == N { cell[k] } else { f(k) })
    };
    let Some(last) = levels.last_mut() else {
        return;
    };
    for c in &mut last.cells {
        let much = c[N - 1];
        *c = if much > 0.0 {
            with(*c, &|k| c[k] / much)
        } else {
            empty
        };
    }
    for i in (0..levels.len() - 1).rev() {
        let (fine, coarse) = levels.split_at_mut(i + 1);
        let (fine, coarse) = (&mut fine[i], &coarse[0]);
        rows::each(&mut fine.cells, fine.w, |y, row| {
            for (x, cell) in row.iter_mut().enumerate() {
                if i == 0 && !needed(x, y) {
                    continue;
                }
                let prior = sample(coarse, 2.0, x, y);
                let all = cell[N - 1] + PRIOR;
                *cell = with(*cell, &|k| (cell[k] + PRIOR * prior[k]) / all);
            }
        });
    }
}

/// The colour alone: parts of the whole.
fn colour_of(q: [f32; 4]) -> Option<[f32; 3]> {
    let s = q[0] + q[1] + q[2];
    (s > 1e-6).then(|| [q[0] / s, q[1] / s, q[2] / s])
}

/// By how many stops two colours differ.
fn unlike(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (a, b) = (a.map(|v| v.max(1e-6)), b.map(|v| v.max(1e-6)));
    [(0, 1), (0, 2), (1, 2)]
        .iter()
        .map(|&(i, j)| ((a[i] * b[j]) / (a[j] * b[i])).log2().abs())
        .fold(0.0, f32::max)
}

/// How far a colour only says "at least this much": wholly when it's full, and more and more on the way there.
fn bound(p: f32) -> f32 {
    smoothstep(FLOOR_LO, 1.0, p / CLIP)
}

/// By how many stops the pixel's own colours say that it isn't of colour `r`.
fn contradiction(px: Pixel, r: [f32; 3]) -> f32 {
    let (mut lo, mut hi) = (f32::INFINITY, 0f32);
    for (c, r) in r.into_iter().enumerate() {
        let level = px.q[c] / r.max(1e-3);
        hi = hi.max(level);
        let w = bound(px.p[c]);
        if r > 1e-3 && w < 1.0 {
            lo = lo.min(level / (1.0 - w));
        }
    }
    if hi > 0.0 && lo > 0.0 && lo.is_finite() {
        (hi / lo).log2().max(0.0)
    } else {
        0.0
    }
}

/// The pixel, if it's of colour `r`: as bright as the colours that weren't too bright say. They stay as they are.
fn rebuild(px: Pixel, r: [f32; 3], most: f32) -> Option<[f32; 3]> {
    let clipped = px.clipped();
    let (mut sum, mut near, mut n) = (0f32, 0f32, 0usize);
    for c in 0..3 {
        if !clipped[c] && r[c] > 1e-3 {
            let s = px.q[c] / r[c];
            sum += s;
            near = near.max(s * bound(px.p[c]));
            n += 1;
        }
    }
    if n == 0 {
        return None;
    }
    // (two that are full aren't left where they were cut off: that's pink)
    let floor = (0..3)
        .filter(|&c| clipped[c])
        .map(|c| px.q[c] / r[c].max(1e-3))
        .fold(0.0f32, f32::max);
    let top = r[0].max(r[1]).max(r[2]).max(1e-3);
    let sum = (sum / n as f32).max(near.max(floor).min(most / top));
    Some(std::array::from_fn(|c| {
        if clipped[c] {
            px.q[c].max(sum * r[c])
        } else {
            px.q[c]
        }
    }))
}

const GREY: [f32; 3] = [1.0 / 3.0; 3];

/// Everything that's known about the picture, to work out a pixel that's too bright.
struct Around {
    /// Red and blue as parts of the whole, and how much there is to go by.
    colour: Level<3>,
    rim: Option<Level<4>>,
    most: f32,
}

impl Around {
    fn new(img: &Seen) -> Self {
        let (first, near) = sources(img);
        let (cw, ch) = (first.w, first.h);
        let needed = |x: usize, y: usize| {
            (y.saturating_sub(1)..=(y + 1).min(ch - 1)).any(|y| near[y * cw + x])
        };
        let mut levels = pyramid(first);
        fill(&mut levels, [GREY[0], GREY[2], 0.0], needed);
        // (near something that lends its colour a fine level is full of it; far from it only the widest may have a little)
        let reach = REACH * img.w.max(img.h) as f32 / 2.0;
        let widest = (0..levels.len())
            .find(|&i| (1u64 << i) as f32 >= reach)
            .unwrap_or(levels.len() - 1);
        let mut colour = levels.remove(0);
        rows::each(&mut colour.cells, cw, |y, row| {
            for (x, cell) in row.iter_mut().enumerate() {
                if needed(x, y) {
                    cell[2] = levels[..widest]
                        .iter()
                        .enumerate()
                        .map(|(i, l)| sample(l, (2u64 << i) as f32, x, y)[2])
                        .fold(0.0, |t, much| t.max(smoothstep(0.0, SUPPORT, much)));
                }
            }
        });
        let mut rims = pyramid(rim(img, &needed));
        fill(&mut rims, [0.0; 4], |_, _| true);
        let any = rims.last().is_some_and(|l| l.cells[0][3] > 0.0);
        Around {
            colour,
            rim: any.then(|| rims.remove(0)),
            most: img.full.iter().fold(0.0f32, |a, b| a.max(*b)) * CLIP,
        }
    }

    fn solve(&self, x: usize, y: usize, px: Pixel) -> [f32; 3] {
        let (q, p, clipped) = (px.q, px.p, px.clipped());
        let [r, b, trust] = sample(&self.colour, 2.0, x, y);
        let lent = [r, 1.0 - r - b, b];
        let rim = self.rim.as_ref().map(|l| sample(l, 4.0, x, y));
        let rim = rim.and_then(|e| Some((e, colour_of(e)?)));
        let mut trust = trust.clamp(0.0, 1.0);
        if trust > 0.0 {
            let off = contradiction(px, lent).min(rim.map_or(0.0, |(_, c)| unlike(c, lent)));
            trust *= 1.0 - smoothstep(AGREE.0, AGREE.1, off);
        }
        // how far past its rim it lies, in the colour where that's most
        let at_rim = rim.and_then(|(edge, colour)| {
            let past = (0..3)
                .map(|c| {
                    let (a, b) = (q[c].max(1e-12), edge[c].max(1e-12));
                    if a >= b {
                        a / b
                    } else {
                        (b / a).powf(1.0 - bound(p[c]))
                    }
                })
                .fold(1.0f32, f32::max);
            let k = smoothstep(NEAR_RIM, NEAR_RIM + DEPTH, past.log2().min(64.0));
            Some((rebuild(px, colour, self.most).filter(|_| k < 1.0)?, k))
        });
        let of = |colour: [f32; 3]| {
            let b = rebuild(px, colour, self.most)?;
            Some(match at_rim {
                Some((a, k)) => std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k),
                None => b,
            })
        };
        let all = q[0].max(q[1]).max(q[2]).max(self.most);
        let mut out: [f32; 3] = match (
            of(lent).filter(|_| trust > 0.0),
            of(GREY).filter(|_| trust < 1.0),
        ) {
            (Some(a), Some(b)) => std::array::from_fn(|c| b[c] + (a[c] - b[c]) * trust),
            (Some(a), None) | (None, Some(a)) => a,
            (None, None) => [all; 3],
        };
        // how far it is on the way from the first colour that's full to the last
        let (mut above, mut lowest) = (0.0f32, f32::MAX);
        for c in 0..3 {
            if clipped[c] {
                above = above.max((out[c] / q[c].max(1e-9)).max(1.0).log2());
            } else {
                lowest = lowest.min(p[c]);
            }
        }
        let below = (CLIP / lowest.max(1e-6)).log2().max(0.0);
        let way = if above > 0.0 && lowest < CLIP {
            above / (above + below)
        } else {
            0.0
        };
        let (lo, hi) = (
            out[0].min(out[1]).min(out[2]),
            out[0].max(out[1]).max(out[2]),
        );
        let strong = if hi > 0.0 { 1.0 - lo / hi } else { 1.0 };
        let start = 0.5 * smoothstep(PALE.0, PALE.1, strong);
        let to_white = smoothstep(start, start + 0.5, way);
        if to_white > 0.0 {
            let level = (out[0] + out[1] + out[2]) / 3.0;
            let level = level + (all - level) * smoothstep(0.5, 1.0, way);
            out = out.map(|v| v + (level - v) * to_white);
        }
        out
    }
}

/// Works out what was too bright. That can be brighter than the most the sensor could tell apart, so the whole picture
/// gets half as bright then, `full` with it: a stop of room. What wasn't too bright stays as it is but for that.
pub fn bring_back(s: &mut Straight) {
    if s.w == 0 || s.h == 0 || s.px.len() != s.w * s.h {
        return;
    }
    let full = s.full;
    let near = |p: Pixel| p.is_clipped() || p.all_full() > 0.0;
    if !s.px.iter().any(|p| near(Pixel::new(*p, full))) {
        return;
    }
    let around = Around::new(&Seen {
        w: s.w,
        h: s.h,
        px: &s.px,
        full,
    });
    rows::each(&mut s.px, s.w, |y, row| {
        for (x, px) in row.iter_mut().enumerate() {
            let p = Pixel::new(*px, full);
            let mut out = if p.is_clipped() {
                around.solve(x, y, p)
            } else {
                p.q
            };
            let white = p.all_full();
            if white > 0.0 {
                let all = out[0].max(out[1]).max(out[2]).max(around.most);
                out = out.map(|v| v + (all - v) * white);
            }
            *px = out.map(|v| (v * 65535.0 / 2.0 + 0.5).clamp(0.0, 65535.0) as u16);
        }
    });
    s.full = full.map(|v| v / 2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Daylight: green is full first, red and blue go on.
    const FULL: [f32; 3] = [1.0, 0.4, 0.64];

    /// What the sensor makes of this light.
    fn seen(w: usize, h: usize, light: impl Fn(usize, usize) -> [f32; 3]) -> Straight {
        let one = |i: usize| {
            let l = light(i % w, i / w);
            std::array::from_fn(|c| (l[c].min(FULL[c]) * 65535.0 + 0.5) as u16)
        };
        Straight {
            w,
            h,
            px: (0..w * h).map(one).collect(),
            full: FULL,
        }
    }

    /// (the most green could be is 1, however bright the whole is)
    fn at(s: &Straight, x: usize, y: usize) -> [f32; 3] {
        s.px[y * s.w + x].map(|v| f32::from(v) / 65535.0 / s.full[0])
    }

    fn colour(q: [f32; 3]) -> [f32; 3] {
        q.map(|v| v / (q[0] + q[1] + q[2]))
    }

    fn apart(a: [f32; 3], b: [f32; 3]) -> f32 {
        (0..3).fold(0.0, |m, c| m.max((a[c] - b[c]).abs()))
    }

    /// How far a colour lies off the way from `from` to white.
    fn off_the_way(got: [f32; 3], from: [f32; 3]) -> f32 {
        let d = from.map(|v| 1.0 / 3.0 - v);
        let along: f32 = (0..3).map(|c| (got[c] - from[c]) * d[c]).sum();
        let t = (along / d.iter().map(|v| v * v).sum::<f32>()).clamp(0.0, 1.0);
        apart(got, std::array::from_fn(|c| from[c] + d[c] * t))
    }

    /// A lamp's yellow light, a meadow's green: as bright and as strong as they were, a good way past where the first
    /// colour is full.
    #[test]
    fn strongly_coloured_light_keeps_its_colour() {
        for one in [[1.5, 0.3, 0.05], [0.25, 0.5, 0.15], [0.2, 0.25, 0.9]] {
            let light = |x: usize| one.map(|v| v * (0.3 + 1.2 * x as f32 / 255.0));
            let mut s = seen(256, 32, |x, _| light(x));
            let is_full = |x: &usize| (0..3).any(|c| light(*x)[c] >= FULL[c]);
            let first = (0..256).find(is_full).unwrap();
            bring_back(&mut s);
            // (a quarter of the width away from the last that lends its colour, it starts to fade)
            for x in first..first + 40 {
                let (got, was) = (at(&s, x, 16), light(x));
                for c in 0..3 {
                    let off = (got[c] / was[c]).log2().abs();
                    assert!(off < 0.2, "{x}: {got:?}, and it was {was:?}");
                }
            }
        }
    }

    #[test]
    fn white_is_white_and_grey_stays_grey() {
        let light = |x: usize| x as f32 / 200.0;
        let mut s = seen(256, 64, |x, _| [light(x); 3]);
        bring_back(&mut s);
        let mut before = 0.0;
        for x in 0..256 {
            let p = at(&s, x, 30);
            let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            assert!(hi - lo < 0.01, "{x}: {p:?}");
            assert!(hi >= before - 0.001, "{x}: darker than beside it");
            before = hi;
            // (on the way to white it's a little ahead)
            let much = light(x).min(1.0);
            assert!(hi >= much * 0.96 && hi < much + 0.15, "{x}: {p:?}");
            if x < 75 {
                assert!((hi - much).abs() < 0.001, "{x}: {p:?}");
            }
        }
        // (nothing to go by at all)
        let mut s = seen(8, 8, |_, _| [2.0; 3]);
        bring_back(&mut s);
        for y in 0..8 {
            assert_eq!(at(&s, 3, y), at(&s, 0, 0));
            assert!(apart(at(&s, 3, y), [1.0; 3]) < 0.001);
        }
    }

    /// A pale sky with a dark branch in front, which has purple fringes: none of that gets into the sky.
    #[test]
    fn a_branch_does_not_colour_the_sky() {
        let sky = [0.44, 0.5, 0.58];
        let mut s = seen(192, 128, |x, y| {
            if y < 24 {
                sky.map(|v| v * 0.7)
            } else if (90..100).contains(&x) && y >= 40 {
                [0.024, 0.02, 0.012]
            } else if (x == 89 || x == 100) && y >= 40 {
                [0.3, 0.1, 0.384]
            } else {
                sky
            }
        });
        bring_back(&mut s);
        for y in 40..128 {
            let away = colour(at(&s, 30, y));
            let off = off_the_way(away, colour(sky));
            assert!(off < 0.005, "{y}: {away:?}");
            for x in [84, 86, 88, 101, 103, 105] {
                let beside = colour(at(&s, x, y));
                assert!(
                    apart(beside, away) < 0.01,
                    "{x} {y}: {beside:?}, not {away:?}"
                );
            }
        }
    }

    /// Light that gets brighter until green is full, then blue, then red: no step anywhere, wide or as a thin line.
    #[test]
    fn nothing_jumps_where_a_colour_is_full() {
        for (high, thick) in [(32, 32), (32, 1), (512, 4)] {
            let (top, w) = ((high - thick) / 2, 1600);
            let light = |x: usize| 0.8 + 0.55 * x as f32 / (w - 1) as f32;
            let mut s = seen(w, high, |x, y| {
                if (top..top + thick).contains(&y) {
                    let l = light(x);
                    [0.9 * l * FULL[0], l * FULL[1], 0.8 * l * FULL[2]]
                } else {
                    FULL.map(|v| v * 0.01)
                }
            });
            bring_back(&mut s);
            let row: Vec<_> = (0..w).map(|x| at(&s, x, top + thick / 2)).collect();
            for (x, two) in row.windows(2).enumerate() {
                let step = (0..3).fold(0f32, |m, c| m.max((two[1][c] / two[0][c] - 1.0).abs()));
                assert!(step < 0.03, "{thick} of {high}, {x}: {two:?}");
            }
        }
    }

    /// Light in which all three colours are full at once: it goes over to white, and doesn't jump there.
    #[test]
    fn nothing_jumps_where_all_are_full_at_once() {
        let light = |x: usize| 0.8 + 0.3 * x as f32 / 799.0;
        let mut s = seen(800, 16, |x, _| FULL.map(|v| v * light(x)));
        bring_back(&mut s);
        let row: Vec<_> = (0..800).map(|x| at(&s, x, 8)).collect();
        for (x, two) in row.windows(2).enumerate() {
            assert!(apart(two[0], two[1]) < 0.02, "{x}: {two:?}");
        }
        assert!(apart(row[799], [1.0; 3]) < 0.02, "{:?}", row[799]);
    }

    /// A sensor that's full a little before we think: what's white isn't pink.
    #[test]
    fn full_a_little_early_is_white_too() {
        for early in [0.97, 0.98] {
            let mut s = seen(64, 64, |x, y| match (24..40).contains(&x) && y > 20 {
                true => FULL.map(|v| v * early),
                false => [0.1; 3],
            });
            bring_back(&mut s);
            let p = at(&s, 32, 40);
            assert!(apart(p, [p[0]; 3]) < 0.02, "{early}: {p:?}");
        }
    }

    #[test]
    fn what_is_not_too_bright_stays_and_any_size_works() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for (w, h) in [(0, 0), (1, 1), (3, 1), (1, 9), (7, 5), (64, 48), (129, 77)] {
            let noise: Vec<u8> = (0..w * h)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    (seed >> 40) as u8
                })
                .collect();
            let was = seen(w, h, |x, y| match noise[y * w + x] {
                0..25 => [1.0; 3],
                25..100 => [0.3, 1.0, 0.2],
                100..110 => [1.0, 0.1, 0.0],
                110 => [0.0; 3],
                n => [0.4, 0.2, f32::from(n) / 700.0],
            });
            let mut s = was.clone();
            bring_back(&mut s);
            for (a, b) in was.px.iter().zip(&s.px) {
                if !Pixel::new(*a, FULL).is_clipped() {
                    assert_eq!(a.map(|v| v.div_ceil(2)), *b, "{w}x{h}");
                }
            }
        }
        // (nothing too bright: nothing's touched)
        let was = seen(64, 48, |x, _| [x as f32 / 200.0; 3]);
        let mut s = was.clone();
        bring_back(&mut s);
        assert_eq!(s, was);
    }
}
