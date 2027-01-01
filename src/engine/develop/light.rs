// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Light and colour from the sensor: what was too bright for one of its colours is worked out from
//! the others, the white is chosen, and the whole starts out as bright as the camera's own picture.

use super::rows;
use super::sensor::Straight;

pub(super) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// 0 up to `a`, 1 from `b` on, and smoothly between.
fn step(a: f32, b: f32, v: f32) -> f32 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(super) fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn encode(l: f32) -> f32 {
    if l <= 0.003_130_8 {
        l * 12.92
    } else {
        1.055 * l.powf(1.0 / 2.4) - 0.055
    }
}

fn decode(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// What a colour most likely is, by the two others: where it's grey, as much as they are.
fn by_the_others(p: [f32; 3], c: usize) -> f32 {
    let root = (p[(c + 1) % 3].cbrt() + p[(c + 2) % 3].cbrt()) / 2.0;
    root * root * root
}

/// Where one or two colours were too bright for the sensor, they're worked out from what's left: a
/// cloud has its shape in those, and isn't pink. Where all three were, it's white.
///
/// (The idea is darktable's "inpaint opposed": how a colour differs from the other two around the
/// place is how it differs in it.)
pub fn bring_back(s: &mut Straight) {
    const BLOCK: usize = 16;
    let full = s.full;
    let light = |p: &[u16; 3]| p.map(|v| f32::from(v) / 65535.0);
    let is_full = |p: &[f32; 3], c: usize| p[c] >= full[c] * 0.97;
    let (w, h) = (s.w, s.h);
    let (bw, bh) = (w.div_ceil(BLOCK), h.div_ceil(BLOCK));
    // which blocks have a colour that's full
    let blocks: Vec<u8> = rows::made(bw, bh, |by, row: &mut [u8]| {
        for y in by * BLOCK..((by + 1) * BLOCK).min(h) {
            for (x, p) in s.px[y * w..][..w].iter().enumerate() {
                let p = light(p);
                for c in 0..3 {
                    row[x / BLOCK] |= u8::from(is_full(&p, c)) << c;
                }
            }
        }
    });
    if blocks.iter().all(|b| *b == 0) {
        return;
    }
    // how each colour differs from the others around those, where it isn't full
    let sums = std::sync::Mutex::new([[0.0f64; 2]; 3]);
    let mut dummy = vec![0u8; bh];
    rows::each(&mut dummy, 1, |by, _| {
        let mut sum = [[0.0f64; 2]; 3];
        for bx in 0..bw {
            let mut near = 0;
            for ny in by.saturating_sub(1)..(by + 2).min(bh) {
                for nx in bx.saturating_sub(1)..(bx + 2).min(bw) {
                    near |= blocks[ny * bw + nx];
                }
            }
            if near == 0 {
                continue;
            }
            for y in by * BLOCK..((by + 1) * BLOCK).min(h) {
                for p in &s.px[y * w..][bx * BLOCK..((bx + 1) * BLOCK).min(w)] {
                    let p = light(p);
                    if (0..3).any(|c| is_full(&p, c)) {
                        continue;
                    }
                    for c in (0..3).filter(|c| near & 1 << c != 0) {
                        if p[c] > full[c] * 0.4 {
                            sum[c][0] += f64::from(p[c] - by_the_others(p, c));
                            sum[c][1] += 1.0;
                        }
                    }
                }
            }
        }
        let mut all = sums.lock().unwrap_or_else(|e| e.into_inner());
        for (a, s) in all.iter_mut().zip(sum) {
            a[0] += s[0];
            a[1] += s[1];
        }
    });
    let off = sums.into_inner().unwrap_or_else(|e| e.into_inner());
    let off = off.map(|[sum, n]| if n > 30.0 { (sum / n) as f32 } else { 0.0 });
    rows::each(&mut s.px, w, |_, row| {
        for px in row {
            let was = light(px);
            if !(0..3).any(|c| was[c] > full[c] * 0.9) {
                continue;
            }
            let much: [f32; 3] = std::array::from_fn(|c| step(0.9, 0.97, was[c] / full[c]));
            let mut p: [f32; 3] = std::array::from_fn(|c| {
                // (of the other two, one that's full itself has nothing to say)
                let (a, b) = ((c + 1) % 3, (c + 2) % 3);
                let (wa, wb) = (1.001 - much[a], 1.001 - much[b]);
                let root = (was[a].cbrt() * wa + was[b].cbrt() * wb) / (wa + wb);
                let other = root * root * root + off[c] * wa.min(wb).min(1.0);
                lerp(was[c], other.max(was[c]), much[c])
            });
            // (all of them: nothing's left to go by)
            let least = (0..3).fold(1.0f32, |a, c| a.min(was[c] / full[c]));
            let white = step(0.92, 0.985, least);
            let top = p.iter().fold(0.0f32, |a, b| a.max(*b)).max(white * 0.999);
            p = p.map(|v| lerp(v, top, white));
            *px = p.map(|v| (v * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16);
        }
    });
}

/// How white the place is where the sensor saw nothing but white (see `bring_back`).
fn blown(p: [f32; 3]) -> f32 {
    step(0.9, 0.98, p[0].min(p[1]).min(p[2]))
}

/// How light becomes what the screen is told, looked up.
#[derive(Debug, Clone, PartialEq)]
pub struct Curve {
    /// Over the square root of the light, up to `Curve::MOST`.
    at: Vec<f32>,
    /// The light that's white.
    pub white: f32,
    /// How much stronger the colours are in the camera's picture.
    pub colour: f32,
}

impl Curve {
    const STEPS: usize = 4096;
    const MOST: f32 = 1.0;

    pub fn apply(&self, l: f32) -> f32 {
        let at = (l.clamp(0.0, Self::MOST) / Self::MOST).sqrt() * (Self::STEPS - 1) as f32;
        let i = (at as usize).min(Self::STEPS - 2);
        lerp(self.at[i], self.at[i + 1], at - i as f32)
    }

    /// The light that becomes this.
    pub fn back(&self, v: f32) -> f32 {
        let i = self
            .at
            .partition_point(|a| *a < v)
            .clamp(1, Self::STEPS - 1);
        let (a, b) = (self.at[i - 1], self.at[i]);
        let t = if b > a {
            ((v - a) / (b - a)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let at = (i as f32 - 1.0 + t) / (Self::STEPS - 1) as f32;
        at * at * Self::MOST
    }

    /// What cameras usually do with light, `l` being in parts of what becomes white: darker shadows, and
    /// a slow end near white.
    fn usual(l: f32) -> f32 {
        // (measured: the middle of what the cameras in the tests do)
        const AT: [(f32, f32); 2] = [(-10.0, 0.0), (0.0, 1.0)];
        let x = l.max(1e-6).log2();
        if x <= AT[0].0 {
            return AT[0].1 * (l / AT[0].0.exp2());
        }
        for two in AT.windows(2) {
            if x <= two[1].0 {
                return lerp(two[0].1, two[1].1, (x - two[0].0) / (two[1].0 - two[0].0));
            }
        }
        1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey wall that gets brighter to the right, far more than the sensor can tell apart.
    #[test]
    fn what_is_too_bright_for_one_colour_stays_grey_and_white_is_white() {
        let full = [1.0, 0.45, 0.7];
        let (w, h) = (256, 64);
        let light = |x: usize| x as f32 / 200.0;
        let px = (0..w * h)
            .map(|i| full.map(|f: f32| (light(i % w).min(f) * 65535.0) as u16))
            .collect();
        let mut s = Straight { w, h, px, full };
        bring_back(&mut s);
        for x in 0..w {
            let p = s.px[30 * w + x].map(|v| f32::from(v) / 65535.0);
            let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
            assert!(hi - lo < 0.18, "{x}: {p:?}");
            if x < 80 {
                assert!((hi - light(x)).abs() < 0.01 && hi - lo < 0.01, "{x}: {p:?}");
            }
            if x > 205 {
                assert!(hi - lo < 0.001 && lo > 0.99, "{x}: {p:?}");
            }
        }
    }
}
