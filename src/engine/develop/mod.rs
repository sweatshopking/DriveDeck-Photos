// SPDX-FileCopyrightText: © 2026 ArtCraft Team and the LightCraft contributors
// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: MIT AND GPL-3.0-or-later

//! Develops RAW photos from what the sensor saw: light that was too bright comes back, noise goes, the lens's
//! bends are straightened, the white is chosen, and the light ends up as the camera's own picture has it.
//! (How a colour that's too bright for the screen fits in, `fitted`, is LightCraft's: packaging/THIRD-PARTY.md.)

mod balance;
mod curve;
mod highlights;
mod lens;
mod light;
mod noise;
pub(super) mod rows;
mod sensor;
mod tone;

use std::path::Path;
use std::sync::{Arc, OnceLock};

use drivedeck_core::tr;
use image::RgbaImage;

use super::edit::{self, Edit, Light, Rgba16Image, to_rgba8};
use super::tried::Notes;
pub use balance::White;
use curve::Curve;
use light::{blown, decode, encode, lerp, luma, step};
use sensor::{Sensor, Straight};

/// Which light the photo was taken in: what's white in it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Balance {
    /// As the camera thought.
    #[default]
    Camera,
    /// Worked out from the photo.
    Auto(White),
    Daylight,
    Cloudy,
    Shade,
    Lamp,
    Tube,
    /// Somebody showed what's grey.
    Spot(White),
}

/// How a RAW photo is developed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Develop {
    pub balance: Balance,
    /// 0 to 1: how much of the noise goes, and of the specks of colour.
    pub noise: f32,
    pub colour_noise: f32,
    /// What the lens bent, darkened, and fringed is put right.
    pub lens: bool,
    /// It's saved with 16 bits a colour, as a PNG.
    pub deep: bool,
}

impl Default for Develop {
    fn default() -> Self {
        Develop {
            balance: Balance::Camera,
            noise: 0.0,
            colour_noise: 0.9,
            lens: true,
            deep: false,
        }
    }
}

/// Can RAW photos be developed on this PC?
pub fn there() -> bool {
    sensor::there()
}

fn lenses() -> Option<&'static lens::List> {
    static LIST: OnceLock<Option<lens::List>> = OnceLock::new();
    LIST.get_or_init(|| lens::List::read(include_bytes!("../../../data/lenses.ddp")))
        .as_ref()
}

/// From the sensor's numbers to light and back, the same for a small picture and the whole one.
#[derive(Debug, Clone)]
struct Way {
    /// From the camera's colours to sRGB's.
    matrix: [[f32; 3]; 3],
    as_shot: White,
    curve: Curve,
    /// The most each colour can be.
    full: [f32; 3],
    /// The number that's the sensor's white: where the first colour of something grey is full.
    white: f32,
}

/// A RAW photo that was read: what the sensor saw, with the light that was too bright brought back.
pub struct Photo {
    seen: Straight,
    way: Arc<Way>,
    lens: Option<lens::Lens>,
    /// How big this is against the whole photo.
    scale: f32,
    /// The camera's own picture, whose shape it gets.
    shape: Option<(u32, u32)>,
    whole: (usize, usize),
}

/// A photo whose noise and lens are done with: what's left is the light.
pub struct Ready {
    w: usize,
    h: usize,
    px: Vec<[u16; 3]>,
    way: Arc<Way>,
    /// Where the lens was put right: how much lighter that made a place.
    corners: Option<Arc<lens::Corners>>,
    /// The dots that were put in afterwards, if any: no lens ever darkened them.
    put: Vec<bool>,
}

fn of(m: &[[f32; 3]; 3], p: [f32; 3]) -> [f32; 3] {
    m.map(|r| r[0] * p[0] + r[1] * p[1] + r[2] * p[2])
}

fn times(a: &[[f32; 3]; 3], b: &[[f32; 3]; 3]) -> [[f32; 3]; 3] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

