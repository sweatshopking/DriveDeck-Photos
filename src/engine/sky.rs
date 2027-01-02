// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Puts another sky into a photo: a real one, from another photo. A small model finds the sky (a
//! U²-Net by xiongzhu666, MIT, in the app itself: see tools/make-sky-finder.py). The edges are
//! plain counting, on the photo as big as it is: how much of the old sky is in a pixel between
//! leaves is taken away before the new one comes in, or it would go on glowing there.

use drivedeck_core::tr;
use image::{GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tract_fill::prelude::*;

const MODEL: &[u8] = include_bytes!("../../assets/models/sky.onnx");
const SIDE: u32 = 384;
/// The longer side of what the edges are worked out on.
const WORK: u32 = 1024;
/// A sky is kept no bigger than this.
const KEPT: u32 = 2400;

pub struct Finder {
    plan: Arc<TypedRunnableModel>,
    /// How big it looks at a photo.
    side: u32,
}

/// Where the sky is: 255 all sky, `SIDE` each way, whatever the photo's shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Where(GrayImage);

impl Finder {
    pub fn open() -> Result<Self, String> {
        Self::with_side(SIDE)
    }

    /// Four times as quick, and not as exact about the edges: to tell whether there's a sky. (Of 173
    /// photos, it said the same as the other one of 168.)
    pub fn quick() -> Result<Self, String> {
        Self::with_side(SIDE / 2)
    }

    fn with_side(side: u32) -> Result<Self, String> {
        let plan = || -> TractResult<_> {
            let onnx = tract_fill::onnx();
            let mut how = onnx.proto_model_for_read(&mut &MODEL[..])?;
            // (every size in it is written down, for `SIDE`)
            for t in how.graph.iter_mut().flat_map(|g| &mut g.initializer) {
                if t.name.ends_with(".to") {
                    // (how many photos and layers come first, and stay)
                    for v in t.raw_data.as_chunks_mut::<8>().0.iter_mut().skip(2) {
                        let n = i64::from_le_bytes(*v) * i64::from(side) / i64::from(SIDE);
                        *v = n.to_le_bytes();
                    }
                }
            }
            let n = side as usize;
            onnx.model_for_proto_model(&how)?
                .with_input_fact(0, f32::fact([1, 3, n, n]).into())?
                .into_optimized()?
                .into_runnable()
        };
        plan()
            .map(|plan| Self { plan, side })
            .map_err(|e| tr!("The files can't be used: {}", e))
    }

    /// None: there's no sky, or it isn't clear enough what is.
    pub fn find(&self, img: &RgbImage) -> Option<Where> {
        const MID: [f32; 3] = [0.485, 0.456, 0.406];
        const WIDE: [f32; 3] = [0.229, 0.224, 0.225];
        let filter = image::imageops::FilterType::Triangle;
        let small = image::imageops::resize(img, self.side, self.side, filter);
        let side = self.side as usize;
        let of = tract_ndarray::Array4::from_shape_fn((1, 3, side, side), |(_, c, y, x)| {
            let v = f32::from(small.get_pixel(x as u32, y as u32)[c]) / 255.0;
            (v - MID[c]) / WIDE[c]
        });
        let out = self.plan.run(tvec!(Tensor::from(of).into())).ok()?;
        let out = out.first()?.to_plain_array_view::<f32>().ok()?;
        if out.shape() != [1, 1, side, side] || out.iter().any(|v| !v.is_finite()) {
            return None;
        }
        let map = GrayImage::from_fn(self.side, self.side, |x, y| {
            let v = out[[0, 0, y as usize, x as usize]];
            Luma([(v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8])
        });
        let map = if self.side == SIDE {
            map
        } else {
            image::imageops::resize(&map, SIDE, SIDE, filter)
        };
        sure(&map).then_some(Where(map))
    }
}

/// Is that a sky? It's at the top, not tiny, and hardly any of it is a maybe. (On 50 photos: every
/// sky but one in a corner, and no wall. A garden far out of focus could still pass.)
fn sure(map: &GrayImage) -> bool {
    let (mut sky, mut much, mut maybe, mut top) = (0u32, 0.0, 0u32, 0u32);
    for (_, y, p) in map.enumerate_pixels() {
        if p[0] > 127 {
            sky += 1;
            much += f32::from(p[0]) / 255.0;
            top += u32::from(y < 8);
        }
        maybe += u32::from((51..204).contains(&p[0]));
    }
    let n = sky.max(1) as f32;
    sky as f32 > (SIDE * SIDE) as f32 * 0.03
        && much / n > 0.9
        && maybe as f32 / n < 0.35
        && top as f32 > (SIDE * 8) as f32 * 0.15
}

/// The biggest part of a photo that's nothing but sky.
pub fn only_sky(img: &RgbImage, at: &Where) -> Option<RgbImage> {
    const N: usize = 96;
    let k = SIDE as usize / N;
    let clear = |x: usize, y: usize| {
        (0..k * k).all(|i| {
            at.0.get_pixel((x * k + i % k) as u32, (y * k + i / k) as u32)[0] > 200
        })
    };
    let shape = img.width() as f32 / img.height() as f32;
    let mut high = [0usize; N];
    let mut best = (0.0f32, (0, 0, 0, 0));
    for y in 0..N {
        for (x, h) in high.iter_mut().enumerate() {
            *h = if clear(x, y) { *h + 1 } else { 0 };
        }
        for x0 in 0..N {
            let mut low = usize::MAX;
            for (x1, h) in high.iter().enumerate().skip(x0) {
                low = low.min(*h);
                if low == 0 {
                    break;
                }
                let w = x1 + 1 - x0;
                // (a wide one is more use than a tall one)
                let wide = (w as f32 * shape / low as f32 / 1.4).min(1.0);
                let good = (w * low) as f32 * (0.5 + 0.5 * wide);
                if good > best.0 {
                    best = (good, (x0, y + 1 - low, w, low));
                }
            }
        }
    }
    let (_, (x, y, w, h)) = best;
    if w * h < N * N / 14 || w < N / 5 || h < N / 10 {
        return None;
    }
    let of = |v: usize, all: u32| (v as u64 * u64::from(all) / N as u64) as u32;
    let (iw, ih) = img.dimensions();
    let part = image::imageops::crop_imm(img, of(x, iw), of(y, ih), of(w, iw), of(h, ih));
    let part = part.to_image();
    let (w, h) = part.dimensions();
    if w.min(h) < 16 {
        return None;
    }
    if w.max(h) <= KEPT {
        return Some(part);
    }
    let to = |v: u32| (v * KEPT / w.max(h)).max(1);
    let filter = image::imageops::FilterType::Triangle;
    Some(image::imageops::resize(&part, to(w), to(h), filter))
}

/// The skies someone kept, the newest first.
pub fn folder() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/skies")
}

pub fn kept(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "jpg"))
        .collect();
    all.sort_by(|a, b| b.cmp(a));
    all
}

