// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-FileCopyrightText: 2026 Kogical (the lens: kogical/fluctus, libs/liquidglass, Apache-2.0)
// SPDX-License-Identifier: GPL-3.0-or-later AND Apache-2.0

//! The panels' glass, as in Glaze: a thick pane whose rounded edge bends what's behind it, splits
//! its colours a little and catches the light. Drawn from Photos' own picture of what's under the
//! panel, never from the screen.

use image::{Rgba, RgbaImage};

const BEZEL: f32 = 22.0;
const BEND: f32 = 26.0;
const SPLIT: f32 = 0.16;
const RIM: f32 = 0.85;
const RIM_WIDTH: f32 = 1.6;
/// Towards the light: up and a little left.
const LIGHT: (f32, f32) = (-0.45, -0.893);

#[derive(Debug, Clone, Copy)]
pub struct Pane {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
}

/// How far outside the rounded edge (negative: inside).
fn distance(p: (f32, f32), half: (f32, f32), r: f32) -> f32 {
    let q = (p.0.abs() - half.0 + r, p.1.abs() - half.1 + r);
    q.0.max(0.0).hypot(q.1.max(0.0)) + q.0.max(q.1).min(0.0) - r
}

/// The way out, square to the nearest edge.
fn normal(p: (f32, f32), half: (f32, f32), r: f32) -> (f32, f32) {
    let g = (
        distance((p.0 + 0.5, p.1), half, r) - distance((p.0 - 0.5, p.1), half, r),
        distance((p.0, p.1 + 0.5), half, r) - distance((p.0, p.1 - 0.5), half, r),
    );
    let l = g.0.hypot(g.1);
    if l > 1e-5 {
        (g.0 / l, g.1 / l)
    } else {
        (0.0, -1.0)
    }
}

/// How strongly the rounded edge bends light, 1 at the rim to 0 where the pane is flat (Snell's
/// law through a quarter-round edge; `x`: 0 at the rim, 1 at its inner end).
fn bend(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    let a = 1.0 - x;
    let height = (1.0 - a * a).max(1e-4).sqrt();
    let slope = (a / height).min(4.5) * (1.0 - x * x * (3.0 - 2.0 * x));
    // refraction of a ray going straight in, from air (1) into glass (1.5)
    let len = (slope * slope + 1.0).sqrt();
    let (nx, nz) = (-slope / len, 1.0 / len);
    let eta = 1.0 / 1.5;
    let k = 1.0 - eta * eta * (1.0 - nz * nz);
    let c = eta * nz - k.max(0.0).sqrt();
    let (tx, tz) = (c * nx, -eta + c * nz);
    (tx.abs() / (-tz).max(1e-4) * (0.7 + height) / 0.72).min(1.0)
}

/// The scene at a point of the window, smoothly between its pixels.
fn sample(scene: &RgbaImage, scale: f32, x: f32, y: f32) -> [f32; 4] {
    let fx = (x / scale - 0.5).clamp(0.0, scene.width() as f32 - 1.0);
    let fy = (y / scale - 0.5).clamp(0.0, scene.height() as f32 - 1.0);
    let (x0, y0) = (fx as u32, fy as u32);
    let (x1, y1) = (
        (x0 + 1).min(scene.width() - 1),
        (y0 + 1).min(scene.height() - 1),
    );
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let p = |x, y| scene.get_pixel(x, y).0;
    let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
    std::array::from_fn(|i| {
        let top = f32::from(a[i]) * (1.0 - tx) + f32::from(b[i]) * tx;
        let low = f32::from(c[i]) * (1.0 - tx) + f32::from(d[i]) * tx;
        top * (1.0 - ty) + low * ty
    })
}