fn inverse(m: &[[f32; 3]; 3]) -> Option<[[f32; 3]; 3]> {
    let m = m.map(|r| r.map(f64::from));
    let part = |r: usize, c: usize| {
        let (a, b, x, y) = ((r + 1) % 3, (r + 2) % 3, (c + 1) % 3, (c + 2) % 3);
        m[a][x] * m[b][y] - m[a][y] * m[b][x]
    };
    let d: f64 = (0..3).map(|c| m[0][c] * part(0, c)).sum();
    (d.abs() > 1e-9)
        .then(|| std::array::from_fn(|i| std::array::from_fn(|j| (part(j, i) / d) as f32)))
}

/// What's left when a picture of this size gets the shape of `like`: nothing is cut when it's about the same, or wholly
/// another one (a camera can be told to crop its own picture).
fn cut((w, h): (usize, usize), like: Option<(u32, u32)>) -> (usize, usize) {
    let Some((lw, lh)) = like.filter(|l| l.0 > 0 && l.1 > 0) else {
        return (w, h);
    };
    let to = f64::from(lw) / f64::from(lh);
    let by = (w as f64 / h as f64) / to;
    if (by - 1.0).abs() > 0.03 {
        (w, h)
    } else if by > 1.0 {
        (((h as f64 * to).round() as usize).clamp(1, w), h)
    } else {
        (w, ((w as f64 / to).round() as usize).clamp(1, h))
    }
}

/// Without its noise and put right, a photo needs about this much more for each of its dots, in bytes.
const ROOM: u64 = 52;

/// Is there memory for so many dots? (Not known: it's tried.)
fn room_for(dots: usize, free: Option<u64>) -> bool {
    free.is_none_or(|f| dots as u64 * ROOM <= f)
}

impl Photo {
    /// All of it, to be finished: not without the memory for that. A system that runs out of it ends Photos,
    /// and what was being done to the photo would be gone.
    pub fn whole(path: &Path) -> Result<Self, String> {
        let all = Self::open(path, None).ok_or(tr!("This photo can't be read."))?;
        match room_for(all.seen.px.len(), crate::desktop::free_memory()) {
            true => Ok(all),
            false => Err(tr!(
                "There isn't enough free memory for a photo this big. Close some other programs, then try again."
            )),
        }
    }

    /// `side`: small, with no side longer than that. None: all of it.
    pub fn open(path: &Path, side: Option<usize>) -> Option<Self> {
        Self::open_noted(super::tried::notes(), path, side)
    }

    fn open_noted(notes: &Notes, path: &Path, side: Option<usize>) -> Option<Self> {
        let file = std::fs::read(path).ok()?;
        // (let go of before `quick`, which has one of its own)
        let trying = notes.begin(path)?;
        let mut s = Sensor::open(&file)?;
        let (mut seen, whole) = match side {
            Some(side) => s.small(side)?,
            None => {
                let all = s.all()?;
                let size = (all.w, all.h);
                (all, size)
            }
        };
        let matrix = s.matrix;
        let white = std::array::from_fn(|i| s.white[i] / s.daylight[i]);
        drop(s);
        drop(trying);
        drop(file);
        highlights::bring_back(&mut seen);
        let least = seen.full.iter().copied().fold(1.0f32, f32::min);
        let mut way = Way {
            matrix,
            as_shot: balance::as_shot(matrix, white),
            curve: Curve::usual(),
            full: seen.full,
            white: least.max(1e-3),
        };
        let camera = super::raw::quick(path).map(|j| {
            let size = (j.width(), j.height());
            (size, j.thumbnail(1000, 1000).into_rgb8())
        });
        if let Some((_, j)) = &camera {
            // (the same numbers from the small picture and from the whole one)
            let small;
            let mine = if seen.w.max(seen.h) > 1920 {
                small = seen.clone().smaller(1920);
                &small
            } else {
                &seen
            };
            let light: Vec<[f32; 3]> = mine.px.iter().map(|p| way.light(*p)).collect();
            let jpeg: Vec<[u8; 3]> = j.pixels().map(|p| p.0).collect();
            let size = (j.width() as usize, j.height() as usize);
            let (mine, jpeg) = ((mine.w, mine.h, &light[..]), (size.0, size.1, &jpeg[..]));
            way.curve =
                curve::like_camera(mine, jpeg).unwrap_or_else(|| curve::as_bright(mine, jpeg));
        }
        let lens = super::metadata::from_path(path).ok().and_then(|m| {
            lenses()?.find(&lens::Taken {
                maker: m.make.as_deref().unwrap_or_default(),
                model: m.model.as_deref().unwrap_or_default(),
                lens: m.lens.as_deref().unwrap_or_default(),
                focal: m.focal_length? as f32,
                aperture: m.f_number.unwrap_or(0.0) as f32,
            })
        });
        Some(Photo {
            scale: seen.w as f32 / whole.0.max(1) as f32,
            seen,
            way: Arc::new(way),
            lens,
            shape: camera.map(|c| c.0),
            whole,
        })
    }

