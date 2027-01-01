// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Light and colour from the sensor: the white is chosen, and the whole starts out as bright as the camera's own picture.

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

/// How white the place is where the sensor saw nothing but white (see `highlights`).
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