/// One panel's glass. The scene is `scale` times smaller than the window. `scene` and the result have their colours multiplied by their alpha.
/// `edge` false: plain frosted glass, without the bent and shining edge.
pub fn pane(scene: &RgbaImage, scale: f32, p: Pane, edge: bool) -> Option<RgbaImage> {
    let (w, h) = (p.w.round(), p.h.round());
    if !(1.0..=8192.0).contains(&w) || !(1.0..=8192.0).contains(&h) || scene.is_empty() {
        return None;
    }
    let half = (w / 2.0, h / 2.0);
    let r = p.radius.clamp(0.0, half.0.min(half.1));
    let bezel = BEZEL.min(half.0.min(half.1) * 0.48).max(1.0);
    let strength = BEND * bezel / BEZEL;
    Some(RgbaImage::from_fn(w as u32, h as u32, |ix, iy| {
        let at = (ix as f32 + 0.5, iy as f32 + 0.5);
        let c = (at.0 - half.0, at.1 - half.1);
        let depth = -distance(c, half, r);
        let (x, y) = (p.x + at.0, p.y + at.1);
        // (the flat middle: straight through)
        if !edge || depth > bezel.max(RIM_WIDTH * 5.0) {
            return Rgba(sample(scene, scale, x, y).map(|v| v as u8));
        }
        let n = normal(c, half, r);
        let b = bend(depth / bezel) * strength;
        let through = |k: f32| sample(scene, scale, x - n.0 * b * k, y - n.1 * b * k);
        // (blue bends a little more than red)
        let mut px = through(1.0);
        px[0] = through(1.0 - SPLIT)[0];
        px[2] = through(1.0 + SPLIT)[2];
        // the light on the rim: from the lit side, and what comes out on the other
        let lit = n.0 * LIGHT.0 + n.1 * LIGHT.1;
        let side = lit.max(0.0).powf(1.85).max((-lit).max(0.0).powf(2.05));
        let d = (depth - 1.05) / RIM_WIDTH;
        let halo = (1.0 - depth / (RIM_WIDTH * 5.0)).max(0.0).powf(2.4) * 0.12;
        let light = (RIM * (side * 0.89 + 0.11) * ((-0.5 * d * d).exp() + halo)).clamp(0.0, 1.0);
        for v in &mut px {
            *v += (255.0 - *v) * light * 0.6;
        }
        let a = px[3];
        for v in &mut px[..3] {
            *v = v.min(a);
        }
        Rgba(px.map(|v| v as u8))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bends_at_the_rim_and_not_in_the_middle() {
        assert!(bend(0.0) > 0.7 && bend(0.5) < bend(0.1) && bend(1.0) < 1e-3);
        // left half red, right half blue; a pane with its left edge just right of the line
        let scene = RgbaImage::from_fn(200, 100, |x, _| {
            Rgba(if x < 100 {
                [200, 0, 0, 255]
            } else {
                [0, 0, 200, 255]
            })
        });
        let at = Pane {
            x: 300.0,
            y: 100.0,
            w: 300.0,
            h: 120.0,
            radius: 18.0,
        };
        let plain = pane(&scene, 4.0, at, false).unwrap();
        assert_eq!(plain.get_pixel(150, 1), plain.get_pixel(150, 40), "no edge");
        let g = pane(&scene, 4.0, at, true).unwrap();
        assert_eq!(g.dimensions(), (300, 120));
        assert_eq!(g.get_pixel(60, 60).0, [200, 0, 0, 255], "flat: as it is");
        assert_eq!(g.get_pixel(200, 60).0, [0, 0, 200, 255]);
        let (rim, inside) = (g.get_pixel(150, 1).0, g.get_pixel(150, 40).0);
        assert!(rim[1] > inside[1] + 40, "the rim catches the light");
    }

    #[test]
    fn colours_stay_within_their_alpha_and_odd_sizes_are_fine() {
        let clear = RgbaImage::new(10, 10);
        let at = |w, h| Pane {
            x: -50.0,
            y: 900.0,
            w,
            h,
            radius: 40.0,
        };
        for (w, h) in [(1.0, 1.0), (3.0, 200.0), (60.0, 30.0)] {
            let g = pane(&clear, 4.0, at(w, h), true).unwrap();
            assert!(g.pixels().all(|p| p.0[..3].iter().all(|c| *c <= p.0[3])));
        }
        assert!(pane(&clear, 4.0, at(0.0, 10.0), true).is_none());
        assert!(pane(&clear, 4.0, at(f32::NAN, 10.0), true).is_none());
        assert!(pane(&RgbaImage::new(0, 0), 4.0, at(5.0, 5.0), true).is_none());
    }
}