    /// How big the whole photo is.
    pub fn size(&self) -> (u32, u32) {
        let (w, h) = cut(self.whole, self.shape);
        (w as u32, h as u32)
    }

    /// The lens it was taken with, when what it does to a picture is known.
    pub fn lens(&self) -> Option<&str> {
        self.lens.as_ref().map(|l| l.name.as_str())
    }

    /// Light and colour that suit it, as its own sliders mean them. (The white isn't touched: it has choices of its own.)
    pub fn improved(&self, how: &Develop) -> Light {
        // (a few of its dots say enough)
        let (w, h) = (self.seen.w, self.seen.h);
        let by = (w.max(h) / 480).max(1);
        let px = (0..h)
            .step_by(by)
            .flat_map(|y| self.seen.px[y * w..][..w].iter().step_by(by).copied())
            .collect();
        let small = Photo {
            seen: Straight {
                w: w.div_ceil(by),
                h: h.div_ceil(by),
                px,
                full: self.seen.full,
            },
            way: self.way.clone(),
            lens: self.lens.clone(),
            scale: self.scale / by as f32,
            ..*self
        };
        let r = small.ready(&Develop {
            noise: 0.0,
            colour_noise: 0.0,
            ..*how
        });
        let shown = |l: &Light| to_rgba8(&r.light(how.balance, l));
        let burnt = |img: &RgbaImage| {
            img.pixels()
                .filter(|p| p.0[..3].iter().any(|v| *v >= 252))
                .count()
        };
        let now = shown(&Light::default());
        let mut to = edit::auto(&now);
        (to.warmth, to.tint) = (0.0, 0.0);
        // (as many stops as it means for a picture)
        let (mut low, mut high) = (0.0, to.exposure);
        for _ in 0..12 {
            let mid = (low + high) / 2.0;
            if stops(mid) < to.exposure * 1.8 {
                low = mid;
            } else {
                high = mid;
            }
        }
        to.exposure = (low * 100.0).round() / 100.0;
        // (bright parts have no end to run into here, as a picture's do: no more of them may burn out)
        let most = burnt(&now) + r.px.len() / 100;
        while to.exposure > 0.0 && burnt(&shown(&to)) > most {
            to.exposure = if to.exposure < 0.04 {
                0.0
            } else {
                (to.exposure * 70.0).floor() / 100.0
            };
        }
        to
    }

