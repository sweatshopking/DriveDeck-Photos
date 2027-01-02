// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the craft-libs contributors
// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the LightCraft contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! Brighter shadows and calmer highlights, place by place: a dark corner gets lighter as a whole, and what's in it
//! keeps its contrast.
//!
//! From craft-libs (github.com/storytold/craft-libs at 0fa6614, `crates/develop/src/local.rs`) and LightCraft
//! (github.com/storytold/lightcraft at 28396e3, `crates/pipeline/src/finish.rs`), taken under the MIT licence:
//! packaging/THIRD-PARTY.md. Changed here: it takes light in sRGB's colours, and only says how many stops each
//! pixel moves.

use super::light::step;
use super::noise::gaussian;
use super::rows;

const GREY: f32 = 0.18;
const BASE_EPS: f32 = 0.35;

/// How bright it is around each pixel, in stops from middle grey.
pub struct Around {
    w: usize,
    h: usize,
    small: (usize, usize),
    guide: Vec<f32>,
    slope: Vec<f32>,
    offset: Vec<f32>,
}

impl Around {
    /// `luma`: how bright each pixel is, 1 being the sensor's white.
    pub fn new(w: usize, h: usize, luma: &[f32]) -> Self {
        let log = rows::made(w, h, |y, row: &mut [f32]| {
            for (to, l) in row.iter_mut().zip(&luma[y * w..]) {
                *to = (l.max(1e-7) / GREY).log2();
            }
        });
        let long = w.max(h);
        let sigma = (0.015 * long as f32).max(1.0);
        let step = (sigma / 3.0).floor().clamp(1.0, 16.0) as usize;
        let (sw, sh) = (w.div_ceil(step).max(1), h.div_ceil(step).max(1));
        // (specks and thin lines don't count as a place of their own)
        let guide = detail_free(
            &log,
            w,
            h,
            ((0.0015 * long as f64).round() as usize).min(24),
        );
        drop(log);
        let small = resize_filter(&guide, w, h, sw, sh, false);
        let s = sigma / step as f32;
        let mean = gaussian(sw, sh, &small, s);
        let square: Vec<f32> = small.iter().map(|v| v * v).collect();
        let square = gaussian(sw, sh, &square, s);
        let a: Vec<f32> = square
            .iter()
            .zip(&mean)
            .map(|(c, m)| {
                let var = (c - m * m).max(0.0);
                var / (var + BASE_EPS)
            })
            .collect();
        let b: Vec<f32> = mean.iter().zip(&a).map(|(m, a)| m - a * m).collect();
        Around {
            w,
            h,
            small: (sw, sh),
            guide,
            slope: gaussian(sw, sh, &a, s),
            offset: gaussian(sw, sh, &b, s),
        }
    }

    fn at(&self, x: usize, y: usize) -> f32 {
        let (sw, sh) = self.small;
        sample(&self.slope, sw, sh, x, y, self.w, self.h) * self.guide[y * self.w + x]
            + sample(&self.offset, sw, sh, x, y, self.w, self.h)
    }

    /// So many stops brighter this pixel gets. `exposure`: in stops, added to the light by someone else.
    pub fn stops(&self, x: usize, y: usize, exposure: f32, highlights: f32, shadows: f32) -> f32 {
        let here = self.at(x, y) + exposure;
        let dark = 1.0 - step(-4.8, 0.3, here);
        shadows * 1.7 * dark * dark.sqrt() + highlights * 1.7 * step(-1.0, 2.8, here)
    }
}

