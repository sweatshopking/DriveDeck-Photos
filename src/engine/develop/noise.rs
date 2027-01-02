// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the craft-libs contributors
// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the LightCraft contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! Takes the noise out of a RAW photo: how much there is, it measures in the photo itself.
//!
// Ported from craft-libs (github.com/storytold/craft-libs at 0fa6614, MIT or Apache-2.0, taken
// under MIT): `crates/develop/src/nrc_joint.rs` (`noise_model`, `push_samples`, `fit_noise`,
// `robust_line`, `pilot`, `pilot_pick`, `distance_run`, `weight`, `path_weight`, `diffuse`,
// `scale_plan`, `strength`, `tolerance`, `speck_brake`, `median8`, `speck_share`, `despeck`,
// `denoise_with`) and `crates/develop/src/local.rs` (`fit_nonneg_line`, `NrcNoise::var`).
// Brightness is ported from LightCraft at 28396e3, `crates/pipeline/src/local.rs`
// (`nr_params`, `nr_radius`, `apply_luminance`), reached by `lib.rs::denoise_scene` ->
// `local::denoise`; this pipeline does not use `camera_raw/spatial.rs`. Changed here: RGB16
// input/output, full-channel preservation, separate strengths, and the pipeline's default
// detail/smoothness values.
// Row parallelism uses this app's `rows` module instead of rayon; filter sums and their order
// are retained.

use super::rows;

const SAMPLES: usize = 131_072;
const BANDS: usize = 16;
const NR_MIN_SIGMA: f32 = 1.0;
const NR_MIN_BLEND: f32 = 0.01;
const MIN_VARIANCE: f32 = 1e-14;
const Y_COEFFICIENTS: [f32; 3] = [0.2627, 0.6780, 0.0593];

#[cfg(test)]
/// A fitted shot-noise slope and read-noise floor for Y, R-Y and B-Y.
///
/// The variance in a plane is `shot_variance[i] * luminance + read_variance[i]`. Noise is
/// measured after white balance, from high-pass residuals in the image itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Measured {
    pub shot_variance: [f32; 3],
    pub read_variance: [f32; 3],
    pub brightest_sample: [f32; 3],
    pub samples: usize,
}

#[derive(Clone, Copy, Debug)]
struct Noise {
    alpha: [f32; 3],
    beta: [f32; 3],
    ymax: [f32; 3],
    floor: [f32; 3],
}

impl Noise {
    fn variance(self, plane: usize, luminance: f32) -> f32 {
        (self.alpha[plane] * luminance.max(0.0).min(self.ymax[plane]) + self.beta[plane])
            .max(self.floor[plane])
    }
}

fn yuv(rgb: [f32; 3]) -> [f32; 3] {
    let y = Y_COEFFICIENTS[0] * rgb[0] + Y_COEFFICIENTS[1] * rgb[1] + Y_COEFFICIENTS[2] * rgb[2];
    [y, rgb[0] - y, rgb[2] - y]
}

fn sample_stride(len: usize) -> usize {
    len.div_ceil(SAMPLES).max(1) | 1
}

fn measure(w: usize, h: usize, px: &[[u16; 3]]) -> (Noise, usize) {
    let floor = [MIN_VARIANCE; 3];
    let fallback = Noise {
        alpha: [0.0; 3],
        beta: floor,
        ymax: [0.0; 3],
        floor,
    };
    let Some(len) = w.checked_mul(h) else {
        return (fallback, 0);
    };
    if w < 3 || h < 3 || len != px.len() {
        return (fallback, 0);
    }

    let mut samples = Vec::new();
    let stride = sample_stride(len);
    for index in (0..len).step_by(stride) {
        let (x, y) = (index % w, index / w);
        if x == 0 || y == 0 || x + 1 == w || y + 1 == h {
            continue;
        }
        let center = yuv(px[index].map(|v| f32::from(v) / 65535.0));
        let mut residual = [[0.0f32; 3]; 3];
        let mut brightness = 0.0;
        let mut valid = true;
        for (scale, delta) in [1usize, 2, 4].into_iter().enumerate() {
            let delta = delta.min(x).min(y).min(w - x - 1).min(h - y - 1);
            let indices = [
                index - delta,
                index + delta,
                index - delta * w,
                index + delta * w,
            ];
            let mut mean = [0.0f32; 3];
            for neighbor in indices {
                let p = yuv(px[neighbor].map(|v| f32::from(v) / 65535.0));
                for c in 0..3 {
                    mean[c] += 0.25 * p[c];
                }
            }
            residual[scale] = std::array::from_fn(|c| (center[c] - mean[c]).powi(2));
            brightness += mean[0] / 3.0;
            valid &= center.iter().chain(mean.iter()).all(|v| v.is_finite());
        }
        if valid {
            samples.push((brightness.max(0.0), residual));
        }
    }
    let count = samples.len();
    if samples.is_empty() {
        return (fallback, 0);
    }

    let mut keys: Vec<(i32, u32)> = samples
        .iter()
        .enumerate()
        .map(|(index, sample)| {
            let bits = sample.0.to_bits() as i32;
            (bits ^ (((bits >> 31) as u32) >> 1) as i32, index as u32)
        })
        .collect();
    keys.sort_unstable();
    let sorted: Vec<_> = keys
        .iter()
        .filter_map(|&(_, index)| samples.get(index as usize).copied())
        .collect();
    let per = sorted.len().div_ceil(BANDS).max(32);
    let mut points: [Vec<(f64, f64, f64)>; 3] = std::array::from_fn(|_| Vec::new());
    let mut residuals = Vec::with_capacity(per);
    for band in sorted.chunks(per).filter(|band| band.len() >= 32) {
        let brightness =
            band.iter().map(|sample| f64::from(sample.0)).sum::<f64>() / band.len() as f64;
        for (plane, points) in points.iter_mut().enumerate() {
            let mut variance = f64::from(floor[plane]);
            for scale in 0..3 {
                residuals.clear();
                residuals.extend(band.iter().map(|sample| sample.1[scale][plane]));
                let middle = residuals.len() / 2;
                let (_, median, _) = residuals.select_nth_unstable_by(middle, f32::total_cmp);
                variance = variance.max(f64::from(*median) / (0.454_936_4 * 1.25));
            }
            points.push((brightness, variance, band.len() as f64));
        }
    }
    let mut model = fallback;
    for (plane, points) in points.iter().enumerate() {
        if let Some(&(alpha, beta, ymax)) = robust_line(points).as_ref() {
            model.alpha[plane] = alpha;
            model.beta[plane] = beta.max(floor[plane]);
            model.ymax[plane] = ymax;
        }
    }
    (model, count)
}