    /// Without its noise, and with the lens put right, if that's what `how` says.
    pub fn ready(&self, how: &Develop) -> Ready {
        let (w, h) = (self.seen.w, self.seen.h);
        let mut way = self.way.clone();
        let mut px = self.seen.px.clone();
        noise::quieter(
            w,
            h,
            &mut px,
            self.scale,
            [1.0; 3],
            how.colour_noise,
            how.noise,
        );
        let kept = cut((w, h), self.shape);
        let mut corners = None;
        if let Some(l) = self.lens.as_ref().filter(|_| how.lens) {
            corners = l.corners((w, h), kept).map(Arc::new);
            let by;
            (px, by) = l.straighten(w, h, &px);
            // (all of it is darker by that, to have room for brighter corners: so is what's white, and what's full)
            if by != 1.0 {
                way = Arc::new(Way {
                    full: way.full.map(|v| v * by),
                    white: way.white * by,
                    ..(*way).clone()
                });
            }
        }
        let full = way.full;
        let s = Straight { w, h, px, full }.middle(kept);
        Ready {
            w: s.w,
            h: s.h,
            px: s.px,
            way,
            corners,
            put: Vec::new(),
        }
    }
}

/// The colours of a light that's too bright for the screen: a strong one stays itself and gets a little darker, a pale one
/// goes over to white. `y`: how bright it is. (LightCraft's `gamut_fit_to`, `crates/pipeline/src/finish.rs`.)
fn fitted(c: [f32; 3], y: f32) -> [f32; 3] {
    let y = y.clamp(0.0, 1.0);
    let low = c
        .iter()
        .filter(|v| **v < 0.0)
        .fold(1.0f32, |m, v| m.min(y / (y - v).max(1e-9)));
    let c = c.map(|v| y + (v - y) * low);
    let most = c[0].max(c[1]).max(c[2]);
    if most <= 1.0 {
        return c;
    }
    let t = ((most - 1.0) / (most - y).max(1e-6)).clamp(0.0, 1.0);
    let pale = c.map(|v| v + (y - v) * t);
    let dark = luma(c) / most;
    let strong = step(0.5, 0.9, (most - c[0].min(c[1]).min(c[2])) / most);
    let (lost, most_lost) = (y - dark, 0.3 * y);
    let share = if lost > 1e-6 && most_lost > 1e-9 {
        most_lost / lost.hypot(most_lost) * strong
    } else {
        0.0
    };
    std::array::from_fn(|i| lerp(pale[i], c[i] / most, share))
}

impl Way {
    fn light(&self, p: [u16; 3]) -> [f32; 3] {
        of(&self.matrix, p.map(|v| f32::from(v) / 65535.0 / self.white))
    }

    /// The camera's colours to sRGB's, when `white` is white.
    fn matrix_for(&self, white: White) -> [[f32; 3]; 3] {
        let m = balance::matrix_for(self.matrix, self.as_shot, white);
        times(&self.matrix, &m)
    }

    fn white_of(&self, balance: Balance, light: &Light) -> White {
        let w = match balance {
            Balance::Camera => self.as_shot,
            Balance::Auto(w) | Balance::Spot(w) => w,
            Balance::Daylight => balance::DAYLIGHT,
            Balance::Cloudy => balance::CLOUDY,
            Balance::Shade => balance::SHADE,
            Balance::Lamp => balance::LAMP,
            Balance::Tube => balance::TUBE,
        };
        if light.warmth == 0.0 && light.tint == 0.0 {
            return w;
        }
        White {
            // (even steps for the eye are even steps of 1 through the temperature)
            temp: 1e6 / (1e6 / w.temp - light.warmth * 100.0).max(20.0),
            tint: w.tint + light.tint * 60.0,
        }
    }
}

/// How the contrast moves what's shown, and nothing else: black, middle grey, and white stay. (craft-libs'
/// `ToneMap::display`.)
fn contrast(v: f32, much: f32) -> f32 {
    if much == 0.0 {
        return v;
    }
    let p = v.clamp(0.0, 1.0).powf(1.0 / 2.2);
    let grey = 0.18f32.powf(1.0 / 2.2);
    let p = p + much * 0.45 * (p - grey) * (1.0 - (2.0 * p - 1.0).powi(2));
    p.clamp(0.0, 1.0).powf(2.2)
}