fn filter_weights(src: usize, dst: usize, bilinear: bool) -> Vec<(usize, Vec<f32>)> {
    let scale = src as f32 / dst as f32;
    let fscale = scale.max(1.0);
    let support = if bilinear { 1.0 } else { 0.5 } * fscale;
    (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale;
            let lo = ((center - support).floor() as isize).max(0) as usize;
            let hi = ((center + support).ceil() as usize).min(src);
            let mut weights: Vec<f32> = (lo..hi)
                .map(|j| {
                    let x = ((j as f32 + 0.5 - center) / fscale).abs();
                    if bilinear {
                        (1.0 - x).max(0.0)
                    } else if x <= 0.5 {
                        1.0
                    } else {
                        0.0
                    }
                })
                .collect();
            let sum: f32 = weights.iter().sum();
            if sum.abs() > 1e-8 {
                weights.iter_mut().for_each(|v| *v /= sum);
            } else if !weights.is_empty() {
                let n = weights.len() as f32;
                weights.iter_mut().for_each(|v| *v = 1.0 / n);
            }
            (lo, weights)
        })
        .collect()
}

fn resize_horizontal(src: &[f32], w: usize, h: usize, nw: usize, bilinear: bool) -> Vec<f32> {
    let wx = filter_weights(w, nw, bilinear);
    let mut out = vec![0.0; nw * h];
    rows::each(&mut out, nw, |y, row| {
        for (x, v) in row.iter_mut().enumerate() {
            let (lo, weights) = &wx[x];
            for (k, wt) in weights.iter().enumerate() {
                *v += src[y * w + lo + k] * wt;
            }
        }
    });
    out
}

fn resize_vertical(src: &[f32], w: usize, h: usize, nh: usize, bilinear: bool) -> Vec<f32> {
    let wy = filter_weights(h, nh, bilinear);
    let mut out = vec![0.0; w * nh];
    rows::each(&mut out, w, |y, row| {
        let (lo, weights) = &wy[y];
        for (k, wt) in weights.iter().enumerate() {
            for (v, &sample) in row.iter_mut().zip(&src[(lo + k) * w..(lo + k + 1) * w]) {
                *v += sample * wt;
            }
        }
    });
    out
}

fn resize_filter(
    src: &[f32],
    w: usize,
    h: usize,
    nw: usize,
    nh: usize,
    bilinear: bool,
) -> Vec<f32> {
    if (nw, nh) == (w, h) {
        return src.to_vec();
    }
    if nw.saturating_mul(h) > w.saturating_mul(nh).saturating_mul(4) {
        let vertical = resize_vertical(src, w, h, nh, bilinear);
        resize_horizontal(&vertical, w, nh, nw, bilinear)
    } else {
        let horizontal = resize_horizontal(src, w, h, nw, bilinear);
        resize_vertical(&horizontal, nw, h, nh, bilinear)
    }
}

fn median_row(src: &[f32], out: &mut [f32], radius: usize) {
    let n = src.len();
    if n == 0 {
        return;
    }
    let at = |i: isize| total_key(src[i.clamp(0, n as isize - 1) as usize]);
    let r = radius as isize;
    let mut window: Vec<i32> = (-r..=r).map(at).collect();
    window.sort_unstable();
    for (x, output) in out.iter_mut().enumerate() {
        *output = f32::from_bits(total_key_inv(window[radius]));
        let (old, new) = (at(x as isize - r), at(x as isize + r + 1));
        if old != new {
            let (mut i, mut j) = (0u32, 0u32);
            for &value in &window {
                i += u32::from(value < old);
                j += u32::from(value < new);
            }
            let (i, j) = (i as usize, j as usize);
            if j > i {
                window.copy_within(i + 1..j, i);
                window[j - 1] = new;
            } else {
                window.copy_within(j..i, j + 1);
                window[j] = new;
            }
        }
    }
}

fn total_key(value: f32) -> i32 {
    let bits = value.to_bits() as i32;
    bits ^ (((bits >> 31) as u32) >> 1) as i32
}

fn total_key_inv(key: i32) -> u32 {
    (key ^ (((key >> 31) as u32) >> 1) as i32) as u32
}