fn fit_nonneg_line(points: &[(f64, f64, f64)]) -> (f64, f64) {
    let weight = points.iter().map(|p| p.2).sum::<f64>().max(1e-300);
    let (mean_x, mean_y) = (
        points.iter().map(|p| p.2 * p.0).sum::<f64>() / weight,
        points.iter().map(|p| p.2 * p.1).sum::<f64>() / weight,
    );
    let (covariance, variance_x) = points.iter().fold((0.0, 0.0), |(cov, var), p| {
        (
            cov + p.2 * (p.0 - mean_x) * (p.1 - mean_y),
            var + p.2 * (p.0 - mean_x).powi(2),
        )
    });
    if variance_x > 0.0 {
        let alpha = covariance / variance_x;
        let beta = mean_y - alpha * mean_x;
        if alpha >= 0.0 && beta >= 0.0 {
            return (alpha, beta);
        }
    }
    let error = |alpha: f64, beta: f64| {
        points
            .iter()
            .map(|p| p.2 * (p.1 - alpha * p.0 - beta).powi(2))
            .sum::<f64>()
    };
    let xx = points.iter().map(|p| p.2 * p.0 * p.0).sum::<f64>();
    let through_origin = if xx > 0.0 {
        (points.iter().map(|p| p.2 * p.0 * p.1).sum::<f64>() / xx).max(0.0)
    } else {
        0.0
    };
    let constant = mean_y.max(0.0);
    if error(through_origin, 0.0) < error(0.0, constant) {
        (through_origin, 0.0)
    } else {
        (0.0, constant)
    }
}

fn robust_line(points: &[(f64, f64, f64)]) -> Option<(f32, f32, f32)> {
    if points.is_empty() {
        return None;
    }
    let (mut alpha, mut beta) = fit_nonneg_line(&points[..points.len().div_ceil(2)]);
    let mut ymax = 0.0f32;
    for _ in 0..4 {
        let weighted: Vec<_> = points
            .iter()
            .filter_map(|&(y, variance, weight)| {
                let excess = variance / (alpha * y + beta).max(1e-14);
                let fade = (5.0 - excess).clamp(0.0, 1.0);
                (fade > 0.0).then_some((
                    y,
                    variance,
                    weight * (2.0 / excess.max(2.0)).powi(4) * fade,
                ))
            })
            .collect();
        if !weighted.is_empty() {
            (alpha, beta) = fit_nonneg_line(&weighted);
            ymax = weighted.iter().map(|p| p.0 as f32).fold(0.0, f32::max);
        }
    }
    Some((alpha as f32, beta as f32, ymax))
}

#[cfg(test)]
/// Measure noise in the picture: plane order is Y, R-Y and B-Y.
pub fn measured(w: usize, h: usize, px: &[[u16; 3]]) -> Measured {
    let (noise, samples) = measure(w, h, px);
    Measured {
        shot_variance: noise.alpha,
        read_variance: noise.beta,
        brightest_sample: noise.ymax,
        samples,
    }
}

fn distance(a: [f32; 3], b: [f32; 3], noise: Noise) -> f32 {
    let luminance = 0.5 * (a[0] + b[0]);
    let allowance = (0.025 * luminance.max(0.0)).powi(2);
    let term = |plane: usize, delta: f32| {
        let variance = noise.variance(plane, luminance);
        (delta.powi(2) - variance).max(0.0) / (3.0 * variance + allowance)
    };
    term(0, a[0] - b[0]) + term(1, a[1] - b[1]) + term(2, a[2] - b[2])
}

#[inline]
fn weight(distance: f32, path: f32) -> f32 {
    let m = distance.max(path);
    if m == 0.0 { 1.0 } else { (-m).exp() }
}

