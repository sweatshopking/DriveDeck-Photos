// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the craft-libs contributors
// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the LightCraft contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! The camera's own picture says how bright its light is meant to look: a curve from light to what's shown.
//!
//! From LightCraft (github.com/storytold/lightcraft at 28396e3, `crates/engine/src/camera_preview/tone.rs`) and
//! craft-libs (github.com/storytold/craft-libs at 0fa6614, `crates/develop/src/tone.rs`), taken under the MIT licence:
//! packaging/THIRD-PARTY.md. Changed here: both pictures are compared on one grid, the middle of each share is picked
//! instead of sorted, the curve is a table, and how strong the colours are is one number.

use super::light::{decode, lerp, luma};
use super::rows;

const STEPS: usize = 4096;
/// The table goes on past the sensor's white, for light that was brought back.
const MOST: f32 = 4.0;
const KNOTS: usize = 32;
/// Two pictures are compared in so many places across and down.
const SIDE: usize = 50;
const MIN_TONE_RANGE: f32 = 1.2;
const ELASTICITY_BLACK: f64 = 0.002;
const MAX_TONE_ELASTICITY: f64 = 4.0;
const TONE_REPAIR_ELASTICITY: f64 = 2.0;
const PIXEL_FLOOR: f32 = 0.0001;
const JPEG_FLOOR: f32 = 0.0003;
const JPEG_CEILING: f32 = 0.85;

#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    at: Vec<f32>,
    /// The brightest it gets.
    white: f32,
    /// How much stronger the colours are in the camera's picture than the light alone makes them.
    pub colour: f32,
}

impl Curve {
    /// `l`: 1 is the sensor's white.
    pub fn apply(&self, l: f32) -> f32 {
        let l = if l.is_nan() { 0.0 } else { l.clamp(0.0, MOST) };
        let at = (l / MOST).sqrt() * (STEPS - 1) as f32;
        let i = (at as usize).min(STEPS - 2);
        lerp(self.at[i], self.at[i + 1], at - i as f32).clamp(0.0, self.white)
    }