fn median_hv(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || src.is_empty() {
        return src.to_vec();
    }
    let mut horizontal = vec![0.0; src.len()];
    rows::each(&mut horizontal, w, |y, row| {
        median_row(&src[y * w..(y + 1) * w], row, radius)
    });
    let mut transposed = vec![0.0; src.len()];
    rows::each(&mut transposed, h, |x, row| {
        for (y, v) in row.iter_mut().enumerate() {
            *v = horizontal[y * w + x];
        }
    });
    let mut filtered = vec![0.0; src.len()];
    rows::each(&mut filtered, h, |x, row| {
        median_row(&transposed[x * h..(x + 1) * h], row, radius)
    });
    let mut out = vec![0.0; src.len()];
    rows::each(&mut out, w, |y, row| {
        for (x, v) in row.iter_mut().enumerate() {
            *v = filtered[x * h + y];
        }
    });
    out
}

fn detail_free(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    if radius == 0 || src.is_empty() {
        return src.to_vec();
    }
    let (lw, lh) = (w.div_ceil(3).max(1), h.div_ceil(3).max(1));
    if (lw, lh) == (w, h) {
        return median_hv(src, w, h, radius);
    }
    let low = resize_filter(src, w, h, lw, lh, false);
    let low = median_hv(&low, lw, lh, radius);
    let wide = resize_filter(&low, lw, lh, w, lh, true);
    let wy = filter_weights(lh, h, true);
    let mut out = median_hv(src, w, h, radius);
    rows::each(&mut out, w, |y, row| {
        let (lo, weights) = &wy[y];
        for (x, value) in row.iter_mut().enumerate() {
            let mut coarse = 0.0;
            for (k, wt) in weights.iter().enumerate() {
                coarse += wide[(lo + k) * w + x] * wt;
            }
            let original = src[y * w + x];
            let (low, high) = (value.min(coarse), value.max(coarse));
            *value = if original < low {
                low
            } else if original > high {
                high
            } else {
                original
            };
        }
    });
    out
}

fn sample(src: &[f32], sw: usize, sh: usize, x: usize, y: usize, w: usize, h: usize) -> f32 {
    let fx = ((x as f32 + 0.5) * sw as f32 / w as f32 - 0.5).clamp(0.0, sw as f32 - 1.0);
    let fy = ((y as f32 + 0.5) * sh as f32 / h as f32 - 0.5).clamp(0.0, sh as f32 - 1.0);
    let (x0, y0) = (fx.floor() as usize, fy.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(sw - 1), (y0 + 1).min(sh - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let a = src[y0 * sw + x0] * (1.0 - tx) + src[y0 * sw + x1] * tx;
    let b = src[y1 * sw + x0] * (1.0 - tx) + src[y1 * sw + x1] * tx;
    a * (1.0 - ty) + b * ty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dark_half_gets_lighter_as_a_whole() {
        let (w, h) = (120, 80);
        // (left dark, right bright, both with fine stripes)
        let luma: Vec<f32> = (0..w * h)
            .map(|i| {
                let x = i % w;
                let stripe = if x % 8 < 4 { 1.2 } else { 1.0 };
                (if x < w / 2 { 0.01 } else { 0.7 }) * stripe
            })
            .collect();
        let a = Around::new(w, h, &luma);
        let (dark, bright) = (
            a.stops(20, 40, 0.0, 0.0, 1.0),
            a.stops(100, 40, 0.0, 0.0, 1.0),
        );
        assert!(dark > 0.8 && bright < 0.1, "{dark} {bright}");
        // (the stripes move alike: their contrast stays)
        let next = a.stops(24, 40, 0.0, 0.0, 1.0);
        assert!((dark - next).abs() < 0.12, "{dark} {next}");
        let calm = a.stops(100, 40, 0.0, -1.0, 0.0);
        assert!(
            calm < -0.8 && a.stops(20, 40, 0.0, -1.0, 0.0).abs() < 0.01,
            "{calm}"
        );
    }

    #[test]
    fn any_size_goes() {
        for w in 1..=9 {
            for h in 1..=9 {
                let luma = [0.0, 1.0, 0.3, f32::MIN_POSITIVE].repeat(w * h);
                let a = Around::new(w, h, &luma[..w * h]);
                for (x, y) in (0..w).flat_map(|x| (0..h).map(move |y| (x, y))) {
                    assert!(a.stops(x, y, 9.0, -1.0, 1.0).is_finite());
                }
            }
        }
    }
}