#[inline]
fn path_weight(distance: f32, path: f32) -> f32 {
    if distance == 0.0 {
        path
    } else {
        (-distance).exp().min(path)
    }
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn axis_mean(a: [f32; 3], p: [f32; 3], b: [f32; 3], noise: Noise) -> ([f32; 3], f32) {
    let mean = std::array::from_fn(|c| (a[c] + p[c] + b[c]) / 3.0);
    let variation = (0..3)
        .map(|c| {
            ((a[c] - mean[c]).powi(2) + (p[c] - mean[c]).powi(2) + (b[c] - mean[c]).powi(2))
                / (9.0 * noise.variance(c, p[0]))
        })
        .sum();
    (mean, variation)
}

fn pilot_pick(
    isotropic: [f32; 3],
    horizontal: [f32; 3],
    vh: f32,
    vertical: [f32; 3],
    vv: f32,
) -> [f32; 3] {
    let sv = smoothstep(0.8, 1.25, vh / 4.0f32.max(4.0 * vv));
    let sh = smoothstep(0.8, 1.25, vv / 4.0f32.max(4.0 * vh));
    if sv >= 1.0 {
        vertical
    } else if sh >= 1.0 {
        horizontal
    } else {
        std::array::from_fn(|c| {
            isotropic[c] + (vertical[c] - isotropic[c]) * sv + (horizontal[c] - isotropic[c]) * sh
        })
    }
}

pub(super) trait BlurPixel: Copy + Default + Send + Sync {
    fn zero() -> Self;
    fn madd(self, other: Self, weight: f32) -> Self;
}

impl BlurPixel for f32 {
    fn zero() -> Self {
        0.0
    }

    fn madd(self, other: Self, weight: f32) -> Self {
        self + other * weight
    }
}

impl BlurPixel for [f32; 3] {
    fn zero() -> Self {
        [0.0; 3]
    }

    fn madd(self, other: Self, weight: f32) -> Self {
        [
            self[0] + other[0] * weight,
            self[1] + other[1] * weight,
            self[2] + other[2] * weight,
        ]
    }
}

fn box_radii(sigma: f32) -> [usize; 3] {
    let sigma = if sigma.is_nan() {
        0.0
    } else {
        sigma.clamp(0.0, 65_536.0)
    };
    let n = 3.0f32;
    let w_ideal = (12.0 * sigma * sigma / n + 1.0).sqrt();
    let mut wl = w_ideal.floor() as i32;
    if wl % 2 == 0 {
        wl -= 1;
    }
    let wu = wl + 2;
    let m_ideal = (12.0 * sigma * sigma
        - n * (i64::from(wl) * i64::from(wl)) as f32
        - 4.0 * n * wl as f32
        - 3.0 * n)
        / (-4.0 * wl as f32 - 4.0);
    let m = m_ideal.round() as i32;
    std::array::from_fn(|i| (((if (i as i32) < m { wl } else { wu }) - 1) / 2).max(0) as usize)
}

fn box_row<T: BlurPixel>(row: &mut [T], tmp: &mut Vec<T>, radius: usize) {
    let w = row.len();
    if radius == 0 || w == 0 {
        return;
    }
    tmp.clear();
    tmp.extend_from_slice(row);
    let source = &tmp[..];
    let last = w - 1;
    let inv = 1.0 / (2 * radius + 1) as f32;
    let mut acc = T::zero().madd(source[0], radius as f32);
    for &value in &source[..=radius.min(last)] {
        acc = acc.madd(value, 1.0);
    }
    if radius > last {
        acc = acc.madd(source[last], (radius - last) as f32);
    }
    for x in 0..w {
        row[x] = T::zero().madd(acc, inv);
        acc = acc
            .madd(source[(x + radius + 1).min(last)], 1.0)
            .madd(source[x.saturating_sub(radius)], -1.0);
    }
}

fn box_vertical<T: BlurPixel>(src: &[T], dst: &mut Vec<T>, w: usize, h: usize, radius: usize) {
    let inv = 1.0 / (2 * radius + 1) as f32;
    let last = h - 1;
    let band_len = w * 32;
    let bands = h.div_ceil(32);
    dst.resize(band_len * bands, T::zero());
    rows::each(dst, band_len, |band, out| {
        let y0 = band * 32;
        let mut acc = vec![T::zero(); w];
        for i in 0..=2 * radius {
            let yy = (y0 + i).saturating_sub(radius).min(last);
            for (a, &value) in acc.iter_mut().zip(&src[yy * w..(yy + 1) * w]) {
                *a = a.madd(value, 1.0);
            }
        }
        for (k, row) in out.chunks_mut(w).enumerate() {
            let y = y0 + k;
            if y >= h {
                break;
            }
            for (value, &sum) in row.iter_mut().zip(&acc) {
                *value = T::zero().madd(sum, inv);
            }
            let add = &src[(y + radius + 1).min(last) * w..((y + radius + 1).min(last) + 1) * w];
            let sub = &src[y.saturating_sub(radius) * w..(y.saturating_sub(radius) + 1) * w];
            for ((a, &plus), &minus) in acc.iter_mut().zip(add).zip(sub) {
                *a = a.madd(plus, 1.0).madd(minus, -1.0);
            }
        }
    });
    dst.truncate(w * h);
}

pub(super) fn gaussian<T: BlurPixel>(w: usize, h: usize, values: &[T], sigma: f32) -> Vec<T> {
    if w == 0 || h == 0 || values.len() != w.saturating_mul(h) || sigma.is_nan() || sigma <= 0.3 {
        return values.to_vec();
    }
    let cap = (w.max(h) as f32 * 2.0).max(1.0);
    let radii = box_radii(sigma.min(cap));
    let mut a = values.to_vec();
    rows::each(&mut a, w, |_, row| {
        let mut tmp = Vec::with_capacity(row.len());
        for radius in radii {
            box_row(row, &mut tmp, radius);
        }
    });
    let mut b = vec![T::zero(); values.len()];
    for radius in radii {
        if radius > 0 {
            box_vertical(&a, &mut b, w, h, radius);
            std::mem::swap(&mut a, &mut b);
        }
    }
    a
}

fn guide_of(w: usize, h: usize, original: &[[f32; 3]], noise: Noise) -> Vec<[f32; 3]> {
    let mut guide = gaussian(w, h, original, 0.8);
    rows::each(&mut guide, w, |y, row| {
        if y == 0 || y + 1 == h {
            return;
        }
        let up = &original[(y - 1) * w..y * w];
        let mid = &original[y * w..(y + 1) * w];
        let down = &original[(y + 1) * w..(y + 2) * w];
        for x in 1..w.saturating_sub(1) {
            let (horizontal, vh) = axis_mean(mid[x - 1], mid[x], mid[x + 1], noise);
            let (vertical, vv) = axis_mean(up[x], mid[x], down[x], noise);
            row[x] = pilot_pick(row[x], horizontal, vh, vertical, vv);
        }
    });
    guide
}

fn speck_brake(amount: f32) -> (f32, f32) {
    let t = ((amount - 0.25) / 0.75).clamp(0.0, 1.0);
    (64.0 - 39.0 * t, 0.5 + 0.5 * t)
}

fn median8(v: [f32; 8]) -> f32 {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = v;
    let cmp = |x: &mut f32, y: &mut f32| {
        let (lo, hi) = (x.min(*y), x.max(*y));
        (*x, *y) = (lo, hi);
    };
    cmp(&mut a, &mut c);
    cmp(&mut b, &mut d);
    cmp(&mut e, &mut g);
    cmp(&mut f, &mut h);
    cmp(&mut a, &mut e);
    cmp(&mut b, &mut f);
    cmp(&mut c, &mut g);
    cmp(&mut d, &mut h);
    cmp(&mut a, &mut b);
    cmp(&mut c, &mut d);
    cmp(&mut e, &mut f);
    cmp(&mut g, &mut h);
    cmp(&mut c, &mut e);
    cmp(&mut d, &mut f);
    cmp(&mut b, &mut e);
    cmp(&mut d, &mut g);
    cmp(&mut b, &mut c);
    cmp(&mut d, &mut e);
    cmp(&mut f, &mut g);
    let _ = (a, b, c, f, g, h);
    0.5 * (d + e)
}

fn speck_share(
    p: [f32; 3],
    ring: &[[f32; 3]; 8],
    rest: impl Iterator<Item = [f32; 3]>,
    noise: Noise,
    brake: (f32, f32),
) -> (f32, [f32; 3]) {
    let y = ring.iter().map(|q| q[0]).sum::<f32>() / 8.0;
    let (vu, vv) = (noise.variance(1, y), noise.variance(2, y));
    let reach = |c: usize| {
        let (lo, hi) = ring
            .iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), q| {
                (lo.min(q[c]), hi.max(q[c]))
            });
        (p[c] - lo).abs().max((p[c] - hi).abs())
    };
    let (bu, bv) = (reach(1), reach(2));
    if bu * bu / vu + bv * bv / vv <= brake.0 {
        return (0.0, [0.0; 3]);
    }
    let m = [
        0.0,
        median8(ring.map(|q| q[1])),
        median8(ring.map(|q| q[2])),
    ];
    let (du, dv) = (p[1] - m[1], p[2] - m[2]);
    let excess = du * du / vu + dv * dv / vv;
    if excess <= brake.0 {
        return (0.0, m);
    }
    let m = [median8(ring.map(|q| q[0])), m[1], m[2]];
    let dy = p[0] - m[0];
    let luminance = dy * dy / noise.variance(0, y);
    let alone = ((1.5 * excess - luminance) / excess).clamp(0.0, 1.0);
    if alone <= 0.0 {
        return (0.0, m);
    }
    let (_, second) = ring
        .iter()
        .copied()
        .chain(rest)
        .map(|q| ((q[1] - m[1]) * du / vu + (q[2] - m[2]) * dv / vv) / excess)
        .fold(
            (0.0f32, 0.0f32),
            |(a, b), s| {
                if s > a { (s, a) } else { (a, b.max(s)) }
            },
        );
    let compact = ((0.8 - second) / 0.3).clamp(0.0, 1.0);
    (
        brake.1 * smoothstep(brake.0, 2.0 * brake.0, excess) * alone * compact,
        m,
    )
}