/// Takes the sky of a photo and keeps it for next time.
pub fn keep(dir: &Path, photo: &Path, finder: &Finder) -> Result<PathBuf, String> {
    let img = super::thumbs::decode(photo).ok_or(tr!("This photo can't be read."))?;
    let img = img.into_rgb8();
    let sky = finder.find(&img).and_then(|w| only_sky(&img, &w));
    let sky = sky.ok_or(tr!("There's too little clear sky in that photo."))?;
    let no = |e: String| tr!("The files couldn't be saved: {}", e);
    std::fs::create_dir_all(dir).map_err(|e| no(e.to_string()))?;
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 93)
        .encode_image(&sky)
        .map_err(|e| no(e.to_string()))?;
    let now = std::time::SystemTime::now();
    let now = now.duration_since(std::time::UNIX_EPOCH);
    let to = dir.join(format!("{:015}.jpg", now.unwrap_or_default().as_millis()));
    // (one that's kept already: it only comes first again)
    let same = |p: &PathBuf| {
        std::fs::metadata(p).is_ok_and(|m| m.len() == out.len() as u64)
            && std::fs::read(p).is_ok_and(|b| b == out)
    };
    if let Some(old) = kept(dir).iter().find(|p| same(p))
        && std::fs::rename(old, &to).is_ok()
    {
        return Ok(to);
    }
    std::fs::write(&to, out).map_err(|e| no(e.to_string()))?;
    Ok(to)
}

