// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the craft-libs contributors
// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the LightCraft contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! White balance in the sensor's three colours.
//!
//! From LightCraft (github.com/storytold/lightcraft at 28396e3,
//! `crates/color/src/cct.rs`, `crates/pipeline/src/local.rs`, and
//! `crates/pipeline/src/auto.rs`) and craft-libs (github.com/storytold/craft-libs
//! at 0fa6614, `crates/color-transform/src/cct.rs`,
//! `crates/color-transform/src/space.rs`, `crates/develop/src/local.rs`,
//! `crates/develop/src/auto.rs`, `crates/develop/src/raster/resample.rs`, and
//! `crates/develop-model/src/settings.rs`). MIT or Apache-2.0 source is used under
//! MIT; see the source repositories' license files. The newer LightCraft path
//! uses checked Bradford adaptation and bounds extreme tint before adapting.
//! Adaptation is moved into camera coordinates by conjugating it with the
//! camera-to-sRGB matrix; sensor pixels stay 16-bit and clipped whites fade back
//! to their original colour. The source inverse's mired scan and golden-section
//! search are retained, then refined to invert its tint-normal offset accurately;
//! the unrefined nearest-locus result misses the requested 1 K / 0.1 round trip
//! at large tint. This API has no historical process selector, so it always
//! uses the current checked, smooth-tint path.
//!
//! Current LightCraft render path: `crates/pipeline/src/lib.rs:1427` calls
//! `local::white_balance`; `local.rs:147-151` calls `wb_gain`, and
//! `local.rs:186-200` selects `wb_matrix_for_with_smooth_tint` from V26.

use std::sync::OnceLock;

use super::rows;

const D65: Xy = Xy {
    x: 0.3127,
    y: 0.3290,
};
const MIN_TEMP: f64 = 1000.0;
const MAX_TEMP: f64 = 100_000.0;
const KIM_MIN: f64 = 1667.0;
const KIM_MAX: f64 = 25_000.0;
const TINT_SCALE: f64 = 3000.0;
const WHITE_LUMA: [f64; 3] = [0.2126, 0.7152, 0.0722];
const BRADFORD: Mat3 = Mat3([
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
]);
const SRGB_TO_XYZ: Mat3 = rgb_to_xyz([[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]], [D65.x, D65.y]);
const REC2020_TO_XYZ: Mat3 = rgb_to_xyz(
    [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]],
    [D65.x, D65.y],
);

/// A source white in kelvin and tint. Positive tint is a green source, corrected with magenta.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct White {
    pub temp: f32,
    pub tint: f32,
}

/// Daylight, from the CIE D55 white and the LightCraft preset.
pub const DAYLIGHT: White = White {
    temp: 5500.0,
    tint: 10.0,
};
/// Cloudy, from the CIE D65 white and the LightCraft preset.
pub const CLOUDY: White = White {
    temp: 6500.0,
    tint: 10.0,
};
/// Shade, from the CIE D75 white and the LightCraft preset.
pub const SHADE: White = White {
    temp: 7500.0,
    tint: 10.0,
};
/// Tungsten, from CIE Illuminant A.
pub const LAMP: White = White {
    temp: 2850.0,
    tint: 0.0,
};
/// Cool fluorescent, from the LightCraft F2-derived camera preset.
pub const TUBE: White = White {
    temp: 3800.0,
    tint: 21.0,
};

#[derive(Clone, Copy)]
struct Xy {
    x: f64,
    y: f64,
}

#[derive(Clone, Copy)]
struct Mat3([[f64; 3]; 3]);

impl Mat3 {
    const IDENTITY: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    fn mul(self, other: Self) -> Self {
        let mut out = [[0.0; 3]; 3];
        for (i, row) in out.iter_mut().enumerate() {
            for (j, value) in row.iter_mut().enumerate() {
                *value = (0..3).map(|k| self.0[i][k] * other.0[k][j]).sum();
            }
        }
        Self(out)
    }

    fn apply(self, v: [f64; 3]) -> [f64; 3] {
        let m = self.0;
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    }