fn despeck(img: &mut [[f32; 3]], w: usize, h: usize, noise: Noise, brake: (f32, f32)) {
    if brake.1 <= 0.0 || w < 5 || h < 5 {
        return;
    }
    let source = img.to_vec();
    rows::each(img, w, |y, row| {
        if y < 2 || y + 2 >= h {
            return;
        }
        let r0 = &source[(y - 2) * w..(y - 1) * w];
        let r1 = &source[(y - 1) * w..y * w];
        let r2 = &source[y * w..(y + 1) * w];
        let r3 = &source[(y + 1) * w..(y + 2) * w];
        let r4 = &source[(y + 2) * w..(y + 3) * w];
        for x in 2..w - 2 {
            let ring = [
                r0[x - 2],
                r0[x],
                r0[x + 2],
                r2[x - 2],
                r2[x + 2],
                r4[x - 2],
                r4[x],
                r4[x + 2],
            ];
            let rest = [
                r0[x - 1],
                r0[x + 1],
                r1[x - 2],
                r1[x + 2],
                r3[x - 2],
                r3[x + 2],
                r4[x - 1],
                r4[x + 1],
            ];
            let (k, m) = speck_share(source[y * w + x], &ring, rest.into_iter(), noise, brake);
            if k > 0.0 {
                row[x][1] += k * (m[1] - row[x][1]);
                row[x][2] += k * (m[2] - row[x][2]);
            }
        }
    });
}

fn luminance(rgb: [f32; 3]) -> f32 {
    0.2627 * rgb[0] + 0.6780 * rgb[1] + 0.0593 * rgb[2]
}

fn log_luminance(rgb: [f32; 3]) -> f32 {
    (luminance(rgb).max(1e-7) / 0.18).log2()
}