/// Another sky for one photo.
pub struct Sky {
    /// Where it goes.
    pub at: Where,
    /// As sRGB, for the screen.
    picture: Arc<RgbImage>,
    /// In the photo's own colours. None: they're the same.
    own: Option<Arc<RgbImage>>,
    /// The file it's kept in.
    pub from: PathBuf,
}

impl PartialEq for Sky {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}

impl std::fmt::Debug for Sky {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.picture.dimensions())
    }
}

/// A new sky, as a step of an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct NewSky {
    pub sky: Arc<Sky>,
    /// Left and right change places.
    pub turned: bool,
    /// 0 to 1: how far the rest of the photo goes along with its light.
    pub light: f32,
}

type Light3 = [f32; 3];

pub(super) fn linear() -> &'static [f32; 256] {
    static T: std::sync::LazyLock<[f32; 256]> = std::sync::LazyLock::new(|| {
        std::array::from_fn(|i| {
            let c = i as f32 / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        })
    });
    &T
}

pub(super) fn byte(l: f32) -> u8 {
    static T: std::sync::LazyLock<Vec<u8>> = std::sync::LazyLock::new(|| {
        (0..=4096)
            .map(|i| {
                let l = (i as f32 / 4096.0).powi(2);
                let c = if l <= 0.003_130_8 {
                    l * 12.92
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                };
                (c * 255.0 + 0.5) as u8
            })
            .collect()
    });
    T[(l.clamp(0.0, 1.0).sqrt() * 4096.0 + 0.5) as usize]
}

fn mean(all: impl Iterator<Item = Light3>) -> Light3 {
    let (mut sum, mut n) = ([0.0f64; 3], 0.0);
    for c in all {
        for i in 0..3 {
            sum[i] += f64::from(c[i]);
        }
        n += 1.0;
    }
    sum.map(|v| (v / f64::max(n, 1.0)) as f32)
}

impl Sky {
    /// `icc`: the photo's colour profile.
    pub fn new(from: PathBuf, picture: RgbImage, at: Where, icc: Option<&[u8]>) -> Self {
        let own = icc.map(|i| super::colours::from_srgb(picture.clone(), i));
        Self {
            at,
            own: own.filter(|o| *o != picture).map(Arc::new),
            picture: Arc::new(picture),
            from,
        }
    }

    /// The same one, when the photo's own sky is somewhere else now: something in it was taken out.
    pub fn moved(&self, at: Where) -> Self {
        Self {
            at,
            picture: self.picture.clone(),
            own: self.own.clone(),
            from: self.from.clone(),
        }
    }

    /// Where it goes in a photo of this size: how many of its pixels one of the photo is, and what
    /// of it is at the photo's top left. The lower end of it is where the old one ends.
    fn place(&self, (w, h): (u32, u32)) -> (f32, f32, f32) {
        let rows: Vec<u32> = (0..SIDE)
            .map(|y| {
                (0..SIDE)
                    .filter(|x| self.at.0.get_pixel(*x, y)[0] > 127)
                    .count() as u32
            })
            .collect();
        let all: u32 = rows.iter().sum();
        let (mut sum, mut end) = (0, SIDE);
        for (y, n) in rows.iter().enumerate() {
            sum += n;
            // (a gap under a bridge isn't where it ends)
            if sum as f32 >= all as f32 * 0.98 {
                end = y as u32 + 1;
                break;
            }
        }
        let low = end as f32 / SIDE as f32 * h as f32;
        let (nw, nh) = self.picture.dimensions();
        let k = (nw as f32 / w as f32).min(nh as f32 / low.max(1.0));
        (k, (nw as f32 - w as f32 * k) / 2.0, nh as f32 - low * k)
    }