    /// The light that becomes this.
    pub fn back(&self, v: f32) -> f32 {
        let v = if v.is_nan() {
            0.0
        } else {
            v.clamp(0.0, self.white)
        };
        let i = self.at.partition_point(|a| *a < v).clamp(1, STEPS - 1);
        let (a, b) = (self.at[i - 1], self.at[i]);
        let t = if b > a {
            ((v - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let at = (i as f32 - 1.0 + t) / (STEPS - 1) as f32;
        at * at * MOST
    }

    /// What cameras usually do with light: measured with the samples of 14 of them.
    pub fn usual() -> Self {
        // (what the file says, and the light it stands for in stops)
        const OUTPUT_STOPS: [(f32, f32); 13] = [
            (0.03, -4.5),
            (0.06, -3.6),
            (0.1, -2.85),
            (0.2, -1.75),
            (0.3, -1.05),
            (0.4, -0.5),
            (0.5, 0.0),
            (0.6, 0.5),
            (0.7, 1.0),
            (0.8, 1.5),
            (0.9, 2.1),
            (0.95, 2.5),
            (0.98, 2.9),
        ];
        let white_stops = OUTPUT_STOPS[12].1
            + (1.0 - OUTPUT_STOPS[12].0) * (OUTPUT_STOPS[12].1 - OUTPUT_STOPS[11].1)
                / (OUTPUT_STOPS[12].0 - OUTPUT_STOPS[11].0);
        let white_light = 2.0f32.powf(white_stops);
        let mut points = Vec::with_capacity(OUTPUT_STOPS.len() + 2);
        points.push((0.0, 0.0));
        points.extend(
            OUTPUT_STOPS
                .iter()
                .map(|&(v, stops)| (2.0f32.powf(stops) / white_light, decode(v))),
        );
        points.push((1.0, 1.0));
        let slopes = pchip_slopes(&points);
        let at = sampled(|x| monotone_cubic(&points, &slopes, x), 1.0);
        Self {
            at,
            white: 1.0,
            colour: 1.15,
        }
    }
}

/// What the camera did with this photo's light, if its picture shows the same and can be trusted. `ours`: light, with
/// 1 for the sensor's white.
pub fn like_camera(
    ours: (usize, usize, &[[f32; 3]]),
    theirs: (usize, usize, &[[u8; 3]]),
) -> Option<Curve> {
    let (w, h, sensor) = ours;
    let (rw, rh, jpeg) = theirs;
    if w == 0
        || h == 0
        || rw == 0
        || rh == 0
        || w.checked_mul(h)? != sensor.len()
        || rw.checked_mul(rh)? != jpeg.len()
    {
        return None;
    }

    if !spatial_match(ours, theirs) {
        return None;
    }

    let (grid_w, grid_h) = (w.min(rw), h.min(rh));
    let mut pairs = rows::made(grid_w, grid_h, |y, row: &mut [[f32; 2]]| {
        for (x, pair) in row.iter_mut().enumerate() {
            let (u, v) = (
                (x as f32 + 0.5) / grid_w as f32,
                (y as f32 + 0.5) / grid_h as f32,
            );
            let raw = sensor[sample_index(w, h, u, v)];
            let display = jpeg_luma(jpeg[sample_index(rw, rh, u, v)]);
            let light = luma(raw);
            *pair = if raw
                .iter()
                .all(|v| v.is_finite() && *v > PIXEL_FLOOR && *v < 1.5)
                && light.is_finite()
                && display.is_finite()
                && (JPEG_FLOOR..JPEG_CEILING).contains(&display)
            {
                [light, display]
            } else {
                [f32::NAN; 2]
            };
        }
    });
    pairs.retain(|pair| pair[0].is_finite());
    if pairs.len() < 128 {
        return None;
    }

    let sorted_input = quantiles(&mut pairs, 0);
    let sorted_output = quantiles(&mut pairs, 1);
    if sorted_input[29] < 0.004 || sorted_output[29] < 0.004 {
        return None;
    }
    let mut knots = [[0.0f32; 2]; KNOTS];
    for (knot, (&x, &y)) in knots
        .iter_mut()
        .zip(sorted_input.iter().zip(&sorted_output))
    {
        *knot = [x, y];
    }
    if knots
        .windows(2)
        .any(|w| w[0][0] >= w[1][0] || w[0][1] > w[1][1])
        || knots[KNOTS - 1][1] >= 1.0
    {
        return None;
    }
    if knots[KNOTS - 1][0] < knots[0][0] * MIN_TONE_RANGE {
        return None;
    }
    let score = |candidate: &[[f32; 2]; KNOTS]| {
        pairs
            .iter()
            .map(|pair| f64::from((apply_knots(candidate, pair[0]) - pair[1]).abs()))
            .sum()
    };
    let knots = limit_elasticity(knots, &score)?;
    let white = apply_knots(&knots, MOST);
    if !white.is_finite() || white <= (STEPS - 1) as f32 * 1e-7 {
        return None;
    }
    let mut curve = Curve {
        at: sampled(|x| apply_knots(&knots, x), white),
        white,
        colour: 1.0,
    };
    curve.colour = colour(&curve, ours, theirs);
    Some(curve)
}

/// How much stronger the camera's colours are, over the whole picture, place by place.
fn colour(
    curve: &Curve,
    ours: (usize, usize, &[[f32; 3]]),
    theirs: (usize, usize, &[[u8; 3]]),
) -> f32 {
    let mine = places(ours, |p| {
        let l = luma(p);
        (l.is_finite() && l > PIXEL_FLOOR).then(|| p.map(|v| v * curve.apply(l) / l))
    });
    let camera = places(theirs, |p| Some(linear(p)));
    let strong = |p: [f32; 3]| {
        let y = luma(p);
        p.iter().map(|v| (v - y).abs()).sum::<f32>() / y.max(1e-4)
    };
    // (only where there's a colour, and the camera's picture is neither next to black nor as strong as can be)
    let mut all: Vec<f32> = mine
        .into_iter()
        .zip(camera)
        .filter_map(|(m, c)| m.zip(c))
        .filter(|(_, c)| c.iter().all(|v| (0.002..0.8).contains(v)))
        .map(|(m, c)| (strong(m), strong(c)))
        .filter(|(m, _)| *m > 0.15)
        .map(|(m, c)| c / m)
        .collect();
    if all.len() < SIDE {
        return 1.1;
    }
    let n = all.len() / 2;
    let middle = *all.select_nth_unstable_by(n, f32::total_cmp).1;
    // (a camera that also shifts its colours isn't to be followed all the way)
    middle.clamp(0.95, 1.25)
}

/// A camera's usual curve, made so much brighter or darker that the middle of the photo is as bright as in the camera's
/// picture: when the rest of that one can't be trusted.
pub fn as_bright(
    (w, h, light): (usize, usize, &[[f32; 3]]),
    (rw, rh, jpeg): (usize, usize, &[[u8; 3]]),
) -> Curve {
    let usual = Curve::usual();
    if w * h == 0 || rw * rh == 0 {
        return usual;
    }
    let middle = |mut v: Vec<f32>| {
        let n = v.len() / 2;
        *v.select_nth_unstable_by(n, f32::total_cmp).1
    };
    let mine = middle(light.iter().map(|p| luma(*p)).collect());
    let to = middle(jpeg.iter().map(|p| jpeg_luma(*p)).collect());
    if !(mine > 1e-4 && (0.002..0.95).contains(&to)) {
        return usual;
    }
    let more = (usual.back(to) / mine).clamp(0.1, 8.0);
    Curve {
        at: sampled(|x| usual.apply(x * more), 1.0),
        ..usual
    }
}

fn sampled(f: impl Fn(f32) -> f32 + Sync, white: f32) -> Vec<f32> {
    let mut at = rows::made(STEPS, 1, |_, row: &mut [f32]| {
        for (i, value) in row.iter_mut().enumerate() {
            let t = i as f32 / (STEPS - 1) as f32;
            *value = f(t * t * MOST).clamp(0.0, white);
        }
    });
    at[0] = 0.0;
    const MIN_STEP: f32 = 1e-7;
    for i in 1..STEPS - 1 {
        let floor = at[i - 1] + MIN_STEP;
        let ceiling = white - (STEPS - 1 - i) as f32 * MIN_STEP;
        at[i] = at[i].max(floor).min(ceiling);
    }
    at[STEPS - 1] = white;
    at
}

fn linear(px: [u8; 3]) -> [f32; 3] {
    static DECODED: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    let decoded = DECODED.get_or_init(|| std::array::from_fn(|i| decode(i as f32 / 255.0)));
    px.map(|v| decoded[usize::from(v)])
}

fn jpeg_luma(px: [u8; 3]) -> f32 {
    luma(linear(px))
}

fn apply_knots(knots: &[[f32; 2]; KNOTS], x: f32) -> f32 {
    if !x.is_finite() || x <= 0.0 {
        return 0.0;
    }
    let mut previous = [0.0, 0.0];
    for &point in knots {
        if x <= point[0] {
            let t = (x - previous[0]) / (point[0] - previous[0]);
            return previous[1] + t * (point[1] - previous[1]);
        }
        previous = point;
    }
    let (a, b) = (knots[KNOTS - 2], knots[KNOTS - 1]);
    let slope = ((b[1] - a[1]) / (b[0] - a[0])).clamp(0.1, 16.0);
    1.0 - (1.0 - b[1]) * (-(x - b[0]) * slope / (1.0 - b[1]).max(0.01)).exp()
}

fn limit_elasticity(
    mut knots: [[f32; 2]; KNOTS],
    score: &impl Fn(&[[f32; 2]; KNOTS]) -> f64,
) -> Option<[[f32; 2]; KNOTS]> {
    let at = |k: &[[f32; 2]; KNOTS], i: usize| {
        (
            f64::from(k[i][0]).ln(),
            (f64::from(k[i][1]) + ELASTICITY_BLACK).ln(),
        )
    };
    let slope = |k: &[[f32; 2]; KNOTS], a: usize, b: usize| {
        let ((ua, va), (ub, vb)) = (at(k, a), at(k, b));
        (vb - va) / (ub - ua)
    };
    let level = |v: f64| (v.exp() - ELASTICITY_BLACK).max(0.0) as f32;
    for _ in 0..64 {
        let Some(i) = (0..KNOTS - 1).find(|&i| slope(&knots, i, i + 1) > MAX_TONE_ELASTICITY)
        else {
            return Some(knots);
        };
        let (mut lo, mut hi) = (i, i + 1);
        while slope(&knots, lo, hi) > MAX_TONE_ELASTICITY && !(lo == 0 && hi == KNOTS - 1) {
            lo = lo.saturating_sub(1);
            hi = (hi + 1).min(KNOTS - 1);
        }
        let mut pinned = knots;
        let pinned_ok = slope(&knots, lo, hi) <= MAX_TONE_ELASTICITY;
        if pinned_ok {
            let ((ua, va), (ub, vb)) = (at(&knots, lo), at(&knots, hi));
            for k in lo + 1..hi {
                pinned[k][1] =
                    level(va + (vb - va) * (f64::from(knots[k][0]).ln() - ua) / (ub - ua));
            }
        }
        let mut free = None;
        if lo == 0 || hi == KNOTS - 1 {
            let mut candidate = knots;
            if lo == 0 {
                let (ub, vb) = at(&knots, i + 1);
                for (k, knot) in candidate.iter_mut().enumerate().take(i + 1) {
                    let (u, v) = at(&knots, k);
                    knot[1] = level(v.max(vb - TONE_REPAIR_ELASTICITY * (ub - u)));
                }
            } else {
                let (ua, va) = at(&knots, i);
                for (k, knot) in candidate.iter_mut().enumerate().skip(i + 1) {
                    let (u, v) = at(&knots, k);
                    knot[1] = level(v.min(va + TONE_REPAIR_ELASTICITY * (u - ua)));
                }
            }
            free = Some(candidate);
        }
        let next = match (pinned_ok, free) {
            (true, Some(free)) => {
                if score(&free) < score(&pinned) {
                    free
                } else {
                    pinned
                }
            }
            (true, None) => pinned,
            (false, Some(free)) => free,
            (false, None) => return None,
        };
        if next == knots {
            return None;
        }
        knots = next;
    }
    None
}

fn quantiles(values: &mut [[f32; 2]], channel: usize) -> [f32; KNOTS] {
    let n = values.len();
    let targets = std::array::from_fn(|i| {
        let (a, b) = (i * n / KNOTS, (i + 1) * n / KNOTS);
        a + (b - a) / 2
    });
    let mut selection = QuantileSelection {
        channel,
        targets,
        result: [0.0; KNOTS],
    };
    selection.select(values, 0, n, 0, KNOTS);
    selection.result
}

struct QuantileSelection {
    channel: usize,
    targets: [usize; KNOTS],
    result: [f32; KNOTS],
}

impl QuantileSelection {
    fn select(
        &mut self,
        values: &mut [[f32; 2]],
        start: usize,
        end: usize,
        first: usize,
        last: usize,
    ) {
        if first == last {
            return;
        }
        let mid = first + (last - first) / 2;
        let target = self.targets[mid];
        let (_, value, _) = values[start..end].select_nth_unstable_by(target - start, |a, b| {
            a[self.channel].total_cmp(&b[self.channel])
        });
        self.result[mid] = value[self.channel];
        self.select(values, start, target, first, mid);
        self.select(values, target + 1, end, mid + 1, last);
    }
}

/// The picture in `SIDE` by `SIDE` places, each the middle of what's in it: noise and fine things don't matter then.
fn places<T: Copy>(
    (w, h, px): (usize, usize, &[T]),
    of: impl Fn(T) -> Option<[f32; 3]>,
) -> Vec<Option<[f32; 3]>> {
    (0..SIDE * SIDE)
        .map(|i| {
            let (x, y) = (i % SIDE, i / SIDE);
            let part = |n: usize, at: usize| {
                let from = (n * at / SIDE).min(n - 1);
                from..(n * (at + 1) / SIDE).clamp(from + 1, n)
            };
            let (mut sum, mut n) = ([0.0f32; 3], 0.0);
            for y in part(h, y) {
                for p in &px[y * w..][part(w, x)] {
                    if let Some(p) = of(*p) {
                        sum = std::array::from_fn(|c| sum[c] + p[c]);
                        n += 1.0;
                    }
                }
            }
            (n > 0.0).then(|| sum.map(|v| v / n))
        })
        .collect()
}

/// Do both show the same? Where one is brighter, the other has to be as well; it may be up to 4% beside it.
fn spatial_match(ours: (usize, usize, &[[f32; 3]]), theirs: (usize, usize, &[[u8; 3]])) -> bool {
    const MOST: usize = 2;
    const IN: usize = SIDE - 2 * MOST;
    let bright = |v: Option<[f32; 3]>| v.map_or(0.0, luma);
    let a: Vec<f32> = places(ours, Some).into_iter().map(bright).collect();
    let b = places(theirs, |p| Some(linear(p)));
    let b: Vec<f32> = b.into_iter().map(bright).collect();
    let ranked = |v: &[f32], dx: usize, dy: usize| {
        let mut all: Vec<(f32, usize)> = (0..IN * IN)
            .map(|i| (v[(i / IN + dy) * SIDE + i % IN + dx], i))
            .collect();
        all.sort_by(|x, y| x.0.total_cmp(&y.0));
        ranks(&all)
    };
    let a = ranked(&a, MOST, MOST);
    let mean = (IN * IN - 1) as f64 / 2.0;
    (0..=2 * MOST).any(|dy| {
        (0..=2 * MOST).any(|dx| {
            let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
            for (x, y) in a.iter().zip(ranked(&b, dx, dy)) {
                let (x, y) = (x - mean, y - mean);
                ab += x * y;
                aa += x * x;
                bb += y * y;
            }
            ab >= 0.55 * (aa * bb).sqrt() && aa > 0.0 && bb > 0.0
        })
    })
}

fn ranks(sorted: &[(f32, usize)]) -> Vec<f64> {
    let mut out = vec![0.0; sorted.len()];
    let mut a = 0;
    while a < sorted.len() {
        let mut b = a + 1;
        while b < sorted.len() && sorted[a].0 == sorted[b].0 {
            b += 1;
        }
        for item in &sorted[a..b] {
            out[item.1] = (a + b - 1) as f64 / 2.0;
        }
        a = b;
    }
    out
}

fn sample_index(w: usize, h: usize, u: f32, v: f32) -> usize {
    let x = ((u * w as f32) as usize).min(w - 1);
    let y = ((v * h as f32) as usize).min(h - 1);
    y * w + x
}

fn pchip_slopes(points: &[(f32, f32)]) -> Vec<f32> {
    let n = points.len();
    let h: Vec<f32> = points.windows(2).map(|w| w[1].0 - w[0].0).collect();
    let d: Vec<f32> = points
        .windows(2)
        .map(|w| (w[1].1 - w[0].1) / (w[1].0 - w[0].0))
        .collect();
    let mut m = vec![0.0; n];
    for i in 1..n - 1 {
        if d[i - 1] > 0.0 && d[i] > 0.0 {
            let w1 = 2.0 * h[i] + h[i - 1];
            let w2 = h[i] + 2.0 * h[i - 1];
            m[i] = (w1 + w2) / (w1 / d[i - 1] + w2 / d[i]);
        }
    }
    m
}

fn monotone_cubic(points: &[(f32, f32)], slopes: &[f32], x: f32) -> f32 {
    let Some(i) = (0..points.len() - 1).find(|&i| x <= points[i + 1].0) else {
        return 1.0;
    };
    let (x0, y0) = points[i];
    let (x1, y1) = points[i + 1];
    let h = x1 - x0;
    let t = (x - x0) / h;
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0
        + (t3 - 2.0 * t2 + t) * h * slopes[i]
        + (-2.0 * t3 + 3.0 * t2) * y1
        + (t3 - t2) * h * slopes[i + 1]
}

#[cfg(test)]
mod tests {
    use super::super::light::encode;
    use super::*;

    fn scene(w: usize, h: usize, curve: impl Fn(f32) -> f32) -> (Vec<[f32; 3]>, Vec<[u8; 3]>) {
        scene_range(w, h, curve, 0.94)
    }

    fn scene_range(
        w: usize,
        h: usize,
        curve: impl Fn(f32) -> f32,
        range: f32,
    ) -> (Vec<[f32; 3]>, Vec<[u8; 3]>) {
        let mut raw = Vec::with_capacity(w * h);
        let mut jpeg = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let index = y * w + x;
                let t = index as f32 / (w * h - 1).max(1) as f32;
                let l = 0.001 + range * t;
                let shown = curve(l);
                let encoded = |v: f32| {
                    let s = if v <= 0.003_130_8 {
                        12.92 * v
                    } else {
                        1.055 * v.powf(1.0 / 2.4) - 0.055
                    };
                    (s.clamp(0.0, 1.0) * 255.0).round() as u8
                };
                raw.push([(l * 65535.0).round() / 65535.0; 3]);
                jpeg.push([encoded(shown); 3]);
            }
        }
        (raw, jpeg)
    }

    fn at(curve: &Curve, l: f32) -> f32 {
        curve.apply(l)
    }

    #[test]
    fn all_small_random_sizes_are_safe() {
        let mut seed = 0x7a4d_91e2_c653_0bf5u64;
        for h in 0..=9 {
            for w in 0..=9 {
                let raw: Vec<_> = (0..w * h)
                    .map(|_| {
                        seed ^= seed << 13;
                        seed ^= seed >> 7;
                        seed ^= seed << 17;
                        let v = (seed >> 16) as u16;
                        [v, v.rotate_left(3), v.rotate_right(5)].map(|v| f32::from(v) / 65535.0)
                    })
                    .collect();
                let jpeg: Vec<_> = raw.iter().map(|p| p.map(|v| (v * 255.0) as u8)).collect();
                let _ = like_camera((w, h, &raw), (w, h, &jpeg));
            }
        }
    }

    #[test]
    fn fits_five_camera_curves_within_one_percent() {
        let known = [
            |x: f32| x,
            |x: f32| x.powf(0.95),
            |x: f32| x * 0.9 + x * x * 0.1,
            |x: f32| x * 0.75 + x * x * 0.25,
            |x: f32| x * 0.6 + x * x * 0.4,
        ];
        for f in known {
            let (raw, jpeg) = scene_range(256, 128, f, 0.79);
            let fitted =
                like_camera((256, 128, &raw), (256, 128, &jpeg)).expect("the same scene fits");
            for i in 1..=79 {
                let x = i as f32 / 100.0;
                assert!(
                    (at(&fitted, x) - f(x)).abs() < 0.01,
                    "{x}: {} vs {}",
                    at(&fitted, x),
                    f(x)
                );
            }
        }
    }

    #[test]
    fn a_three_percent_crop_and_changed_dimensions_keep_the_fit() {
        let (raw, jpeg) = scene(300, 200, |x| x.powf(0.95));
        let mut raw_crop = Vec::new();
        let mut crop = Vec::new();
        for y in 0..194 {
            raw_crop.extend_from_slice(&raw[y * 300 + 9..y * 300 + 300]);
            crop.extend_from_slice(&jpeg[y * 300 + 9..y * 300 + 300]);
        }
        let base = like_camera((300, 200, &raw), (300, 200, &jpeg)).unwrap();
        let cut = like_camera((291, 194, &raw_crop), (291, 194, &crop)).unwrap();
        for i in 1..=84 {
            let x = i as f32 / 100.0;
            assert!(
                (base.apply(x) - cut.apply(x)).abs() < 0.01,
                "{x}: {} vs {}",
                base.apply(x),
                cut.apply(x)
            );
        }
        let (small_raw, small_jpeg): (Vec<_>, Vec<_>) = (0..100)
            .flat_map(|y| (0..150).map(move |x| (2 * y + 1, 2 * x + 1)))
            .map(|(y, x)| (raw[y * 300 + x], jpeg[y * 300 + x]))
            .unzip();
        let small = like_camera((150, 100, &small_raw), (150, 100, &small_jpeg)).unwrap();
        for i in 1..=84 {
            let x = i as f32 / 100.0;
            assert!((base.apply(x) - small.apply(x)).abs() < 0.01, "{x}");
        }
    }

    #[test]
    fn every_fitted_curve_is_monotone_and_invertible() {
        let mut seed = 0x4b1d_2ea7_90c3_f685u64;
        for _ in 0..40 {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            let exponent = 0.5 + (seed as u32 as f32 / u32::MAX as f32) * 1.5;
            let (raw, jpeg) = scene(32, 16, |x| x.powf(exponent));
            if let Some(curve) = like_camera((32, 16, &raw), (32, 16, &jpeg)) {
                let mut previous = 0.0;
                for i in 0..=2000 {
                    let x = i as f32 / 2000.0;
                    let value = curve.apply(x);
                    assert!(
                        value.is_finite()
                            && value >= previous
                            && (0.0..=curve.white).contains(&value)
                    );
                    previous = value;
                    assert!((curve.back(value) - x).abs() < 0.001);
                }
            }
        }
    }

    #[test]
    fn the_five_unusable_preview_cases_are_refused() {
        let (raw, jpeg) = scene(32, 16, |x| x.powf(0.9));
        assert!(like_camera((0, 0, &[]), (0, 0, &[])).is_none());
        assert!(like_camera((4, 4, &raw[..16]), (4, 4, &jpeg[..16])).is_none());

        let black_raw = vec![[0.00001; 3]; 256];
        let black_jpeg = vec![[2; 3]; 256];
        assert!(like_camera((16, 16, &black_raw), (16, 16, &black_jpeg)).is_none());

        let bw_raw: Vec<_> = (0..256)
            .map(|i| if i % 2 == 0 { [0.0; 3] } else { [1.0; 3] })
            .collect();
        let bw_jpeg: Vec<_> = (0..256)
            .map(|i| if i % 2 == 0 { [0; 3] } else { [u8::MAX; 3] })
            .collect();
        assert!(like_camera((16, 16, &bw_raw), (16, 16, &bw_jpeg)).is_none());

        let mut unrelated = jpeg.clone();
        unrelated.reverse();
        assert!(like_camera((32, 16, &raw), (32, 16, &unrelated)).is_none());
    }

    #[test]
    fn stronger_colours_of_the_camera_are_found() {
        let (mut raw, _) = scene_range(128, 64, |x| x, 0.5);
        for (i, p) in raw.iter_mut().enumerate() {
            let l = p[0];
            let c = [0.8, 0.9, 1.2][i % 128 * 3 / 128];
            *p = [l * c, l, l * (2.0 - c)];
        }
        let mut jpeg = Vec::new();
        for p in &raw {
            let l = luma(*p);
            jpeg.push(p.map(|v| (encode((l + (v - l) * 1.2).max(0.0)) * 255.0).round() as u8));
        }
        let curve = like_camera((128, 64, &raw), (128, 64, &jpeg)).unwrap();
        assert!((curve.colour - 1.2).abs() < 0.04, "{}", curve.colour);
    }

    #[test]
    fn elasticity_limit_repairs_the_two_population_step() {
        let x = |i: usize| 0.01 * 1.15f32.powi(i as i32);
        let mut pairs = Vec::new();
        for i in 0..620 {
            let input = 0.04 + 0.012 * i as f32 / 620.0;
            pairs.push((input, 1.7 * input));
        }
        for i in 0..380 {
            let input = 0.02 * 10.0f32.powf(i as f32 / 380.0);
            pairs.push((input, 2.64 * input));
        }
        let mut xs: Vec<_> = pairs.iter().map(|p| p.0).collect();
        let mut ys: Vec<_> = pairs.iter().map(|p| p.1).collect();
        xs.sort_by(f32::total_cmp);
        ys.sort_by(f32::total_cmp);
        let knots = std::array::from_fn(|i| {
            let a = i * xs.len() / KNOTS;
            let b = (i + 1) * xs.len() / KNOTS;
            let mid = a + (b - a) / 2;
            [xs[mid], ys[mid]]
        });
        let elasticity = |knots: &[[f32; 2]; KNOTS]| {
            knots
                .windows(2)
                .map(|w| {
                    ((f64::from(w[1][1]) + ELASTICITY_BLACK)
                        / (f64::from(w[0][1]) + ELASTICITY_BLACK))
                        .ln()
                        / (f64::from(w[1][0]) / f64::from(w[0][0])).ln()
                })
                .fold(0.0f64, f64::max)
        };
        assert!(elasticity(&knots) > MAX_TONE_ELASTICITY);
        let repaired = limit_elasticity(knots, &|k| {
            pairs
                .iter()
                .map(|&(x, y)| f64::from((apply_knots(k, x) - y).abs()))
                .sum()
        })
        .unwrap();
        assert!(elasticity(&repaired) <= MAX_TONE_ELASTICITY + 1e-3);
        assert!(repaired.windows(2).all(|w| w[1][1] >= w[0][1]));
        let smooth: [[f32; 2]; KNOTS] = std::array::from_fn(|i| {
            let x = 0.01 * 1.15f32.powi(i as i32);
            [x, 0.9 * (x / (x + 0.18))]
        });
        assert_eq!(limit_elasticity(smooth, &|_| 0.0), Some(smooth));
        assert!(x(31) > x(0));
    }

    #[test]
    fn a_top_step_is_repaired_on_the_side_supported_by_the_pixels() {
        let x = |i: usize| 0.01 * 1.15f64.powi(i as i32);
        let stepped: [[f32; 2]; KNOTS] = std::array::from_fn(|i| {
            [
                x(i) as f32,
                (0.3 * x(i) * if i >= 30 { 3.0 } else { 1.0 }) as f32,
            ]
        });
        let pairs = |gain: f64| {
            (0..4000)
                .map(|j| x(0) * (x(31) / x(0)).powf(f64::from(j) / 3999.0))
                .map(|x| (x, 0.3 * x * if x >= 0.62 { gain } else { 1.0 }))
                .collect::<Vec<_>>()
        };
        let free = limit_elasticity(stepped, &|knots| {
            pairs(1.0)
                .iter()
                .map(|&(x, y)| f64::from((apply_knots(knots, x as f32) - y as f32).abs()))
                .sum()
        })
        .unwrap();
        assert_eq!(&free[..30], &stepped[..30]);
        let (u29, v29) = (
            x(29).ln(),
            (f64::from(stepped[29][1]) + ELASTICITY_BLACK).ln(),
        );
        for (k, knot) in free.iter().enumerate().skip(30) {
            let limit = (v29 + TONE_REPAIR_ELASTICITY * (x(k).ln() - u29)).exp() - ELASTICITY_BLACK;
            assert!(f64::from(knot[1]) <= limit + 1e-6);
        }
        let pinned = limit_elasticity(stepped, &|knots| {
            pairs(3.0)
                .iter()
                .map(|&(x, y)| f64::from((apply_knots(knots, x as f32) - y as f32).abs()))
                .sum()
        })
        .unwrap();
        assert_eq!(pinned[31], stepped[31]);
        assert!(pinned[29][1] > stepped[29][1] && pinned[30][1] < stepped[30][1]);
    }

    #[test]
    fn usual_curve_is_smooth_bounded_and_invertible() {
        let curve = Curve::usual();
        const ANCHORS: [(f32, f32); 13] = [
            (0.03, -4.5),
            (0.06, -3.6),
            (0.1, -2.85),
            (0.2, -1.75),
            (0.3, -1.05),
            (0.4, -0.5),
            (0.5, 0.0),
            (0.6, 0.5),
            (0.7, 1.0),
            (0.8, 1.5),
            (0.9, 2.1),
            (0.95, 2.5),
            (0.98, 2.9),
        ];
        let white_light = 2.0f32.powf(3.166_666_7);
        for (output, stops) in ANCHORS {
            let input = 2.0f32.powf(stops) / white_light;
            assert!((curve.apply(input) - decode(output)).abs() < 0.002);
        }
        let mut previous = 0.0;
        for i in 0..=10_000 {
            let x = i as f32 / 10_000.0;
            let y = curve.apply(x);
            assert!(y.is_finite() && y >= previous && (0.0..=1.0).contains(&y));
            assert!((curve.back(y) - x).abs() < 0.001);
            previous = y;
        }
        assert_eq!(curve.apply(0.0), 0.0);
        assert!((curve.apply(1.0) - 1.0).abs() < 0.001);
        assert!((curve.apply(1.0 / white_light) - decode(0.5)).abs() < 0.002);
    }
}