fn guided(input: &[f32], w: usize, h: usize, sigma: f32, eps: f32) -> Vec<f32> {
    let mean = gaussian(w, h, input, sigma);
    let square: Vec<f32> = input.iter().map(|v| v * v).collect();
    let corr = gaussian(w, h, &square, sigma);
    let a: Vec<f32> = corr
        .iter()
        .zip(&mean)
        .map(|(&c, &m)| {
            let variance = (c - m * m).max(0.0);
            variance / (variance + eps)
        })
        .collect();
    let b: Vec<f32> = mean.iter().zip(&a).map(|(&m, &a)| m - a * m).collect();
    let mean_a = gaussian(w, h, &a, sigma);
    let mean_b = gaussian(w, h, &b, sigma);
    input
        .iter()
        .zip(mean_a.iter().zip(&mean_b))
        .map(|(&p, (&a, &b))| a * p + b)
        .collect()
}

/// A radius too small to do anything fades out on the way there.
fn nr_radius(sigma: f32) -> (f32, f32) {
    if sigma >= NR_MIN_SIGMA {
        return (sigma, 1.0);
    }
    // (how wide three boxes really make it)
    let made = box_radii(NR_MIN_SIGMA)
        .iter()
        .map(|r| ((2 * r + 1).pow(2) - 1) as f32 / 12.0)
        .sum::<f32>()
        .sqrt();
    (NR_MIN_SIGMA, (sigma / made).powi(2).min(1.0))
}

fn apply_luminance(
    px: &mut [[u16; 3]],
    w: usize,
    h: usize,
    full: [f32; 3],
    amount: f32,
    scale: f32,
) {
    let (sigma, much) = nr_radius((1.0 + 2.5 * amount) * scale);
    if amount <= 0.0 || much < NR_MIN_BLEND {
        return;
    }
    let detail = 0.5;
    let eps = ((0.002 + amount * amount * 0.25 * (1.0 - 0.7 * detail)) * scale * scale).max(1e-7);
    let k = amount.sqrt() * much;
    let log_y: Vec<f32> = px
        .iter()
        .map(|pixel| log_luminance(pixel.map(|v| f32::from(v) / 65535.0)))
        .collect();
    let filtered = guided(&log_y, w, h, sigma, eps);
    rows::each(px, w, |y, row| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let index = y * w + x;
            let old = *pixel;
            let delta = filtered[index] - log_y[index];
            let d = delta * k;
            let gain = d.exp2();
            if luminance(old.map(|v| f32::from(v) / 65535.0)) > 0.0 {
                for c in 0..3 {
                    if f32::from(old[c]) < full[c] * 65535.0 {
                        pixel[c] = (f32::from(old[c]) * gain).round().clamp(0.0, 65535.0) as u16;
                    }
                }
            }
        }
    });
}

fn scale_plan(sigma: f32, w: usize, h: usize) -> Vec<(usize, f32)> {
    let mut plan = Vec::new();
    let mut remaining = sigma * sigma;
    let mut delta = 1usize;
    while remaining > 0.01 && delta <= w.max(h) {
        let rate = (remaining / (4.0 * (delta as f32).powi(2))).min(0.25);
        plan.push((delta, rate));
        remaining -= 4.0 * rate * (delta as f32).powi(2);
        delta = delta.saturating_mul(2);
    }
    plan
}

fn diffuse(
    src: &[[f32; 2]],
    dst: &mut [[f32; 2]],
    links: &[[f32; 2]],
    size: (usize, usize),
    delta: usize,
    vertical: bool,
    rate: f32,
) {
    let (w, h) = size;
    rows::each(dst, w, |y, out| {
        let s = &src[y * w..(y + 1) * w];
        let l = &links[y * w..(y + 1) * w];
        if vertical {
            out.copy_from_slice(s);
            if y >= delta {
                let up = &src[(y - delta) * w..(y - delta + 1) * w];
                let lu = &links[(y - delta) * w..(y - delta + 1) * w];
                for (((o, &p), &q), lk) in out.iter_mut().zip(s).zip(up).zip(lu) {
                    o[0] += rate * lk[1] * (q[0] - p[0]);
                    o[1] += rate * lk[1] * (q[1] - p[1]);
                }
            }
            if y + delta < h {
                let down = &src[(y + delta) * w..(y + delta + 1) * w];
                for (((o, &p), &q), lk) in out.iter_mut().zip(s).zip(down).zip(l) {
                    o[0] += rate * lk[1] * (q[0] - p[0]);
                    o[1] += rate * lk[1] * (q[1] - p[1]);
                }
            }
        } else {
            for (x, o) in out.iter_mut().enumerate() {
                let p = s[x];
                *o = p;
                if x >= delta {
                    let q = s[x - delta];
                    let weight = rate * l[x - delta][0];
                    o[0] += weight * (q[0] - p[0]);
                    o[1] += weight * (q[1] - p[1]);
                }
                if x + delta < w {
                    let q = s[x + delta];
                    let weight = rate * l[x][0];
                    o[0] += weight * (q[0] - p[0]);
                    o[1] += weight * (q[1] - p[1]);
                }
            }
        }
    });
}

fn row_distances(
    guide: &[[f32; 3]],
    size: (usize, usize),
    y: usize,
    delta: usize,
    noise: Noise,
    dh: &mut Vec<f32>,
    dv: &mut Vec<f32>,
) {
    let (w, h) = size;
    dh.resize(w, 0.0);
    dv.resize(w, 0.0);
    for x in 0..w.saturating_sub(delta) {
        dh[x] = distance(guide[y * w + x], guide[y * w + x + delta], noise);
    }
    if y + delta < h {
        for x in 0..w {
            dv[x] = distance(guide[y * w + x], guide[(y + delta) * w + x], noise);
        }
    }
}