    pub fn lay(&self, img: &mut RgbaImage, for_screen: bool, how: &NewSky) {
        let (w, h) = img.dimensions();
        if w < 8 || h < 8 {
            return;
        }
        let new = self.own.as_ref().filter(|_| !for_screen);
        let new = new.unwrap_or(&self.picture);
        let k = (WORK as f32 / w.max(h) as f32).min(1.0);
        let side = |v: u32| ((v as f32 * k).round() as u32).max(4);
        let small = image::imageops::thumbnail(&*img, side(w), side(h));
        let small = image::DynamicImage::ImageRgba8(small).into_rgb8();
        let edges = Edges::new(&small, &self.at);
        let (sw, sh) = small.dimensions();

        // the old sky, going on behind what's in front of it
        let mut old = image::DynamicImage::ImageRgb8(small).into_rgba8();
        let not_sky = GrayImage::from_fn(sw, sh, |x, y| {
            Luma([if edges.core[(y * sw + x) as usize] {
                0
            } else {
                255
            }])
        });
        if not_sky.pixels().all(|p| p[0] > 0) {
            return;
        }
        let lin = linear();
        let light = |p: &Rgba<u8>| [0, 1, 2].map(|c| lin[usize::from(p[c])]);
        let was = mean(
            old.pixels()
                .zip(not_sky.pixels())
                .filter(|(_, n)| n[0] == 0)
                .map(|(p, _)| light(p)),
        );
        super::eraser::go_on(&mut old, &not_sky);
        let old = image::imageops::fast_blur(&old, 3.0);

        // how the light changes with the new one: a part of it, most of all its colour
        let is = mean(new.pixels().step_by(7).map(|p| {
            let Rgb([r, g, b]) = *p;
            light(&Rgba([r, g, b, 255]))
        }));
        let luma = |c: Light3| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2] + 0.01;
        let more = (luma(is) / luma(was)).powf(0.3).clamp(0.6, 1.4);
        let gain = [0, 1, 2].map(|c| {
            let cast = (is[c] + 0.01) / luma(is) / ((was[c] + 0.01) / luma(was));
            (more * cast.powf(0.35).clamp(0.75, 1.3)).powf(how.light.clamp(0.0, 1.0))
        });

        let (nk, nx, ny) = self.place((w, h));
        let (nw, nh) = new.dimensions();
        let (kx, ky) = (sw as f32 / w as f32, sh as f32 / h as f32);
        super::edit::in_rows(img, |y, row| {
            let fy = ((y as f32 + 0.5) * ky - 0.5).clamp(0.0, (sh - 1) as f32);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let fx = ((x as f32 + 0.5) * kx - 0.5).clamp(0.0, (sw - 1) as f32);
                let a = edges.much(fx, fy, [px[0], px[1], px[2]]);
                let i = [0, 1, 2].map(|c| lin[usize::from(px[c])]);
                let mut out = i;
                if a > 0.003 {
                    let o = near(&old, fx, fy, lin);
                    // (without the old sky that shines through)
                    let front = [0, 1, 2]
                        .map(|c| ((i[c] - a * o[c]) / (1.0 - a).max(0.02)).clamp(0.0, 1.0));
                    let across = if how.turned {
                        w as f32 - 1.0 - x as f32
                    } else {
                        x as f32
                    };
                    let sx = (nx + across * nk).clamp(0.0, (nw - 1) as f32);
                    // (the old one goes on lower in places: there it goes back up, not in streaks)
                    let (sy, low) = (ny + y as f32 * nk, (nh - 1) as f32);
                    let sy = if sy > low { 2.0 * low - sy } else { sy }.clamp(0.0, low);
                    let n = near_rgb(new, sx, sy, lin);
                    for c in 0..3 {
                        out[c] = a * n[c] + (1.0 - a) * front[c] * gain[c];
                    }
                } else {
                    for c in 0..3 {
                        out[c] *= gain[c];
                    }
                }
                for c in 0..3 {
                    px[c] = byte(out[c]);
                }
            }
        });
    }

    /// The photo's HDR layer says nothing about the new sky: it's as bright there as it's drawn.
    pub fn plain(&self, layer: &mut RgbaImage, colour: [u8; 3]) {
        let (w, h) = layer.dimensions();
        let at = image::imageops::resize(&self.at.0, w, h, image::imageops::FilterType::Triangle);
        for (p, a) in layer.pixels_mut().zip(at.pixels()) {
            let a = u32::from(a[0]);
            for c in 0..3 {
                let v = u32::from(colour[c]) * a + u32::from(p[c]) * (255 - a) + 127;
                p[c] = (v / 255) as u8;
            }
        }
    }
}