/// How many stops the slider means: fine steps near the middle, a lot at its ends.
fn stops(exposure: f32) -> f32 {
    exposure * (1.8 + 1.7 * exposure * exposure)
}

/// From light to the file's 16 bits, looked up.
fn table() -> &'static [u16] {
    static TABLE: OnceLock<Vec<u16>> = OnceLock::new();
    TABLE.get_or_init(|| {
        (0..=65535u32)
            .map(|i| (encode((i as f32 / 65535.0).powi(2)) * 65535.0).round() as u16)
            .collect()
    })
}

impl Ready {
    /// As the camera's own picture has it, for what works on a picture: the eraser, the sky, who is in front.
    pub fn plain(&self) -> RgbaImage {
        let deep = self.light(Balance::Camera, &Light::default());
        to_rgba8(&deep)
    }

    /// What was changed in the plain picture becomes light as if the sensor had seen it, so that everything else
    /// is done to it as well.
    fn with(&self, plain: &RgbaImage, changed: &RgbaImage) -> Ready {
        let mut made = Ready {
            px: self.px.clone(),
            way: self.way.clone(),
            corners: self.corners.clone(),
            put: Vec::new(),
            ..*self
        };
        let size = (self.w as u32, self.h as u32);
        let Some(back) = inverse(&self.way.matrix) else {
            return made;
        };
        if plain.dimensions() != size || changed.dimensions() != size {
            return made;
        }
        let (way, w) = (&self.way, self.w);
        let most = way.full.iter().copied().fold(0.0, f32::max);
        let (old, new) = (plain.as_raw(), changed.as_raw());
        if made.corners.is_some() {
            let dots = old.as_chunks::<4>().0.iter().zip(new.as_chunks::<4>().0);
            made.put = dots.map(|(a, b)| a[..3] != b[..3]).collect();
        }
        rows::each(&mut made.px, w, |y, row| {
            for (x, p) in row.iter_mut().enumerate() {
                let at = (y * w + x) * 4;
                if old[at..at + 3] == new[at..at + 3] {
                    continue;
                }
                let c: [f32; 3] = std::array::from_fn(|i| decode(f32::from(new[at + i]) / 255.0));
                let l = luma(c);
                let was = way.curve.back(l.min(0.996));
                let k = if l > 1e-6 { was / l } else { 1.0 };
                let light = c.map(|v| (l + (v - l) / way.curve.colour) * k);
                // (white is as full as what was too bright around it: the screen can't say how bright it was)
                let least = new[at].min(new[at + 1]).min(new[at + 2]);
                let all = step(246.0, 253.0, f32::from(least));
                *p = of(&back, light).map(|v| {
                    let v = lerp(v * way.white, most, all);
                    (v * 65535.0).round().clamp(0.0, 65535.0) as u16
                });
            }
        });
        made
    }

    /// Developed as `edit` says, with what it takes out or puts in. What's left to do is `edit.after_raw()`.
    pub fn developed(&self, edit: &Edit) -> Rgba16Image {
        let balance = edit.raw.unwrap_or_default().balance;
        if !edit.replaces() {
            return self.light(balance, &edit.light);
        }
        let plain = self.plain();
        let mut new = plain.clone();
        edit.replace(&mut new, true);
        self.with(&plain, &new).light(balance, &edit.light)
    }

    /// What's white in it, worked out from all of it.
    pub fn auto(&self) -> White {
        balance::auto(self.w, self.h, &self.px, self.way.matrix, self.way.as_shot)
    }

    /// Each colour here against the most it can be. What the lens darkened was made lighter without being too bright.
    fn part(&self, x: usize, y: usize) -> [f32; 3] {
        let p = self.px[y * self.w + x];
        let by =
            |k: f32| std::array::from_fn(|i| f32::from(p[i]) / 65535.0 / (self.way.full[i] * k));
        let all: [f32; 3] = by(1.0);
        match &self.corners {
            Some(c)
                if all.iter().any(|v| *v > 0.5) && self.put.get(y * self.w + x) != Some(&true) =>
            {
                by(c.at(x, y).max(1.0))
            }
            _ => all,
        }
    }