fn rgb2(y: f32, uv: [f32; 2]) -> [f32; 3] {
    let r = y + uv[0];
    let b = y + uv[1];
    [r, (y - 0.2627 * r - 0.0593 * b) / 0.6780, b]
}

/// Reduce linear RGB noise measured from the image itself. `scale`: how big the picture is against the whole photo
/// (1: it's the whole one), so that a small one shows what the whole one will look like.
/// `full` is each channel's sensor limit as a fraction of 65535.
pub fn quieter(
    w: usize,
    h: usize,
    px: &mut [[u16; 3]],
    scale: f32,
    full: [f32; 3],
    colour: f32,
    light: f32,
) {
    let Some(len) = w.checked_mul(h) else {
        return;
    };
    if w == 0 || h == 0 || len != px.len() {
        return;
    }
    let colour = if colour.is_finite() {
        colour.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let light = if light.is_finite() {
        light.clamp(0.0, 1.0)
    } else {
        0.0
    };
    if colour == 0.0 && light == 0.0 {
        return;
    }
    let full = full.map(|v| {
        if v.is_finite() {
            v.clamp(0.0, 1.0)
        } else {
            1.0
        }
    });
    let scale = if scale.is_finite() {
        scale.clamp(0.0, 1.0)
    } else {
        1.0
    };
    apply_luminance(px, w, h, full, light, scale);
    if colour == 0.0 {
        return;
    }

    let (noise, _) = measure(w, h, px);
    let mut original = rows::made(w, h, |y, row: &mut [[f32; 3]]| {
        for (x, out) in row.iter_mut().enumerate() {
            *out = yuv(px[y * w + x].map(|v| f32::from(v) / 65535.0));
        }
    });
    let brake = speck_brake(colour);
    despeck(&mut original, w, h, noise, brake);
    let guide = guide_of(w, h, &original, noise);
    let mut filtered: Vec<[f32; 2]> = original.iter().map(|p| [p[1], p[2]]).collect();
    drop(original);
    let sigma = (2.0 + 10.0 * colour) * 1.5 * 3.0 * scale.max(0.05);
    let plan = scale_plan(sigma, w, h);
    let mut scratch = vec![[0.0f32; 2]; len];
    let mut paths = vec![[0.0f32; 2]; len];
    let mut links = vec![[0.0f32; 2]; len];
    rows::each(&mut links, w, |y, row| {
        let (mut dh, mut dv) = (Vec::new(), Vec::new());
        row_distances(&guide, (w, h), y, 1, noise, &mut dh, &mut dv);
        for (x, link) in row.iter_mut().enumerate() {
            *link = [0.0; 2];
            if x + 1 < w {
                link[0] = weight(dh[x], dh[x]);
            }
            if y + 1 < h {
                link[1] = weight(dv[x], dv[x]);
            }
        }
    });
    paths.copy_from_slice(&links);

    for (k, &(delta, rate)) in plan.iter().enumerate() {
        for _ in 0..2 {
            diffuse(&filtered, &mut scratch, &links, (w, h), delta, false, rate);
            std::mem::swap(&mut filtered, &mut scratch);
            diffuse(&filtered, &mut scratch, &links, (w, h), delta, true, rate);
            std::mem::swap(&mut filtered, &mut scratch);
        }
        let Some(&(next, _)) = plan.get(k + 1) else {
            break;
        };
        rows::each(&mut scratch, w, |y, out| {
            let here = &paths[y * w..(y + 1) * w];
            let below = (y + delta < h).then(|| &paths[(y + delta) * w..(y + delta + 1) * w]);
            for (x, value) in out.iter_mut().enumerate() {
                *value = here[x];
                if x + delta < w {
                    value[0] = value[0].min(here[x + delta][0]);
                }
                if let Some(row) = below {
                    value[1] = value[1].min(row[x][1]);
                }
            }
        });
        rows::each(&mut links, w, |y, row| {
            let (mut dh, mut dv) = (Vec::new(), Vec::new());
            row_distances(&guide, (w, h), y, next, noise, &mut dh, &mut dv);
            let next_paths = &scratch[y * w..(y + 1) * w];
            for (x, link) in row.iter_mut().enumerate() {
                *link = [0.0; 2];
                if x + next < w {
                    link[0] = path_weight(dh[x], next_paths[x][0]);
                }
                if y + next < h {
                    link[1] = path_weight(dv[x], next_paths[x][1]);
                }
            }
        });
        rows::each(&mut scratch, w, |y, out| {
            let here = &paths[y * w..(y + 1) * w];
            let below = (y + delta < h).then(|| &paths[(y + delta) * w..(y + delta + 1) * w]);
            for (x, value) in out.iter_mut().enumerate() {
                *value = here[x];
                if x + delta < w {
                    value[0] = value[0].min(here[x + delta][0]);
                }
                if let Some(row) = below {
                    value[1] = value[1].min(row[x][1]);
                }
            }
        });
        std::mem::swap(&mut paths, &mut scratch);
    }
    drop(scratch);
    drop(paths);
    drop(links);

    let blend = (4.0 * colour).clamp(0.0, 1.0);
    rows::each(px, w, |y, row| {
        for (x, pixel) in row.iter_mut().enumerate() {
            let index = y * w + x;
            let old = *pixel;
            let old_rgb = old.map(|v| f32::from(v) / 65535.0);
            let output = rgb2(luminance(old_rgb), filtered[index]);
            for c in 0..3 {
                if f32::from(old[c]) < full[c] * 65535.0 {
                    pixel[c] = ((old_rgb[c] + blend * (output[c] - old_rgb[c])) * 65535.0)
                        .clamp(0.0, 65535.0)
                        .round() as u16;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn uniform(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 40) as f32 + 0.5) / (1u64 << 24) as f32
        }

        fn normal(&mut self) -> f32 {
            let (u, v) = (self.uniform(), self.uniform());
            (-2.0 * u.ln()).sqrt() * (std::f32::consts::TAU * v).cos()
        }
    }

    fn noisy_rgb(
        w: usize,
        h: usize,
        white: [f32; 3],
        shot: f32,
        read: f32,
        clean: impl Fn(usize, usize) -> [f32; 3],
    ) -> Vec<[u16; 3]> {
        let mut rng = Rng(0x2545_f491_4f6c_dd1d);
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let base = clean(x, y);
                pixels.push(std::array::from_fn(|c| {
                    let sensor = base[c] / white[c].max(1e-6);
                    let sigma = (shot * sensor.max(0.0) + read * read).sqrt() * white[c];
                    ((base[c] + sigma * rng.normal()) * 65535.0)
                        .clamp(0.0, 65535.0)
                        .round() as u16
                }));
            }
        }
        pixels
    }

    fn plane_mean_and_variance(px: &[[u16; 3]], plane: usize) -> (f64, f64) {
        let values: Vec<f64> = px
            .iter()
            .map(|p| f64::from(yuv(p.map(|v| f32::from(v) / 65535.0))[plane]))
            .collect();
        let mean = values.iter().sum::<f64>() / values.len() as f64;
        let variance = values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64;
        (mean, variance)
    }

    fn rgb_contrast(a: [u16; 3], b: [u16; 3]) -> f64 {
        a.iter()
            .zip(b)
            .map(|(&a, b)| (f64::from(a) - f64::from(b)).powi(2))
            .sum::<f64>()
            .sqrt()
    }

    fn patch_chroma_rms(px: &[[u16; 3]], w: usize) -> f64 {
        let side = 16;
        let across = w / side;
        let mut means = Vec::with_capacity(across * across);
        for py in 0..across {
            for px0 in 0..across {
                let mut sum = [0.0f64; 2];
                for y in py * side..(py + 1) * side {
                    for x in px0 * side..(px0 + 1) * side {
                        let p = px[y * w + x].map(|v| f64::from(v) / 65535.0);
                        let luminance = 0.2627 * p[0] + 0.6780 * p[1] + 0.0593 * p[2];
                        sum[0] += p[0] - luminance;
                        sum[1] += p[2] - luminance;
                    }
                }
                means.push([sum[0] / (side * side) as f64, sum[1] / (side * side) as f64]);
            }
        }
        let count = means.len() as f64;
        let mean =
            std::array::from_fn::<_, 2, _>(|c| means.iter().map(|m| m[c]).sum::<f64>() / count);
        (means
            .iter()
            .map(|m| (m[0] - mean[0]).powi(2) + (m[1] - mean[1]).powi(2))
            .sum::<f64>()
            / (2.0 * count))
            .sqrt()
    }

    #[test]
    fn noisy_flat_grey_is_three_times_quieter_in_chroma() {
        let (w, h) = (192, 128);
        let white = [2.0, 1.0, 1.5];
        let mut px = noisy_rgb(w, h, white, 0.0015, 0.003, |_, _| [0.18; 3]);
        let before = (plane_mean_and_variance(&px, 1).1 + plane_mean_and_variance(&px, 2).1).sqrt();
        quieter(w, h, &mut px, 1.0, [1.0; 3], 0.9, 0.0);
        let after = (plane_mean_and_variance(&px, 1).1 + plane_mean_and_variance(&px, 2).1).sqrt();
        assert!(after * 3.0 < before, "chroma RMS {before} -> {after}");
    }

    #[test]
    fn low_noise_colour_edges_and_a_one_pixel_line_keep_their_contrast() {
        let (w, h) = (128, 96);
        let white = [1.8, 1.0, 1.4];
        let mut px = noisy_rgb(w, h, white, 1e-8, 1e-5, |x, _| {
            if x == 62 {
                [0.42, 0.035, 0.12]
            } else if x < 64 {
                [0.22, 0.11, 0.08]
            } else {
                [0.07, 0.23, 0.055]
            }
        });
        let edge_before = rgb_contrast(px[60 * w + 61], px[60 * w + 66]);
        let line_before = rgb_contrast(px[60 * w + 62], px[60 * w + 61]);
        quieter(w, h, &mut px, 1.0, [1.0; 3], 0.7, 0.2);
        let edge_after = rgb_contrast(px[60 * w + 61], px[60 * w + 66]);
        let line_after = rgb_contrast(px[60 * w + 62], px[60 * w + 61]);
        assert!(
            edge_after >= 0.9 * edge_before,
            "edge contrast {edge_before} -> {edge_after}"
        );
        assert!(
            line_after >= 0.9 * line_before,
            "line contrast {line_before} -> {line_after}"
        );
    }

    #[test]
    fn clean_fine_texture_is_hardly_changed() {
        let (w, h) = (128, 96);
        let mut px: Vec<[u16; 3]> = (0..h)
            .flat_map(|y| {
                (0..w).map(move |x| {
                    let xf = x as f32;
                    let yf = y as f32;
                    let l = 0.18
                        + 0.012 * (xf * 0.31).sin() * (yf * 0.27).cos()
                        + 0.006 * ((xf + yf) * 0.73).sin();
                    [l, l * 0.72, l * 0.48].map(|v| (v * 65535.0).round() as u16)
                })
            })
            .collect();
        let before = px.clone();
        quieter(w, h, &mut px, 1.0, [1.0; 3], 0.7, 0.2);
        let change = before
            .iter()
            .zip(&px)
            .map(|(a, b)| {
                a.iter()
                    .zip(b)
                    .map(|(&a, &b)| (f64::from(a) - f64::from(b)).abs())
                    .sum::<f64>()
            })
            .sum::<f64>()
            / before.iter().flatten().map(|v| f64::from(*v)).sum::<f64>();
        assert!(
            change < 0.01001,
            "relative mean change {change}; the original measures 0.0100031"
        );
    }

    #[test]
    fn patch_correlated_colour_noise_is_at_least_twice_weaker() {
        let (w, h) = (256, 256);
        let mut rng = Rng(0xa11c_e55e_0123_4567);
        let patches: Vec<[f32; 2]> = (0..(w / 16) * (h / 16))
            .map(|_| [rng.normal() * 0.002, rng.normal() * 0.002])
            .collect();
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let [u, v] = patches[(y / 16) * (w / 16) + x / 16];
                let luma = 0.18;
                let rgb = [
                    luma + u,
                    (luma - 0.2627 * (luma + u) - 0.0593 * (luma + v)) / 0.6780,
                    luma + v,
                ];
                px.push(rgb.map(|v| (v * 65535.0).round() as u16));
            }
        }
        let before = patch_chroma_rms(&px, w);
        quieter(w, h, &mut px, 1.0, [1.0; 3], 1.0, 0.0);
        let after = patch_chroma_rms(&px, w);
        assert!(
            after * 2.0 <= before,
            "patch chroma RMS {before} -> {after}"
        );
    }

    #[test]
    fn zero_strength_is_bit_exact_and_small_random_sizes_are_safe() {
        let (w, h) = (11, 7);
        let mut unchanged = vec![[0, 1, 65535]; w * h];
        let original = unchanged.clone();
        quieter(w, h, &mut unchanged, 1.0, [1.0; 3], 0.0, 0.0);
        assert_eq!(unchanged, original);

        let mut rng = Rng(0x1234_5678_9abc_def1);
        for h in 0..=9 {
            for w in 0..=9 {
                let mut image: Vec<[u16; 3]> = (0..w * h)
                    .map(|_| std::array::from_fn(|_| (rng.uniform() * 65535.0) as u16))
                    .collect();
                quieter(w, h, &mut image, 1.0, [0.9, 1.0, 0.8], 0.7, 0.3);
                assert_eq!(image.len(), w * h);
            }
        }
    }

    #[test]
    fn full_values_are_not_darkened() {
        let mut px = vec![[65535, 30000, 25000]; 64 * 32];
        let old = px.clone();
        quieter(64, 32, &mut px, 1.0, [1.0; 3], 0.8, 0.8);
        assert!(px.iter().zip(old).all(|(p, o)| p[0] == o[0]));
    }

    #[test]
    fn a_crop_matches_the_same_place_in_the_whole_image() {
        let (w, h) = (180, 120);
        let white = [1.8, 1.0, 1.4];
        let mut full = noisy_rgb(w, h, white, 0.0008, 0.001, |x, y| {
            let v = 0.07 + 0.0004 * x as f32 + 0.0002 * y as f32;
            [v, v, v]
        });
        let (x0, y0, cw, ch) = (38, 24, 96, 72);
        let mut crop: Vec<[u16; 3]> = (0..ch)
            .flat_map(|y| {
                full[(y + y0) * w + x0..(y + y0) * w + x0 + cw]
                    .iter()
                    .copied()
            })
            .collect();
        quieter(w, h, &mut full, 1.0, [1.0; 3], 0.7, 0.2);
        quieter(cw, ch, &mut crop, 1.0, [1.0; 3], 0.7, 0.2);
        let max_diff = (4..ch - 4)
            .flat_map(|y| (4..cw - 4).map(move |x| (y, x)))
            .map(|(y, x)| {
                full[(y + y0) * w + x + x0]
                    .iter()
                    .zip(crop[y * cw + x])
                    .map(|(&a, b)| a.abs_diff(b))
                    .max()
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        assert!(
            max_diff <= 131,
            "crop differs by {max_diff} ({}%)",
            max_diff as f32 * 100.0 / 65535.0
        );
    }

    #[test]
    fn dark_noisy_grey_does_not_shift_toward_a_colour() {
        let (w, h) = (192, 128);
        let white = [2.0, 1.0, 1.5];
        let mut px = noisy_rgb(w, h, white, 0.00005, 0.0004, |_, _| [0.012; 3]);
        quieter(w, h, &mut px, 1.0, [1.0; 3], 0.7, 0.3);
        let means: [f64; 3] = std::array::from_fn(|c| {
            px.iter().map(|p| f64::from(p[c]) / 65535.0).sum::<f64>() / px.len() as f64
        });
        assert!(
            means
                .iter()
                .all(|mean| (*mean - 0.012).abs() < 0.012 * 0.005),
            "dark patch means {means:?}"
        );
    }

    #[test]
    fn measured_returns_finite_nonnegative_noise_parameters() {
        let white = [2.0, 1.0, 1.5];
        let px = noisy_rgb(96, 64, white, 0.001, 0.002, |_, _| [0.1; 3]);
        let m = measured(96, 64, &px);
        assert!(m.samples > 0);
        assert!(
            m.shot_variance
                .iter()
                .chain(&m.read_variance)
                .all(|v| v.is_finite() && *v >= 0.0)
        );
        assert!(
            m.brightest_sample
                .iter()
                .all(|v| v.is_finite() && *v >= 0.0)
        );
    }
}