fn near(img: &RgbaImage, x: f32, y: f32, lin: &[f32; 256]) -> Light3 {
    let (w, h) = img.dimensions();
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let of = |x, y, c: usize| lin[usize::from(img.get_pixel(x, y)[c])];
    [0, 1, 2].map(|c| {
        (of(x0, y0, c) * (1.0 - fx) + of(x1, y0, c) * fx) * (1.0 - fy)
            + (of(x0, y1, c) * (1.0 - fx) + of(x1, y1, c) * fx) * fy
    })
}

fn near_rgb(img: &RgbImage, x: f32, y: f32, lin: &[f32; 256]) -> Light3 {
    let (w, h) = img.dimensions();
    let (x0, y0) = (x as u32, y as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x.fract(), y.fract());
    let of = |x, y, c: usize| lin[usize::from(img.get_pixel(x, y)[c])];
    [0, 1, 2].map(|c| {
        (of(x0, y0, c) * (1.0 - fx) + of(x1, y0, c) * fx) * (1.0 - fy)
            + (of(x0, y1, c) * (1.0 - fx) + of(x1, y1, c) * fx) * fy
    })
}

/// How much a pixel is sky, from its colour: a rule for every place in the photo, that's made from
/// what the model said around there (a guided filter: He, Sun and Tang, 2010). So the edges are
/// the photo's own, however roughly the model drew them.
struct Edges {
    w: usize,
    h: usize,
    /// For every place: what red, green and blue count, and what's added.
    rule: Vec<[f32; 4]>,
    /// All sky, a little away from its edge.
    core: Vec<bool>,
}

impl Edges {
    fn new(img: &RgbImage, at: &Where) -> Self {
        let (w, h) = img.dimensions();
        let map = image::imageops::resize(&at.0, w, h, image::imageops::FilterType::Triangle);
        let (w, h) = (w as usize, h as usize);
        let r = (w.max(h) / 70).max(2);
        let p: Vec<f32> = map.pixels().map(|p| f32::from(p[0]) / 255.0).collect();
        let c: Vec<Light3> = img
            .pixels()
            .map(|p| p.0.map(|v| f32::from(v) / 255.0))
            .collect();
        let boxed = |f: &dyn Fn(usize) -> f32| blurred((0..w * h).map(f).collect(), w, h, r);
        let mid: Vec<Vec<f32>> = (0..3).map(|i| boxed(&|n| c[n][i])).collect();
        let mp = boxed(&|n| p[n]);
        let with: Vec<Vec<f32>> = (0..3).map(|i| boxed(&|n| c[n][i] * p[n])).collect();
        let pairs = [(0, 0), (0, 1), (0, 2), (1, 1), (1, 2), (2, 2)];
        let var: Vec<Vec<f32>> = pairs
            .iter()
            .map(|(i, j)| boxed(&|n| c[n][*i] * c[n][*j]))
            .collect();
        const CALM: f32 = 4e-4;
        let first: Vec<[f32; 4]> = (0..w * h)
            .map(|n| {
                let m = [mid[0][n], mid[1][n], mid[2][n]];
                let cov = [0, 1, 2].map(|i| with[i][n] - m[i] * mp[n]);
                let v = |k: usize| {
                    let (i, j) = pairs[k];
                    var[k][n] - m[i] * m[j] + if i == j { CALM } else { 0.0 }
                };
                let (a, b, c, d, e, f) = (v(0), v(1), v(2), v(3), v(4), v(5));
                // (three by three, turned around by hand)
                let (x, y, z) = (d * f - e * e, c * e - b * f, b * e - c * d);
                let det = (a * x + b * y + c * z).max(1e-12);
                let (u, s, t) = (a * f - c * c, b * c - a * e, a * d - b * b);
                let k = [
                    (x * cov[0] + y * cov[1] + z * cov[2]) / det,
                    (y * cov[0] + u * cov[1] + s * cov[2]) / det,
                    (z * cov[0] + s * cov[1] + t * cov[2]) / det,
                ];
                let add = mp[n] - k[0] * m[0] - k[1] * m[1] - k[2] * m[2];
                [k[0], k[1], k[2], add]
            })
            .collect();
        let parts: Vec<Vec<f32>> = (0..4).map(|i| boxed(&|n| first[n][i])).collect();
        // (far from any edge the model knows best: a white wall isn't a cloud)
        let wide = blurred(p.clone(), w, h, r * 2);
        let rule = (0..w * h)
            .map(|n| match wide[n] {
                v if v < 0.004 => [0.0, 0.0, 0.0, 0.0],
                v if v > 0.996 => [0.0, 0.0, 0.0, 1.0],
                _ => [parts[0][n], parts[1][n], parts[2][n], parts[3][n]],
            })
            .collect();
        let mut core: Vec<bool> = (0..w * h).map(|n| mp[n] > 0.97 && p[n] > 0.95).collect();
        // (only narrow strips of it, between houses)
        if !core.contains(&true) {
            core = p.iter().map(|p| *p > 0.8).collect();
        }
        Self { w, h, rule, core }
    }