    /// What's white when this place (in parts of the width and the height) is grey.
    pub fn spot(&self, x: f32, y: f32) -> Option<White> {
        let at = |v: f32, n: usize| ((v.clamp(0.0, 1.0) * n as f32) as usize).min(n - 1);
        let (x, y) = (at(x, self.w), at(y, self.h));
        let mut some = Vec::new();
        for y in y.saturating_sub(2)..(y + 3).min(self.h) {
            for x in x.saturating_sub(2)..(x + 3).min(self.w) {
                if self.part(x, y).iter().any(|v| *v >= 0.99) {
                    return None;
                }
                some.push(self.px[y * self.w + x]);
            }
        }
        balance::picked(&some, self.way.white, self.way.matrix, self.way.as_shot)
    }

    /// The light and the white of `light`, in 16 bits and sRGB. The rest of it (saturation and so on) is for `Edit`.
    pub fn light(&self, balance: Balance, light: &Light) -> Rgba16Image {
        let (w, way) = (self.w, &*self.way);
        let white = way.white_of(balance, light);
        let chosen = way.matrix_for(white);
        let same = white == way.as_shot;
        let by = 1.0 / 65535.0 / way.white;
        let exposure = stops(light.exposure);
        let to_light = |x: usize, y: usize| {
            let v = self.px[y * w + x].map(|v| f32::from(v) * by);
            let c = of(&chosen, v);
            if same {
                return c;
            }
            // (where there was nothing but white, it's white in every light)
            let much = blown(self.part(x, y));
            if much <= 0.0 {
                return c;
            }
            let plain = of(&way.matrix, v);
            std::array::from_fn(|i| lerp(c[i], plain[i], much))
        };
        let around = (light.highlights != 0.0 || light.shadows != 0.0).then(|| {
            let luma = rows::made(w, self.h, |y, row: &mut [f32]| {
                for (x, to) in row.iter_mut().enumerate() {
                    *to = luma(to_light(x, y));
                }
            });
            tone::Around::new(w, self.h, &luma)
        });
        // (what's shown of which light, over its square root)
        const STEPS: usize = 8192;
        const MOST: f32 = 4.0;
        let shown: Vec<f32> = (0..=STEPS)
            .map(|i| {
                let l = (i as f32 / STEPS as f32).powi(2) * MOST;
                contrast(way.curve.apply(l), light.contrast)
            })
            .collect();
        let table = table();
        let colour = way.curve.colour;
        let mut out = vec![0u16; w * self.h * 4];
        rows::each(&mut out, w * 4, |y, row| {
            for (x, to) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let more = exposure
                    + around.as_ref().map_or(0.0, |a| {
                        a.stops(x, y, exposure, light.highlights, light.shadows)
                    });
                let gain = more.exp2();
                let c = to_light(x, y).map(|v| v * gain);
                let l = luma(c);
                let c = if l > 1e-7 {
                    let at = (l / MOST).min(1.0).sqrt() * STEPS as f32;
                    let i = (at as usize).min(STEPS - 1);
                    let to = lerp(shown[i], shown[i + 1], at - i as f32);
                    let k = to / l;
                    fitted(c.map(|v| (l + (v - l) * colour) * k), to)
                } else {
                    [0.0; 3]
                };
                for i in 0..3 {
                    to[i] = table[(c[i].clamp(0.0, 1.0).sqrt() * 65535.0 + 0.5) as usize];
                }
                to[3] = 65535;
            }
        });
        Rgba16Image::from_raw(w as u32, self.h as u32, out).unwrap_or_default()
    }
}

#[cfg(test)]
pub(super) mod tests;