    fn inverse(self) -> Option<Self> {
        let m = self.0;
        let d = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
            - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
        if !d.is_finite() || d.abs() < 1e-300 {
            return None;
        }
        let i = 1.0 / d;
        let out = Self([
            [
                (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * i,
                (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * i,
                (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * i,
            ],
            [
                (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * i,
                (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * i,
                (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * i,
            ],
            [
                (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * i,
                (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * i,
                (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * i,
            ],
        ]);
        out.finite().then_some(out)
    }

    fn finite(self) -> bool {
        self.0.iter().flatten().all(|v| v.is_finite())
    }
}

const fn rgb_to_xyz(primaries: [[f64; 2]; 3], white: [f64; 2]) -> Mat3 {
    let p = [
        [
            primaries[0][0] / primaries[0][1],
            1.0,
            (1.0 - primaries[0][0] - primaries[0][1]) / primaries[0][1],
        ],
        [
            primaries[1][0] / primaries[1][1],
            1.0,
            (1.0 - primaries[1][0] - primaries[1][1]) / primaries[1][1],
        ],
        [
            primaries[2][0] / primaries[2][1],
            1.0,
            (1.0 - primaries[2][0] - primaries[2][1]) / primaries[2][1],
        ],
    ];
    let m = Mat3([
        [p[0][0], p[1][0], p[2][0]],
        [1.0, 1.0, 1.0],
        [p[0][2], p[1][2], p[2][2]],
    ]);
    let inv = const_inverse(m);
    let w = [
        white[0] / white[1],
        1.0,
        (1.0 - white[0] - white[1]) / white[1],
    ];
    let s = [
        inv.0[0][0] * w[0] + inv.0[0][1] * w[1] + inv.0[0][2] * w[2],
        inv.0[1][0] * w[0] + inv.0[1][1] * w[1] + inv.0[1][2] * w[2],
        inv.0[2][0] * w[0] + inv.0[2][1] * w[1] + inv.0[2][2] * w[2],
    ];
    Mat3([
        [m.0[0][0] * s[0], m.0[0][1] * s[1], m.0[0][2] * s[2]],
        [m.0[1][0] * s[0], m.0[1][1] * s[1], m.0[1][2] * s[2]],
        [m.0[2][0] * s[0], m.0[2][1] * s[1], m.0[2][2] * s[2]],
    ])
}

const fn const_inverse(m: Mat3) -> Mat3 {
    let a = m.0;
    let d = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    let i = 1.0 / d;
    Mat3([
        [
            (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * i,
            (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * i,
            (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * i,
        ],
        [
            (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * i,
            (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * i,
            (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * i,
        ],
        [
            (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * i,
            (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * i,
            (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * i,
        ],
    ])
}

fn xy_to_xyz(xy: Xy) -> Option<[f64; 3]> {
    if !(xy.x.is_finite() && xy.y.is_finite() && xy.y > 1e-15) {
        return None;
    }
    let xyz = [xy.x / xy.y, 1.0, (1.0 - xy.x - xy.y) / xy.y];
    xyz.iter().all(|v| v.is_finite()).then_some(xyz)
}

fn xyz_to_xy(xyz: [f64; 3]) -> Option<Xy> {
    let sum = xyz.iter().sum::<f64>();
    if !sum.is_finite() || sum.abs() < 1e-15 || !xyz.iter().all(|v| v.is_finite()) {
        return None;
    }
    let xy = Xy {
        x: xyz[0] / sum,
        y: xyz[1] / sum,
    };
    (xy.x.is_finite() && xy.y.is_finite() && xy.y > 1e-15).then_some(xy)
}

fn xy_to_uv(xy: Xy) -> (f64, f64) {
    let d = -2.0 * xy.x + 12.0 * xy.y + 3.0;
    (4.0 * xy.x / d, 6.0 * xy.y / d)
}

fn uv_to_xy(u: f64, v: f64) -> Option<Xy> {
    let d = 2.0 * u - 8.0 * v + 4.0;
    if !d.is_finite() || d.abs() < 1e-15 {
        return None;
    }
    let xy = Xy {
        x: 3.0 * u / d,
        y: 2.0 * v / d,
    };
    (xy.x.is_finite() && xy.y.is_finite() && xy.y > 1e-15).then_some(xy)
}

fn kim_xy(t: f64) -> Xy {
    let t = t.clamp(KIM_MIN, KIM_MAX);
    let (t2, t3) = (t * t, t * t * t);
    let x = if t <= 4000.0 {
        -0.2661239e9 / t3 - 0.2343589e6 / t2 + 0.8776956e3 / t + 0.179910
    } else {
        -3.0258469e9 / t3 + 2.1070379e6 / t2 + 0.2226347e3 / t + 0.240390
    };
    let (x2, x3) = (x * x, x * x * x);
    let y = if t <= 2222.0 {
        -1.1063814 * x3 - 1.34811020 * x2 + 2.18555832 * x - 0.20219683
    } else if t <= 4000.0 {
        -0.9549476 * x3 - 1.37418593 * x2 + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x3 - 5.87338670 * x2 + 3.75112997 * x - 0.37001483
    };
    Xy { x, y }
}

fn locus_uv(t: f64) -> (f64, f64) {
    if (KIM_MIN..=KIM_MAX).contains(&t) {
        return xy_to_uv(kim_xy(t));
    }
    let (a, b) = if t < KIM_MIN {
        (KIM_MIN, KIM_MIN + 50.0)
    } else {
        (KIM_MAX - 500.0, KIM_MAX)
    };
    let (ua, va) = xy_to_uv(kim_xy(a));
    let (ub, vb) = xy_to_uv(kim_xy(b));
    let (ma, mb, m) = (1e6 / a, 1e6 / b, 1e6 / t);
    let s = (m - ma) / (mb - ma);
    (ua + (ub - ua) * s, va + (vb - va) * s)
}

fn locus_normal(t: f64) -> (f64, f64) {
    let m = 1e6 / t;
    let (u0, v0) = locus_uv(1e6 / (m + 1.0));
    let (u1, v1) = locus_uv(1e6 / (m - 1.0).max(1.0));
    let (du, dv) = (u1 - u0, v1 - v0);
    let l = du.hypot(dv).max(1e-12);
    let (nx, ny) = (-dv / l, du / l);
    if ny < 0.0 { (-nx, -ny) } else { (nx, ny) }
}

fn clean_white(white: White) -> White {
    White {
        temp: if white.temp.is_nan() {
            6500.0
        } else {
            white.temp.clamp(MIN_TEMP as f32, MAX_TEMP as f32)
        },
        tint: if white.tint.is_finite() {
            white.tint.clamp(-150.0, 150.0)
        } else {
            0.0
        },
    }
}

fn white_xy(white: White) -> Xy {
    let white = clean_white(white);
    let (u, v) = locus_uv(f64::from(white.temp));
    let (nu, nv) = locus_normal(f64::from(white.temp));
    uv_to_xy(
        u + nu * f64::from(white.tint) / TINT_SCALE,
        v + nv * f64::from(white.tint) / TINT_SCALE,
    )
    .unwrap_or(D65)
}

fn xy_white(xy: Xy) -> White {
    let (u, v) = xy_to_uv(xy);
    if !(u.is_finite() && v.is_finite()) {
        return White {
            temp: 6500.0,
            tint: 0.0,
        };
    }
    const LO: f64 = 10.0;
    const HI: f64 = 1000.0;
    const STEP: f64 = 5.0;
    const POINTS: usize = ((HI - LO) / STEP) as usize + 1;
    static LOCUS: OnceLock<[(f64, f64); POINTS]> = OnceLock::new();
    let grid =
        LOCUS.get_or_init(|| std::array::from_fn(|i| locus_uv(1e6 / (LO + i as f64 * STEP))));
    let dist = |(lu, lv): (f64, f64)| (u - lu).powi(2) + (v - lv).powi(2);
    let mut best = 0;
    let mut best_d = f64::MAX;
    for (i, &point) in grid.iter().enumerate() {
        let d = dist(point);
        if d < best_d {
            best_d = d;
            best = i;
        }
    }
    let best = LO + best as f64 * STEP;
    let (mut a, mut b) = ((best - STEP).max(LO), (best + STEP).min(HI));
    let golden = 0.618_033_988_75;
    for _ in 0..60 {
        let c = b - golden * (b - a);
        let d = a + golden * (b - a);
        if dist(locus_uv(1e6 / c)) < dist(locus_uv(1e6 / d)) {
            b = d;
        } else {
            a = c;
        }
    }
    let mut mired = (a + b) / 2.0;
    let perpendicular = |m: f64| {
        let t = 1e6 / m;
        let (lu, lv) = locus_uv(t);
        let (nu, nv) = locus_normal(t);
        (u - lu) * nv - (v - lv) * nu
    };
    for _ in 0..12 {
        let f = perpendicular(mired);
        let eps = 0.01;
        let slope = (perpendicular((mired + eps).min(HI)) - perpendicular((mired - eps).max(LO)))
            / ((mired + eps).min(HI) - (mired - eps).max(LO));
        if !slope.is_finite() || slope.abs() < 1e-12 {
            break;
        }
        let next = (mired - f / slope).clamp(LO, HI);
        if (next - mired).abs() < 1e-10 {
            mired = next;
            break;
        }
        mired = next;
    }
    let temp = 1e6 / mired;
    let (lu, lv) = locus_uv(temp);
    let (nu, nv) = locus_normal(temp);
    White {
        temp: temp as f32,
        tint: (((u - lu) * nu + (v - lv) * nv) * TINT_SCALE) as f32,
    }
}

fn checked_bradford(src: Xy, dst: Xy) -> Mat3 {
    if src.x == dst.x && src.y == dst.y {
        return Mat3::IDENTITY;
    }
    let (Some(src), Some(dst), Some(inv)) = (xy_to_xyz(src), xy_to_xyz(dst), BRADFORD.inverse())
    else {
        return Mat3::IDENTITY;
    };
    let (s, d) = (BRADFORD.apply(src), BRADFORD.apply(dst));
    if s.iter()
        .chain(d.iter())
        .any(|v| !v.is_finite() || *v <= 0.0)
    {
        return Mat3::IDENTITY;
    }
    let adapt = inv
        .mul(Mat3([
            [d[0] / s[0], 0.0, 0.0],
            [0.0, d[1] / s[1], 0.0],
            [0.0, 0.0, d[2] / s[2]],
        ]))
        .mul(BRADFORD);
    if adapt.finite() {
        adapt
    } else {
        Mat3::IDENTITY
    }
}

fn checked_wb(space_to_xyz: Mat3, white: Xy) -> Mat3 {
    let (Some(space_from_xyz), Some(white_xyz), Some(destination_xyz)) =
        (space_to_xyz.inverse(), xy_to_xyz(white), xy_to_xyz(D65))
    else {
        return Mat3::IDENTITY;
    };
    let adapt = checked_bradford(white, D65);
    if !white_xyz.iter().all(|v| v.is_finite()) || !destination_xyz.iter().all(|v| v.is_finite()) {
        return Mat3::IDENTITY;
    }
    space_from_xyz.mul(adapt).mul(space_to_xyz)
}

fn smooth_white(white: Xy, temperature: f64) -> Xy {
    let locus = white_xy(White {
        temp: temperature as f32,
        tint: 0.0,
    });
    let (Some(xyz), Some(anchor), Some(reference)) =
        (xy_to_xyz(white), xy_to_xyz(locus), xy_to_xyz(D65))
    else {
        return D65;
    };
    let (requested, base, reference) = (
        BRADFORD.apply(xyz),
        BRADFORD.apply(anchor),
        BRADFORD.apply(reference),
    );
    if base.iter().any(|v| !v.is_finite() || *v <= 0.0) || requested.iter().any(|v| !v.is_finite())
    {
        return D65;
    }
    let mut share: f64 = 1.0;
    for i in 0..3 {
        let floor = (reference[i] * 0.05).min(base[i]);
        if requested[i] < floor {
            share = share.min((base[i] - floor) / (base[i] - requested[i]));
        }
    }
    if share == 1.0 {
        white
    } else {
        xyz_to_xy(std::array::from_fn(|i| {
            anchor[i] + share * (xyz[i] - anchor[i])
        }))
        .unwrap_or(D65)
    }
}

fn adaptation(white: White) -> Mat3 {
    let white = clean_white(white);
    let xy = smooth_white(white_xy(white), f64::from(white.temp));
    checked_wb(SRGB_TO_XYZ, xy)
}

fn matrix_f64(matrix: [[f32; 3]; 3]) -> Mat3 {
    Mat3(matrix.map(|row| row.map(f64::from)))
}

fn identity() -> [[f32; 3]; 3] {
    [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]
}

/// What's white in the photo's own light. `matrix`: from the camera's colours, made white, to sRGB's; `white`: what the camera
/// multiplied each colour by, in parts of what it would be in daylight.
pub fn as_shot(matrix: [[f32; 3]; 3], white: [f32; 3]) -> White {
    if !matrix.iter().flatten().all(|v| v.is_finite())
        || white.iter().any(|v| !v.is_finite() || *v <= 0.0)
    {
        return White {
            temp: 6500.0,
            tint: 0.0,
        };
    }
    let camera = matrix_f64(matrix);
    if camera.inverse().is_none() {
        return White {
            temp: 6500.0,
            tint: 0.0,
        };
    }
    let raw_white = [
        1.0 / f64::from(white[0]),
        1.0 / f64::from(white[1]),
        1.0 / f64::from(white[2]),
    ];
    xyz_to_xy(SRGB_TO_XYZ.apply(camera.apply(raw_white)))
        .map(xy_white)
        .unwrap_or(White {
            temp: 6500.0,
            tint: 0.0,
        })
}

/// Make the requested adaptation in camera colours, before applying the camera matrix.
pub fn matrix_for(matrix: [[f32; 3]; 3], as_shot: White, wanted: White) -> [[f32; 3]; 3] {
    let shot = clean_white(as_shot);
    let target = clean_white(wanted);
    if shot == target {
        return identity();
    }
    if !matrix.iter().flatten().all(|v| v.is_finite()) {
        return identity();
    }
    let camera = matrix_f64(matrix);
    let Some(camera_inverse) = camera.inverse() else {
        return identity();
    };
    let Some(shot_inverse) = adaptation(shot).inverse() else {
        return identity();
    };
    let set = adaptation(target);
    let mut rgb = set.mul(shot_inverse);
    let grey = rgb.apply([1.0; 3]);
    let y = grey[0] * WHITE_LUMA[0] + grey[1] * WHITE_LUMA[1] + grey[2] * WHITE_LUMA[2];
    if !y.is_finite() || y.abs() < 1e-12 {
        return identity();
    }
    let scale = 1.0 / y;
    rgb = rgb.mul(Mat3([
        [scale, 0.0, 0.0],
        [0.0, scale, 0.0],
        [0.0, 0.0, scale],
    ]));
    let camera_balance = camera_inverse.mul(rgb).mul(camera);
    if !camera_balance.finite() {
        return identity();
    }
    let out = camera_balance.0.map(|row| row.map(|v| v as f32));
    if out.iter().flatten().all(|v| v.is_finite()) {
        out
    } else {
        identity()
    }
}

/// Measure the grey-world white in a straight, already sensor-white-balanced picture.
pub fn auto(w: usize, h: usize, px: &[[u16; 3]], matrix: [[f32; 3]; 3], as_shot: White) -> White {
    measured(w, h, px, 1.0, matrix, as_shot).unwrap_or_else(|| clean_white(as_shot))
}

/// The same, or nothing when there's nothing to go by. `full`: the number that's white, as a part of 65535.
fn measured(
    w: usize,
    h: usize,
    px: &[[u16; 3]],
    full: f32,
    matrix: [[f32; 3]; 3],
    as_shot: White,
) -> Option<White> {
    let n = w.checked_mul(h)?;
    if w == 0 || h == 0 || px.len() != n || !matrix.iter().flatten().all(|v| v.is_finite()) {
        return None;
    }
    let camera_to_srgb = matrix_f64(matrix);
    let srgb_to_2020 = REC2020_TO_XYZ
        .inverse()
        .unwrap_or(Mat3::IDENTITY)
        .mul(SRGB_TO_XYZ);
    let convert = srgb_to_2020.mul(camera_to_srgb);
    if !convert.finite() {
        return None;
    }
    let rgb: Vec<[f32; 3]> = rows::made(w, h, |y, row: &mut [[f32; 3]]| {
        for (out, input) in row.iter_mut().zip(&px[y * w..(y + 1) * w]) {
            let c = convert.apply(input.map(|v| f64::from(v) / 65535.0 / f64::from(full)));
            *out = c.map(|v| v as f32);
        }
    });
    let small = fit_box(&rgb, w, h, 256, 256);
    let mut acc = [0.0f64; 3];
    let mut wsum = 0.0f64;
    for c in &small {
        let y = c[0] * 0.2627 + c[1] * 0.6780 + c[2] * 0.0593;
        if !(0.01..=2.0).contains(&y) {
            continue;
        }
        let mx = c[0].max(c[1]).max(c[2]);
        let mn = c[0].min(c[1]).min(c[2]);
        let chroma = (mx - mn) / (mx + 1e-6);
        let weight =
            (1.0 - chroma).powi(2) as f64 * (1.0 - ((y.log2() + 2.5) / 4.0).abs().min(1.0)) as f64;
        for i in 0..3 {
            acc[i] += f64::from(c[i]) * weight;
        }
        wsum += weight;
    }
    if wsum <= 0.0 || !wsum.is_finite() {
        return None;
    }
    let avg = acc.map(|v| v / wsum);
    let source = clean_white(as_shot);
    let shot = white_xy(source);
    let white = xyz_to_xy(checked_bradford(D65, shot).apply(REC2020_TO_XYZ.apply(avg)))?;
    let estimate = xy_white(white);
    Some(White {
        temp: estimate.temp.clamp(2000.0, 50000.0).round(),
        tint: estimate.tint.clamp(-150.0, 150.0).round(),
    })
}

/// Estimate a spot white; reject black, clipped, and strongly off-locus patches.
pub fn picked(px: &[[u16; 3]], full: f32, matrix: [[f32; 3]; 3], as_shot: White) -> Option<White> {
    if px.is_empty()
        || px.iter().any(|p| p.iter().any(|v| *v >= 65_000))
        || px.iter().all(|p| p.iter().all(|v| *v <= 64))
        || !matrix.iter().flatten().all(|v| v.is_finite())
    {
        return None;
    }
    let found = measured(px.len(), 1, px, full, matrix, as_shot)?;
    let clean = clean_white(found);
    (clean.temp > 2000.0 && clean.temp < 25000.0 && clean.tint.abs() <= 100.0).then_some(clean)
}

/// For the tests: a balance on the sensor's own numbers. `full` gives each channel's white point as a fraction of 65535.
#[cfg(test)]
fn apply(w: usize, h: usize, px: &mut [[u16; 3]], full: [f32; 3], m: [[f32; 3]; 3]) {
    if w == 0 || h == 0 || px.is_empty() || m == identity() {
        return;
    }
    if !m.iter().flatten().all(|v| v.is_finite()) {
        return;
    }
    let full = full.map(|v| {
        if v.is_finite() && v > 0.0 {
            v.clamp(1.0 / 65535.0, 1.0)
        } else {
            1.0
        }
    });
    rows::each(px, w, |_, row| {
        for p in row {
            let q = p.map(|v| f32::from(v) / 65535.0);
            let mut out = [
                m[0][0] * q[0] + m[0][1] * q[1] + m[0][2] * q[2],
                m[1][0] * q[0] + m[1][1] * q[1] + m[1][2] * q[2],
                m[2][0] * q[0] + m[2][1] * q[1] + m[2][2] * q[2],
            ];
            if !out.iter().all(|v| v.is_finite()) {
                continue;
            }
            let least_full = (0..3).map(|c| q[c] / full[c]).fold(f32::INFINITY, f32::min);
            let keep_white = smoothstep(0.85, 0.95, least_full);
            for c in 0..3 {
                out[c] = out[c] * (1.0 - keep_white) + q[c] * keep_white;
                p[c] = (out[c] * 65535.0 + 0.5).clamp(0.0, 65535.0) as u16;
            }
        }
    });
}

#[cfg(test)]
fn smoothstep(lo: f32, hi: f32, x: f32) -> f32 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn fit_box(src: &[[f32; 3]], sw: usize, sh: usize, mw: usize, mh: usize) -> Vec<[f32; 3]> {
    let scale = (mw as f64 / sw as f64).min(mh as f64 / sh as f64).min(1.0);
    let (dw, dh) = (
        ((sw as f64 * scale).round() as usize).max(1),
        ((sh as f64 * scale).round() as usize).max(1),
    );
    if sw == dw && sh == dh {
        return src.to_vec();
    }
    if dw.saturating_mul(sh) > sw.saturating_mul(dh).saturating_mul(4) {
        let vertical = resize_axis(src, sw, sh, dh, false);
        resize_axis(&vertical, sw, dh, dw, true)
    } else {
        let horizontal = resize_axis(src, sw, sh, dw, true);
        resize_axis(&horizontal, dw, sh, dh, false)
    }
}

fn resize_axis(
    src: &[[f32; 3]],
    sw: usize,
    sh: usize,
    dst: usize,
    horizontal: bool,
) -> Vec<[f32; 3]> {
    let (out_w, out_h, axis_src) = if horizontal {
        (dst, sh, sw)
    } else {
        (sw, dst, sh)
    };
    let scale = axis_src as f32 / dst as f32;
    let fscale = scale.max(1.0);
    let support = 0.5 * fscale;
    let taps: Vec<(usize, Vec<f32>)> = (0..dst)
        .map(|i| {
            let center = (i as f32 + 0.5) * scale;
            let lo = ((center - support).floor() as isize).max(0) as usize;
            let hi = ((center + support).ceil() as usize).min(axis_src);
            let mut weights: Vec<f32> = (lo..hi)
                .map(|j| {
                    if ((j as f32 + 0.5 - center) / fscale).abs() <= 0.5 {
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
        .collect();
    rows::made(out_w, out_h, |y, row: &mut [[f32; 3]]| {
        for (x, out) in row.iter_mut().enumerate() {
            let (coordinate, other) = if horizontal { (x, y) } else { (y, x) };
            let (lo, weights) = &taps[coordinate];
            let mut sum = [0.0f32; 3];
            for (k, weight) in weights.iter().enumerate() {
                let at = lo + k;
                let p = if horizontal {
                    src[other * sw + at]
                } else {
                    src[at * sw + other]
                };
                for c in 0..3 {
                    sum[c] += p[c] * weight;
                }
            }
            *out = sum;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s3(matrix: [[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|r| (0..3).map(|c| matrix[r][c] * p[c]).sum())
    }

    fn source_rgb(white: White, level: f64) -> [u16; 3] {
        let xyz = xy_to_xyz(white_xy(white)).unwrap_or([0.95, 1.0, 1.09]);
        let rgb = SRGB_TO_XYZ.inverse().unwrap_or(Mat3::IDENTITY).apply(xyz);
        let y = rgb[0] * WHITE_LUMA[0] + rgb[1] * WHITE_LUMA[1] + rgb[2] * WHITE_LUMA[2];
        rgb.map(|v| (v / y * level * 65535.0).round().clamp(0.0, 65535.0) as u16)
    }

    #[test]
    fn as_shot_uses_the_matrix_and_camera_multipliers() {
        let white = as_shot(identity(), [1.0; 3]);
        assert!((white.temp - 6504.0).abs() < 5.0, "{white:?}");
        assert!((white.tint - 10.0).abs() < 1.0, "{white:?}");
        let red_gain = [[2.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let balanced = as_shot(red_gain, [2.0, 1.0, 1.0]);
        assert!((balanced.temp - white.temp).abs() < 1.0, "{balanced:?}");
        assert!((balanced.tint - white.tint).abs() < 0.1, "{balanced:?}");
        let bad = as_shot(identity(), [1.0, f32::NAN, 1.0]);
        assert_eq!(
            bad,
            White {
                temp: 6500.0,
                tint: 0.0
            }
        );
    }

    #[test]
    fn wanted_as_shot_is_identity_and_roundtrips_locus() {
        for white in [
            White {
                temp: 2000.0,
                tint: -150.0,
            },
            White {
                temp: 2856.0,
                tint: 0.0,
            },
            White {
                temp: 4000.0,
                tint: 35.0,
            },
            White {
                temp: 6500.0,
                tint: 0.0,
            },
            White {
                temp: 15000.0,
                tint: 100.0,
            },
            White {
                temp: 25000.0,
                tint: 150.0,
            },
        ] {
            assert_eq!(matrix_for(identity(), white, white), identity());
            let back = xy_white(white_xy(white));
            assert!(
                (back.temp - white.temp).abs() < 1.0,
                "{white:?} -> {back:?}"
            );
            assert!(
                (back.tint - white.tint).abs() < 0.1,
                "{white:?} -> {back:?}"
            );
        }
    }

    #[test]
    fn grey_card_under_named_lights_is_neutral_after_pick() {
        let shot = as_shot(identity(), [1.0; 3]);
        for light in [DAYLIGHT, CLOUDY, SHADE, LAMP, TUBE] {
            let card = source_rgb(light, 0.18);
            let patch = vec![card; 64];
            let got = picked(&patch, 1.0, identity(), shot).expect("a white card is pickable");
            let mut output = patch.clone();
            apply(
                8,
                8,
                &mut output,
                [1.0; 3],
                matrix_for(identity(), shot, got),
            );
            let rgb = output[0].map(|v| f32::from(v) / 65535.0);
            let spread = rgb[0].max(rgb[1]).max(rgb[2]) - rgb[0].min(rgb[1]).min(rgb[2]);
            assert!(spread < 0.005, "{light:?}: picked {got:?}, output {rgb:?}");
        }
    }

    #[test]
    fn auto_finds_grey_world_light() {
        let shot = as_shot(identity(), [1.0; 3]);
        for light in [DAYLIGHT, CLOUDY, SHADE, LAMP, TUBE] {
            let px = vec![source_rgb(light, 0.18); 64 * 64];
            let found = auto(64, 64, &px, identity(), shot);
            assert!(
                (found.temp - light.temp).abs() < 300.0,
                "{light:?}: {found:?}"
            );
        }
    }

    #[test]
    fn brightness_is_preserved_and_highlight_white_does_not_tint() {
        let shot = White {
            temp: 6500.0,
            tint: 0.0,
        };
        let warming = matrix_for(
            identity(),
            shot,
            White {
                temp: 9000.0,
                tint: 0.0,
            },
        );
        let mut warm_pixel = vec![[19_661u16; 3]];
        apply(1, 1, &mut warm_pixel, [1.0; 3], warming);
        assert!(warm_pixel[0][0] > warm_pixel[0][2], "{warm_pixel:?}");
        let warm_luma = warm_pixel[0]
            .iter()
            .zip(WHITE_LUMA)
            .map(|(v, y)| f32::from(*v) * y as f32)
            .sum::<f32>();
        assert!((warm_luma - 19_661.0).abs() < 8.0, "{warm_pixel:?}");

        let m = matrix_for(identity(), shot, LAMP);
        let grey = [11_796u16; 3];
        let mut before = vec![grey; 1];
        apply(1, 1, &mut before, [1.0; 3], m);
        let luma = before[0]
            .iter()
            .zip(WHITE_LUMA)
            .map(|(v, y)| f32::from(*v) * y as f32)
            .sum::<f32>();
        assert!((luma - 11_796.0).abs() < 8.0, "{before:?}");

        let sky = [0.35f32, 0.5, 0.65];
        let mut fade = Vec::new();
        for step in 0..=100 {
            let t = step as f32 / 100.0;
            fade.push(std::array::from_fn(|c| {
                ((sky[c] * (1.0 - t) + t) * 65535.0).round() as u16
            }));
        }
        let mut balanced = fade.clone();
        apply(balanced.len(), 1, &mut balanced, [1.0; 3], m);
        assert_eq!(*balanced.last().unwrap(), [65_535; 3]);
        for (step, p) in balanced.iter().enumerate().skip(95) {
            let spread = p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]);
            assert!(spread < 1500, "sky fades to white at {step}: {p:?}");
        }
        assert!(balanced[100].iter().all(|v| *v > 60_000));
    }

    #[test]
    fn black_full_colour_off_and_small_random_pictures_are_safe() {
        assert_eq!(picked(&[[0; 3]], 1.0, identity(), DAYLIGHT), None);
        assert_eq!(picked(&[[65_535; 3]], 1.0, identity(), DAYLIGHT), None);
        assert_eq!(picked(&[[65_535, 0, 0]], 1.0, identity(), DAYLIGHT), None);
        let matrix = matrix_for(identity(), DAYLIGHT, TUBE);
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        for h in 0..=9 {
            for w in 0..=9 {
                let px: Vec<[u16; 3]> = (0..w * h)
                    .map(|_| {
                        std::array::from_fn(|_| {
                            seed ^= seed << 13;
                            seed ^= seed >> 7;
                            seed ^= seed << 17;
                            (seed >> 48) as u16
                        })
                    })
                    .collect();
                let mut out = px.clone();
                apply(w, h, &mut out, [1.0; 3], matrix);
                let mut off = px.clone();
                apply(w, h, &mut off, [1.0; 3], identity());
                assert_eq!(off, px);
            }
        }
        for invalid in [
            White {
                temp: f32::NAN,
                tint: f32::NAN,
            },
            White {
                temp: f32::INFINITY,
                tint: f32::INFINITY,
            },
            White {
                temp: -1.0,
                tint: f32::NEG_INFINITY,
            },
        ] {
            let m = matrix_for(identity(), DAYLIGHT, invalid);
            assert!(m.iter().flatten().all(|v| v.is_finite()));
        }
    }

    #[test]
    fn spot_rejects_a_non_neutral_object() {
        assert_eq!(picked(&[[60_000, 500, 200]], 1.0, identity(), CLOUDY), None);
    }

    #[test]
    fn temperature_order_and_positive_tint_match_the_locus() {
        assert!(white_xy(LAMP).x > white_xy(SHADE).x);
        assert!(
            white_xy(White {
                temp: 5000.0,
                tint: 50.0
            })
            .y > white_xy(White {
                temp: 5000.0,
                tint: 0.0
            })
            .y
        );
    }

    #[test]
    fn cct_matches_illuminant_a_uv_and_locus_ends() {
        let illuminant_a = Xy {
            x: 0.44757,
            y: 0.40745,
        };
        let (u, v) = xy_to_uv(white_xy(LAMP));
        let (ua, va) = xy_to_uv(illuminant_a);
        assert!((u - ua).hypot(v - va) < 1e-3);
        let recovered = xy_white(illuminant_a);
        assert!((recovered.temp - 2856.0).abs() < 15.0, "{recovered:?}");
        let xy = uv_to_xy(u, v).unwrap();
        assert!((xy.x - white_xy(LAMP).x).abs() < 1e-12);
        assert!((xy.y - white_xy(LAMP).y).abs() < 1e-12);
        for temp in [1000.0, 100_000.0] {
            let original = White { temp, tint: 0.0 };
            let back = xy_white(white_xy(original));
            assert!((back.temp - temp).abs() < 1.0, "{original:?}: {back:?}");
            assert!(back.tint.abs() < 0.1, "{original:?}: {back:?}");
        }
    }

    #[test]
    fn auto_keeps_neutral_and_corrects_blue_and_green_casts() {
        let shot = as_shot(identity(), [1.0; 3]);
        let grey = vec![[11_796; 3]; 32 * 32];
        let neutral = auto(32, 32, &grey, identity(), shot);
        assert!((neutral.temp - shot.temp).abs() < 150.0, "{neutral:?}");
        assert!((neutral.tint - shot.tint).abs() < 6.0, "{neutral:?}");

        let blue = [10_486, 11_796, 15_729];
        assert!(auto(1, 1, &[blue], identity(), shot).temp > 7000.0);
        for (rgb, sign) in [
            ([11_796, 15_729, 11_796], 1.0),
            ([15_729, 11_796, 15_729], -1.0),
        ] {
            let found = auto(16, 16, &vec![rgb; 256], identity(), shot);
            assert!(found.tint * sign > 0.0, "{rgb:?}: {found:?}");
        }
    }

    #[test]
    fn auto_is_unchanged_when_the_same_scene_is_sampled_at_a_different_size() {
        let shot = as_shot(identity(), [1.0; 3]);
        let small: Vec<[u16; 3]> = (0..32 * 32)
            .map(|i| {
                let x = i % 32;
                let y = i / 32;
                [
                    8_000 + (x * 91) as u16,
                    10_000 + (y * 73) as u16,
                    14_000 + ((x + y) * 41) as u16,
                ]
            })
            .collect();
        let large: Vec<[u16; 3]> = (0..256 * 256)
            .map(|i| small[(i / 256 / 8) * 32 + (i % 256 / 8)])
            .collect();
        assert_eq!(
            auto(32, 32, &small, identity(), shot),
            auto(256, 256, &large, identity(), shot)
        );
    }

    #[test]
    fn smooth_tint_keeps_adjacent_warm_settings_continuous() {
        let shot = White {
            temp: 4919.0,
            tint: -2.0,
        };
        let matrices = [79.0, 80.0, 81.0]
            .map(|tint| matrix_for(identity(), shot, White { temp: 2000.0, tint }));
        for pair in matrices.windows(2) {
            let delta = pair[0]
                .iter()
                .flatten()
                .zip(pair[1].iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0.0f32, f32::max);
            assert!(delta < 0.05, "{pair:?}");
        }
    }

    #[test]
    fn no_size_or_bad_input_panics_or_emits_non_finite_values() {
        for (w, h) in [(0, 0), (0, 4), (4, 0), (1, 1), (9, 9)] {
            let mut px = vec![[32_000; 3]; w * h];
            apply(
                w,
                h,
                &mut px,
                [f32::NAN, -1.0, f32::INFINITY],
                [[f32::NAN; 3]; 3],
            );
            assert_eq!(auto(w, h, &px, identity(), DAYLIGHT), DAYLIGHT);
        }
    }

    #[test]
    fn matrix_multiplied_into_srgb_maps_source_white_neutral() {
        for wanted in [
            LAMP,
            DAYLIGHT,
            TUBE,
            White {
                temp: 25000.0,
                tint: 150.0,
            },
        ] {
            let m = matrix_for(
                identity(),
                White {
                    temp: 6504.0,
                    tint: 10.0,
                },
                wanted,
            );
            let src = xy_to_xyz(white_xy(wanted)).unwrap_or([1.0; 3]);
            let src_srgb = SRGB_TO_XYZ.inverse().unwrap_or(Mat3::IDENTITY).apply(src);
            let corrected = s3(m, src_srgb.map(|v| v as f32));
            let spread = corrected[0].max(corrected[1]).max(corrected[2])
                - corrected[0].min(corrected[1]).min(corrected[2]);
            assert!(spread < 0.01, "{wanted:?}: {corrected:?}");
        }
    }
}