    /// 0 to 1, at a place of the small picture (between its pixels), for a colour there.
    fn much(&self, x: f32, y: f32, px: [u8; 3]) -> f32 {
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x.fract(), y.fract());
        let c = px.map(|v| f32::from(v) / 255.0);
        let of = |x: usize, y: usize| {
            let k = self.rule[y * self.w + x];
            k[0] * c[0] + k[1] * c[1] + k[2] * c[2] + k[3]
        };
        let a = (of(x0, y0) * (1.0 - fx) + of(x1, y0) * fx) * (1.0 - fy)
            + (of(x0, y1) * (1.0 - fx) + of(x1, y1) * fx) * fy;
        // (nearly none is none, and nearly all is all)
        ((a - 0.07) / 0.86).clamp(0.0, 1.0)
    }
}

/// Each the mean of what's around it, `r` far.
pub(super) fn blurred(mut v: Vec<f32>, w: usize, h: usize, r: usize) -> Vec<f32> {
    let mut line = vec![0.0f32; w.max(h)];
    let mut along = |v: &mut [f32], from: usize, step: usize, n: usize| {
        let mut sum = 0.0f64;
        let mut many = 0usize;
        for i in 0..r.min(n) {
            sum += f64::from(v[from + i * step]);
            many += 1;
        }
        for i in 0..n {
            if i + r < n {
                sum += f64::from(v[from + (i + r) * step]);
                many += 1;
            }
            if i > r {
                sum -= f64::from(v[from + (i - r - 1) * step]);
                many -= 1;
            }
            line[i] = (sum / many as f64) as f32;
        }
        for i in 0..n {
            v[from + i * step] = line[i];
        }
    };
    for y in 0..h {
        along(&mut v, y * w, 1, w);
    }
    for x in 0..w {
        along(&mut v, x, w, h);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Blue above, a dark hill below, with a thin mast that's half sky in the middle column.
    fn scene(w: u32, h: u32) -> (RgbaImage, Where) {
        let hill = |x: f32| 0.6 + (x * 9.0).sin() * 0.03;
        let img = RgbaImage::from_fn(w, h, |x, y| {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            if v > hill(u) {
                Rgba([40, 60, 30, 255])
            } else if x == w / 2 && v > 0.2 {
                Rgba([80, 100, 125, 255])
            } else {
                Rgba([110, 150, 220, 255])
            }
        });
        let map = GrayImage::from_fn(SIDE, SIDE, |x, y| {
            let (u, v) = (x as f32 / SIDE as f32, y as f32 / SIDE as f32);
            Luma([if v > hill(u) { 0 } else { 255 }])
        });
        (img, Where(map))
    }

    fn orange() -> RgbImage {
        RgbImage::from_fn(300, 150, |x, _| Rgb([250, 140 + (x / 10) as u8, 60]))
    }

    fn with(sky: Sky, light: f32) -> NewSky {
        NewSky {
            sky: Arc::new(sky),
            turned: false,
            light,
        }
    }

    #[test]
    fn the_sky_changes_and_the_ground_stays() {
        let (img, at) = scene(900, 600);
        let how = with(Sky::new(PathBuf::new(), orange(), at, None), 0.0);
        let mut out = img.clone();
        how.sky.lay(&mut out, true, &how);
        for (x, y) in [(10, 10), (400, 200), (880, 300)] {
            let p = out.get_pixel(x, y);
            assert!(p[0] > 240 && p[2] < 75, "{x} {y}: {p:?}");
        }
        for (x, y) in [(10, 590), (450, 450), (880, 420)] {
            let (a, b) = (out.get_pixel(x, y), img.get_pixel(x, y));
            assert!(
                a.0.iter().zip(b.0).all(|(a, b)| a.abs_diff(b) <= 3),
                "{a:?} {b:?}"
            );
        }
        // the edge has no blue left in it
        for y in 330..400 {
            for x in (0..900).step_by(7) {
                let p = out.get_pixel(x, y);
                assert!(p[2] < 110, "{x} {y}: {p:?}");
            }
        }
        // the light goes along only when it's asked to
        let mut lit = img.clone();
        let how = NewSky { light: 1.0, ..how };
        how.sky.lay(&mut lit, true, &how);
        let (a, b) = (lit.get_pixel(450, 500), out.get_pixel(450, 500));
        assert!(
            i32::from(a[0]) - i32::from(a[2]) > i32::from(b[0]) - i32::from(b[2]),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn where_the_old_sky_goes_on_lower_the_new_one_has_no_streaks() {
        // (a narrow valley at the left)
        let low = |u: f32| if u < 0.04 { 0.9 } else { 0.5 };
        let img = RgbaImage::from_fn(600, 400, |x, y| {
            if y as f32 / 400.0 > low(x as f32 / 600.0) {
                Rgba([40, 60, 30, 255])
            } else {
                Rgba([110, 150, 220, 255])
            }
        });
        let at = Where(GrayImage::from_fn(SIDE, SIDE, |x, y| {
            let of = |v: u32| v as f32 / SIDE as f32;
            Luma([if of(y) > low(of(x)) { 0 } else { 255 }])
        }));
        let new = RgbImage::from_fn(300, 150, |_, y| Rgb([100 + y as u8, 120, 60]));
        let how = with(Sky::new(PathBuf::new(), new, at, None), 0.0);
        let mut out = img;
        how.sky.lay(&mut out, true, &how);
        let (a, b) = (out.get_pixel(5, 270)[0], out.get_pixel(5, 330)[0]);
        assert!(a.abs_diff(b) > 10, "{a} {b}");
    }

    #[test]
    fn it_fits_photos_of_any_shape() {
        for (w, h) in [(1500, 300), (300, 1500), (64, 64), (9, 40), (3, 3)] {
            let (img, at) = scene(w, h);
            let sky = Sky::new(PathBuf::new(), orange(), at, None);
            let (k, x, y) = sky.place((w, h));
            assert!(k > 0.0 && x >= -0.01 && x + w as f32 * k <= 300.01 && y >= -0.01);
            let how = with(sky, 0.5);
            let mut out = img.clone();
            how.sky.lay(&mut out, false, &how);
            assert_eq!(out.dimensions(), (w, h));
        }
    }

    #[test]
    fn the_hdr_layer_and_the_photos_own_colours_go_along() {
        let (img, at) = scene(400, 300);
        let p3 = super::super::colours::p3().unwrap();
        let how = with(
            Sky::new(PathBuf::new(), orange(), at.clone(), Some(&p3)),
            0.0,
        );
        let (mut own, mut screen) = (img.clone(), img);
        how.sky.lay(&mut own, false, &how);
        how.sky.lay(&mut screen, true, &how);
        // (P3 says the same orange with less red)
        assert!(own.get_pixel(20, 20)[0] < screen.get_pixel(20, 20)[0]);
        let mut layer = RgbaImage::from_pixel(100, 75, Rgba([200, 200, 200, 255]));
        how.sky.plain(&mut layer, [3, 3, 3]);
        assert!(layer.get_pixel(50, 10)[0] < 5 && layer.get_pixel(50, 70)[0] > 195);
        // somewhere else, with the same picture
        let moved = how.sky.moved(Where(GrayImage::new(SIDE, SIDE)));
        assert_ne!(moved.at, at);
    }

    #[test]
    fn what_counts_as_a_sky() {
        let (_, at) = scene(10, 10);
        assert!(sure(&at.0));
        assert!(!sure(&GrayImage::new(SIDE, SIDE)));
        // at the bottom: water; and nothing but maybes
        assert!(!sure(&image::imageops::flip_vertical(&at.0)));
        assert!(!sure(&GrayImage::from_pixel(SIDE, SIDE, Luma([150]))));
        let img = RgbImage::from_fn(600, 400, |x, y| Rgb([x as u8, y as u8, 0]));
        let part = only_sky(&img, &at).unwrap();
        assert!(
            part.width() > 580 && (200..245).contains(&part.height()),
            "{:?}",
            part.dimensions()
        );
        assert!(only_sky(&img, &Where(GrayImage::new(SIDE, SIDE))).is_none());
    }

    #[test]
    fn the_model_finds_a_plain_sky_and_none_indoors() {
        let (img, _) = scene(900, 600);
        let img = image::DynamicImage::ImageRgba8(img).into_rgb8();
        let floor = RgbImage::from_fn(600, 400, |x, y| {
            let v = 60 + ((x / 40 + y / 40) % 2 * 70) as u8;
            Rgb([v + 40, v + 10, v])
        });
        for f in [Finder::open().unwrap(), Finder::quick().unwrap()] {
            let sky = f.find(&img).unwrap();
            assert_eq!(sky.0.dimensions(), (SIDE, SIDE));
            assert!(f.find(&floor).is_none());
        }
    }

    /// DDP_SET: photos; DDP_SKIES: photos whose sky is taken; DDP_OUT: a folder.
    #[test]
    #[ignore = "needs photos"]
    fn skies_of_a_folder() {
        let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let f = Finder::open().unwrap();
        let list = |d: PathBuf| {
            let mut v: Vec<_> = std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .collect();
            v.sort();
            v
        };
        let dir = var("DDP_OUT").join("skies");
        let skies: Vec<RgbImage> = list(var("DDP_SKIES"))
            .iter()
            .filter_map(|p| match keep(&dir, p, &f) {
                Ok(to) => Some(image::open(to).unwrap().into_rgb8()),
                Err(e) => {
                    println!("{p:?}: {e}");
                    None
                }
            })
            .collect();
        for (n, p) in list(var("DDP_SET")).iter().enumerate() {
            let Some(img) = super::super::thumbs::decode(p) else {
                continue;
            };
            let img = img.into_rgba8();
            let Some(at) = f.find(&image::DynamicImage::ImageRgba8(img.clone()).into_rgb8()) else {
                println!("{p:?}: no sky");
                continue;
            };
            let how = with(
                Sky::new(PathBuf::new(), skies[n % skies.len()].clone(), at, None),
                0.5,
            );
            let t = std::time::Instant::now();
            let mut out = img;
            how.sky.lay(&mut out, false, &how);
            println!("{p:?} {:?} in {:?}", out.dimensions(), t.elapsed());
            let to = var("DDP_OUT")
                .join(p.file_stem().unwrap())
                .with_extension("jpg");
            image::DynamicImage::ImageRgba8(out)
                .into_rgb8()
                .save(to)
                .unwrap();
        }
    }
}
