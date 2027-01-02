// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The light of an HDR photo: everything that's brighter than a screen's usual white. Ultra HDR
//! JPEGs (Android, and what iPhones share) and Apple's HEICs are an ordinary picture with a second
//! one that says how much brighter each part goes; HDR AVIFs, HEICs, and JPEG XLs hold the light itself.

use std::path::Path;

use image::{DynamicImage, RgbImage};

/// The usual white, in the units of PQ (nits). The desktop puts this at the screen's own white.
pub const WHITE: f32 = 203.0;

type M3 = [[f32; 3]; 3];

/// A photo's light: 10 bits a colour, PQ, BT.2020; packed as x2 r10 g10 b10.
#[derive(Debug)]
pub struct Light {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u32>,
    /// Its brightest, in times the usual white. (1: nothing is brighter, only its colours are
    /// more than usual.)
    pub most: f32,
}

/// How a gain map is meant, for red, green and blue. Times are powers of two.
#[derive(Debug, Clone, PartialEq)]
struct Gain {
    min: [f32; 3],
    max: [f32; 3],
    gamma: [f32; 3],
    /// Added before and taken off after.
    offset: [f32; 3],
    offset_after: [f32; 3],
    /// From this much room above white on, up to where all of it is used.
    room: (f32, f32),
}

/// The photo's light for a screen that goes `room` times brighter than its white; no side longer
/// than `most`. None: it isn't HDR, or it can't be read as such.
pub fn read(path: &Path, most: u32, room: f32) -> Option<Light> {
    // (a damaged file: no light, never the end of the thread)
    std::panic::catch_unwind(|| {
        let kind = super::metadata::hdr_kind(path)?;
        use super::metadata::Hdr;
        match kind {
            Hdr::GainMapJpeg => ultra_hdr(path, most, room),
            Hdr::GainMapHeic => apple(path, most, room),
            Hdr::PqHlg => itself(path, most),
        }
    })
    .unwrap_or_default()
}

/// The light of a photo with colours outside sRGB, for a screen that shows more of them: white
/// stays white, and nothing is brighter. `img` is in its own numbers, as its profile has them.
/// None: every colour in it is one that any screen has, or something shows through it.
pub fn wide(img: DynamicImage, icc: &[u8], most: u32) -> Option<Light> {
    std::panic::catch_unwind(|| {
        let linear = super::colours::curves(icc)?;
        let from = colorants(icc)?;
        let (to, plain) = (between(&from), times(&inverse(&SRGB), &from));
        let mut img = smaller(img, most);
        if img.color().has_alpha() {
            let i = img.into_rgba8();
            if i.pixels().any(|p| p.0[3] != 255) {
                return None;
            }
            img = DynamicImage::ImageRgba8(i);
        }
        let img = img.into_rgb8();
        let pq = Pq::new();
        let mut l = rows(img.width(), img.height(), |y, out| {
            let mut outside = 0f32;
            for (x, out) in out.iter_mut().enumerate() {
                let p = img.get_pixel(x as u32, y).0;
                let light = std::array::from_fn(|i| linear[i][usize::from(p[i])]);
                for v in times_m(&plain, light) {
                    outside = outside.max(-v).max(v - 1.0);
                }
                *out = pq.pack(times_m(&to, light));
            }
            outside
        });
        // (less than this is only rounding, and nobody would see it)
        let outside = std::mem::replace(&mut l.most, 1.0);
        (outside > 0.02).then_some(l)
    })
    .unwrap_or_default()
}

fn smaller(img: DynamicImage, most: u32) -> DynamicImage {
    if img.width().max(img.height()) > most {
        img.thumbnail(most, most)
    } else {
        img
    }
}

fn ultra_hdr(path: &Path, most: u32, room: f32) -> Option<Light> {
    use image::ImageDecoder;
    let bytes = std::fs::read(path).ok()?;
    let layer = super::save::gain_map(&bytes)?;
    let gain = gain_of(layer)?;
    let mut d = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&bytes)).ok()?;
    let turn = d.orientation().ok();
    let colours = d.icc_profile().ok().flatten();
    let mut img = smaller(DynamicImage::from_decoder(d).ok()?, most);
    let mut map = image::load_from_memory_with_format(layer, image::ImageFormat::Jpeg).ok()?;
    if let Some(t) = turn {
        img.apply_orientation(t);
        map.apply_orientation(t);
    }
    let to = to_2020(colours.as_deref());
    Some(brighten(
        &img.into_rgb8(),
        &map.into_rgb8(),
        &gain,
        room,
        to,
    ))
}

fn apple(path: &Path, most: u32, room: f32) -> Option<Light> {
    let (img, map, colours) = super::heif::with_gain_map(path)?;
    let most_room = apple_room(path)?;
    let img = smaller(DynamicImage::ImageRgba8(img), most).into_rgb8();
    // (Apple's own way: times 1 to `most_room`, straight, with the map written as video is)
    let mut map = DynamicImage::ImageRgba8(map).into_rgb8();
    let stops = most_room.log2();
    let table: [u8; 256] = std::array::from_fn(|v| {
        let v = v as f32 / 255.0;
        let g = if v < 0.081 {
            v / 4.5
        } else {
            ((v + 0.099) / 1.099).powf(1.0 / 0.45)
        };
        (((most_room - 1.0) * g + 1.0).log2() / stops * 255.0).round() as u8
    });
    for v in map.iter_mut() {
        *v = table[usize::from(*v)];
    }
    let gain = Gain {
        min: [0.0; 3],
        max: [stops; 3],
        gamma: [1.0; 3],
        offset: [0.0; 3],
        offset_after: [0.0; 3],
        room: (0.0, stops),
    };
    let to = to_2020(colours.as_deref());
    Some(brighten(&img, &map, &gain, room, to))
}

/// How much brighter than white an iPhone's photo goes: from two numbers in its maker's notes.
fn apple_room(path: &Path) -> Option<f32> {
    let f = std::fs::File::open(path).ok()?;
    let e = exif::Reader::new()
        .read_from_container(&mut std::io::BufReader::new(f))
        .ok()?;
    let note = e.get_field(exif::Tag::MakerNote, exif::In::PRIMARY)?;
    let exif::Value::Undefined(n, _) = &note.value else {
        return None;
    };
    apple_numbers(n)
}

fn apple_numbers(n: &[u8]) -> Option<f32> {
    if !n.starts_with(b"Apple iOS\0") || n.get(12..14) != Some(b"MM") {
        return None;
    }
    let short = |at: usize| Some(u16::from_be_bytes(n.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(i32::from_be_bytes(n.get(at..at + 4)?.try_into().ok()?));
    let number = |tag: u16| -> Option<f32> {
        for i in 0..usize::from(short(14)?) {
            let at = 16 + i * 12;
            if short(at)? == tag && short(at + 2)? == 10 {
                let to = usize::try_from(long(at + 8)?).ok()?;
                let (a, b) = (long(to)?, long(to.checked_add(4)?)?);
                return (b != 0).then_some(a as f32 / b as f32);
            }
        }
        None
    };
    let (a, b) = (number(0x21)?, number(0x30)?);
    let stops = match (a < 1.0, b <= 0.01) {
        (true, true) => -20.0 * b + 1.8,
        (true, false) => -0.101 * b + 1.601,
        (false, true) => -70.0 * b + 3.0,
        (false, false) => -0.303 * b + 2.303,
    };
    let room = stops.clamp(0.0, 4.0).exp2();
    (room > 1.01).then_some(room)
}

/// What a gain map's own notes say: Adobe's (in XMP), else the ISO standard's.
/// What in a brightness layer means "as bright as the photo itself": for what's painted over it.
pub(super) fn no_gain(layer: &[u8]) -> Option<[u8; 3]> {
    let g = gain_of(layer)?;
    Some(std::array::from_fn(|c| {
        let (min, max) = (g.min[c], g.max[c]);
        if max <= min {
            return 0;
        }
        let part = ((0.0 - min) / (max - min)).clamp(0.0, 1.0);
        (part.powf(g.gamma[c]) * 255.0).round() as u8
    }))
}

fn gain_of(layer: &[u8]) -> Option<Gain> {
    let (parts, _) = super::save::parts(layer);
    let xmp = parts
        .iter()
        .filter(|(k, _)| *k == 0xe1)
        .find_map(|(_, d)| gain_in_xmp(&String::from_utf8_lossy(d)));
    let g = xmp.or_else(|| {
        parts
            .iter()
            .filter(|(k, _)| *k == 0xe2)
            .find_map(|(_, d)| gain_in_iso(d.strip_prefix(super::save::ISO_HDR)?))
    })?;
    let all = [g.min, g.max, g.gamma, g.offset, g.offset_after];
    let fine = all
        .iter()
        .flatten()
        .all(|v| v.is_finite() && v.abs() < 64.0)
        && g.gamma.iter().all(|v| *v > 0.01)
        && (0.0..64.0).contains(&g.room.0)
        && g.room.1.is_finite()
        && g.room.1 > g.room.0;
    fine.then_some(g)
}

fn gain_in_xmp(x: &str) -> Option<Gain> {
    let text = |name: &str| -> Option<&str> {
        let at = x.find(&format!("hdrgm:{name}"))? + 6 + name.len();
        let rest = x[at..].trim_start();
        if let Some(r) = rest.strip_prefix('=') {
            let r = r.trim_start();
            let mark = r.chars().next().filter(|c| matches!(c, '"' | '\''))?;
            return r[1..].split(mark).next();
        }
        rest.strip_prefix('>')?
            .split(&format!("</hdrgm:{name}"))
            .next()
    };
    // (one number, or a list of three: red, green, blue)
    let three = |name: &str, other: f32| -> Option<[f32; 3]> {
        let Some(t) = text(name) else {
            return Some([other; 3]);
        };
        let all: Vec<f32> = if t.contains("<rdf:li") {
            t.split("<rdf:li")
                .skip(1)
                .filter_map(|p| p.split_once('>')?.1.split('<').next()?.trim().parse().ok())
                .collect()
        } else {
            vec![t.trim().parse().ok()?]
        };
        match all[..] {
            [a] => Some([a; 3]),
            [a, b, c] => Some([a, b, c]),
            _ => None,
        }
    };
    if text("BaseRenditionIsHDR").is_some_and(|t| t.trim().eq_ignore_ascii_case("true")) {
        return None;
    }
    text("GainMapMax")?;
    let max = three("GainMapMax", 1.0)?;
    Some(Gain {
        min: three("GainMapMin", 0.0)?,
        max,
        gamma: three("Gamma", 1.0)?,
        offset: three("OffsetSDR", 1.0 / 64.0)?,
        offset_after: three("OffsetHDR", 1.0 / 64.0)?,
        room: (
            three("HDRCapacityMin", 0.0)?[0],
            three("HDRCapacityMax", max[0].max(max[1]).max(max[2]))?[0],
        ),
    })
}

fn gain_in_iso(d: &[u8]) -> Option<Gain> {
    let mut at = 0;
    let mut four = || {
        let v = u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        Some(v)
    };
    // (the oldest reader that can: 0; and who wrote it)
    if four()? >> 16 != 0 {
        return None;
    }
    let flags = *d.get(4)?;
    // (4: the picture itself is the bright one)
    if flags & 4 != 0 {
        return None;
    }
    at = 5;
    let mut four = || {
        let v = u32::from_be_bytes(d.get(at..at + 4)?.try_into().ok()?);
        at += 4;
        Some(v)
    };
    let shared = if flags & 8 != 0 { Some(four()?) } else { None };
    let mut number = |signed: bool| -> Option<f32> {
        let n = four()?;
        let below = match shared {
            Some(s) => s,
            None => four()?,
        };
        let n = if signed { n as i32 as f32 } else { n as f32 };
        (below != 0).then_some(n / below as f32)
    };
    let room = (number(false)?, number(false)?);
    let mut g = Gain {
        min: [0.0; 3],
        max: [0.0; 3],
        gamma: [1.0; 3],
        offset: [0.0; 3],
        offset_after: [0.0; 3],
        room,
    };
    let channels = if flags & 0x80 != 0 { 3 } else { 1 };
    for c in 0..channels {
        g.min[c] = number(true)?;
        g.max[c] = number(true)?;
        g.gamma[c] = number(false)?;
        g.offset[c] = number(true)?;
        g.offset_after[c] = number(true)?;
    }
    if channels == 1 {
        for v in [
            &mut g.min,
            &mut g.max,
            &mut g.gamma,
            &mut g.offset,
            &mut g.offset_after,
        ] {
            *v = [v[0]; 3];
        }
    }
    Some(g)
}

/// Fills `out` row by row on a few threads; gives the most any of them met.
fn rows(w: u32, h: u32, row: impl Fn(u32, &mut [u32]) -> f32 + Sync) -> Light {
    let mut pixels = vec![0u32; w as usize * h as usize];
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6));
    let some = (h as usize).div_ceil(threads).max(1);
    let most = std::thread::scope(|s| {
        let all: Vec<_> = pixels
            .chunks_mut(some * w as usize)
            .enumerate()
            .map(|(n, part)| {
                let row = &row;
                s.spawn(move || {
                    let mut most = 0f32;
                    for (i, r) in part.chunks_mut(w as usize).enumerate() {
                        most = most.max(row((n * some + i) as u32, r));
                    }
                    most
                })
            })
            .collect();
        all.into_iter()
            .map(|t| t.join().unwrap_or_default())
            .fold(0f32, f32::max)
    });
    Light { w, h, pixels, most }
}

fn brighten(img: &RgbImage, map: &RgbImage, g: &Gain, room: f32, to: M3) -> Light {
    let used = ((room.max(1.0).log2() - g.room.0) / (g.room.1 - g.room.0)).clamp(0.0, 1.0);
    let linear: [f32; 256] = std::array::from_fn(|v| from_srgb(v as f32 / 255.0));
    let times: [Vec<f32>; 3] = std::array::from_fn(|c| {
        (0..=1023)
            .map(|v| {
                let v = (v as f32 / 1023.0).powf(1.0 / g.gamma[c]);
                ((g.min[c] + (g.max[c] - g.min[c]) * v) * used).exp2()
            })
            .collect()
    });
    let (w, h) = img.dimensions();
    let (mw, mh) = map.dimensions();
    let pq = Pq::new();
    rows(w, h, |y, out| {
        let mut most = 0f32;
        let fy = ((y as f32 + 0.5) / h as f32 * mh as f32 - 0.5).clamp(0.0, mh as f32 - 1.0);
        let (y0, ty) = (fy as u32, fy.fract());
        let y1 = (y0 + 1).min(mh - 1);
        for (x, out) in out.iter_mut().enumerate() {
            let fx = ((x as f32 + 0.5) / w as f32 * mw as f32 - 0.5).clamp(0.0, mw as f32 - 1.0);
            let (x0, tx) = (fx as u32, fx.fract());
            let x1 = (x0 + 1).min(mw - 1);
            let corner = |x, y| map.get_pixel(x, y).0;
            let (a, b, c, d) = (
                corner(x0, y0),
                corner(x1, y0),
                corner(x0, y1),
                corner(x1, y1),
            );
            let p = img.get_pixel(x as u32, y).0;
            let light = std::array::from_fn(|i| {
                let top = f32::from(a[i]) * (1.0 - tx) + f32::from(b[i]) * tx;
                let low = f32::from(c[i]) * (1.0 - tx) + f32::from(d[i]) * tx;
                let v = (top * (1.0 - ty) + low * ty) * (1023.0 / 255.0);
                let k = times[i][(v + 0.5) as usize & 1023];
                // (at no use of the map at all, the photo is just itself)
                (linear[usize::from(p[i])] + g.offset[i] * used) * k - g.offset_after[i] * used
            });
            let light = times_m(&to, light);
            most = most.max(light[0]).max(light[1]).max(light[2]);
            *out = pq.pack(light);
        }
        most
    })
}

fn itself(path: &Path, most: u32) -> Option<Light> {
    let deep = if super::jxl::is(path) {
        super::jxl::deep(path)?
    } else {
        super::heif::deep(path)?
    };
    let (w, h) = (deep.w, deep.h);
    let to = match deep.primaries {
        9 => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        12 => between(&P3),
        _ => between(&SRGB),
    };
    let top = ((1u32 << deep.bits) - 1) as f32;
    let hlg = deep.transfer == 18;
    let table: Vec<f32> = (0..1usize << deep.bits)
        .map(|v| {
            let v = v as f32 / top;
            if hlg {
                hlg_scene(v)
            } else {
                pq_nits(v) / WHITE
            }
        })
        .collect();
    // (made smaller by whole steps, each the middle of its pixels, in light)
    let step = (w.max(h)).div_ceil(most.max(1)).max(1);
    let (nw, nh) = ((w / step).max(1), (h / step).max(1));
    let pq = Pq::new();
    Some(rows(nw, nh, |y, out| {
        let mut brightest = 0f32;
        for (x, out) in out.iter_mut().enumerate() {
            let mut sum = [0f32; 3];
            let mut n = 0f32;
            for dy in 0..step.min(h) {
                for dx in 0..step.min(w) {
                    let i =
                        ((y * step + dy) as usize * w as usize + x * step as usize + dx as usize)
                            * 3;
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += table[usize::from(deep.pixels[i + c]).min(table.len() - 1)];
                    }
                    n += 1.0;
                }
            }
            let mut light = sum.map(|v| v / n);
            if hlg {
                // (what was filmed, made into what a 1000-nit screen shows)
                let y = 0.2627 * light[0] + 0.678 * light[1] + 0.0593 * light[2];
                let k = 1000.0 / WHITE * y.max(1e-6).powf(0.2);
                light = light.map(|v| v * k);
            }
            let light = times_m(&to, light);
            brightest = brightest.max(light[0]).max(light[1]).max(light[2]);
            *out = pq.pack(light);
        }
        brightest
    }))
}

fn from_srgb(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn hlg_scene(v: f32) -> f32 {
    if v <= 0.5 {
        v * v / 3.0
    } else {
        (((v - 0.559_910_7) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
    }
}

const PQ: (f32, f32, f32, f32, f32) = (0.159_301_76, 78.843_75, 0.835_937_5, 18.851_563, 18.6875);

fn pq_nits(v: f32) -> f32 {
    let p = v.powf(1.0 / PQ.1);
    ((p - PQ.2).max(0.0) / (PQ.3 - PQ.4 * p)).powf(1.0 / PQ.0) * 10_000.0
}

fn pq_of(nits: f32) -> f32 {
    let p = (nits / 10_000.0).clamp(0.0, 1.0).powf(PQ.0);
    ((PQ.2 + PQ.3 * p) / (1.0 + PQ.4 * p)).powf(PQ.1)
}

/// Light to PQ through a table (working it out each time takes most of the time). Its steps are
/// even in the light's square root, which is about how PQ's own go in the dark.
struct Pq(Vec<u16>);

impl Pq {
    const STEPS: f32 = 65_535.0;
    const TOP: f32 = 10_000.0 / WHITE;

    fn new() -> Self {
        Pq((0..=Self::STEPS as u32)
            .map(|i| {
                let v = i as f32 / Self::STEPS;
                (pq_of(v * v * 10_000.0) * 1023.0).round() as u16
            })
            .collect())
    }

    fn pack(&self, light: [f32; 3]) -> u32 {
        let [r, g, b] = light.map(|v| {
            // (NaN and below nothing: 0)
            let v = (v.max(0.0) / Self::TOP).min(1.0).sqrt();
            u32::from(self.0[(v * Self::STEPS + 0.5) as usize])
        });
        3 << 30 | r << 20 | g << 10 | b
    }
}

/// Red, green and blue in XYZ, as colour profiles have it (white is D50).
const SRGB: M3 = [
    [0.436_074_7, 0.385_064_9, 0.143_080_4],
    [0.222_504_5, 0.716_878_6, 0.060_616_9],
    [0.013_932_2, 0.097_104_5, 0.714_173_3],
];
const P3: M3 = [
    [0.515_102, 0.291_965, 0.157_153],
    [0.241_182, 0.692_236, 0.066_581_9],
    [-0.001_049_41, 0.041_881_8, 0.784_378],
];
const BT2020: M3 = [
    [0.673_424_1, 0.165_641_1, 0.125_128_6],
    [0.279_017_7, 0.675_340_2, 0.045_637_7],
    [-0.001_93, 0.029_978_4, 0.797_333],
];

fn times_m(m: &M3, v: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|r| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2])
}

fn inverse(m: &M3) -> M3 {
    let c = |a: usize, b: usize| {
        let (r, s) = ((a + 1) % 3, (a + 2) % 3);
        let (t, u) = ((b + 1) % 3, (b + 2) % 3);
        m[r][t] * m[s][u] - m[r][u] * m[s][t]
    };
    let d = m[0][0] * c(0, 0) + m[0][1] * c(0, 1) + m[0][2] * c(0, 2);
    std::array::from_fn(|r| std::array::from_fn(|k| c(k, r) / d))
}

/// From colours whose red, green and blue are these to BT.2020's.
fn between(from: &M3) -> M3 {
    times(&inverse(&BT2020), from)
}

fn times(a: &M3, b: &M3) -> M3 {
    std::array::from_fn(|r| std::array::from_fn(|c| (0..3).map(|k| a[r][k] * b[k][c]).sum()))
}

/// The same, from a photo's colour profile (sRGB where it has none, or one of another kind).
fn to_2020(profile: Option<&[u8]>) -> M3 {
    between(&profile.and_then(colorants).unwrap_or(SRGB))
}

fn colorants(p: &[u8]) -> Option<M3> {
    let long = |at: usize| Some(u32::from_be_bytes(p.get(at..at + 4)?.try_into().ok()?));
    let count = long(128)?.min(100) as usize;
    let of = |name: &[u8]| -> Option<[f32; 3]> {
        let e = (0..count)
            .map(|i| 132 + i * 12)
            .find(|e| p.get(*e..e + 4) == Some(name))?;
        let at = long(e + 4)? as usize;
        let v = |i: usize| Some(long(at.checked_add(8 + i * 4)?)? as i32 as f32 / 65536.0);
        Some([v(0)?, v(1)?, v(2)?])
    };
    let (r, g, b) = (of(b"rXYZ")?, of(b"gXYZ")?, of(b"bXYZ")?);
    let m: M3 = std::array::from_fn(|i| [r[i], g[i], b[i]]);
    // (their sum is white: anything else isn't a profile to trust)
    let white: f32 = m[1].iter().sum();
    ((white - 1.0).abs() < 0.03).then_some(m)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn nits(p: u32) -> [f32; 3] {
        [p >> 20, p >> 10, p].map(|v| pq_nits((v & 1023) as f32 / 1023.0))
    }

    fn near(a: [f32; 3], b: f32, by: f32) -> bool {
        a.iter().all(|v| (v / b - 1.0).abs() < by)
    }

    fn plain(max: f32) -> Gain {
        Gain {
            min: [0.0; 3],
            max: [max; 3],
            gamma: [1.0; 3],
            offset: [0.0; 3],
            offset_after: [0.0; 3],
            room: (0.0, max),
        }
    }

    #[test]
    fn white_stays_white_and_the_sun_gets_brighter() {
        let img = RgbImage::from_pixel(8, 4, image::Rgb([255; 3]));
        // left: as it is, right: as bright as it goes (8 times)
        let map = RgbImage::from_fn(2, 1, |x, _| image::Rgb([if x == 0 { 0 } else { 255 }; 3]));
        let l = brighten(&img, &map, &plain(3.0), 8.0, between(&SRGB));
        assert_eq!((l.w, l.h, l.pixels.len()), (8, 4, 32));
        assert!(
            near(nits(l.pixels[0]), WHITE, 0.02),
            "{:?}",
            nits(l.pixels[0])
        );
        assert!(near(nits(l.pixels[7]), WHITE * 8.0, 0.02));
        assert!((l.most - 8.0).abs() < 0.1);
        // a screen with half as many steps above white, and one with none
        let l = brighten(&img, &map, &plain(3.0), 2f32.powf(1.5), between(&SRGB));
        assert!(near(nits(l.pixels[7]), WHITE * 2f32.powf(1.5), 0.02));
        let l = brighten(&img, &map, &plain(3.0), 1.0, between(&SRGB));
        assert!(near(nits(l.pixels[7]), WHITE, 0.02));
    }

    #[test]
    fn colours_a_plain_screen_lacks_come_out_as_they_were_meant() {
        let p3 = crate::engine::colours::p3().unwrap();
        let of = |c: [u8; 3]| {
            let mut i = RgbImage::from_pixel(6, 4, image::Rgb([255; 3]));
            i.put_pixel(5, 3, image::Rgb(c));
            wide(DynamicImage::ImageRgb8(i), &p3, 100)
        };
        let l = of([255, 0, 0]).unwrap();
        assert_eq!((l.w, l.h, l.most), (6, 4, 1.0));
        // white is the usual white, and the red is P3's own (in BT.2020, as the standards have it)
        assert!(near(nits(l.pixels[0]), WHITE, 0.02));
        let red = nits(l.pixels[23]).map(|v| v / WHITE);
        for (a, b) in red.iter().zip([0.7538, 0.0457, 0.0]) {
            assert!((a - b).abs() < 0.01, "{red:?}");
        }
        // nothing a plain screen lacks, or not known: the ordinary photo is right already
        assert!(of([200, 100, 100]).is_none());
        let srgb = moxcms::ColorProfile::new_srgb().encode().unwrap();
        let i = DynamicImage::ImageRgb8(RgbImage::from_pixel(2, 2, image::Rgb([255, 0, 0])));
        assert!(wide(i.clone(), &srgb, 100).is_none());
        assert!(wide(i, b"what", 100).is_none());
        // (what's behind it would be hidden)
        let clear = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 254]));
        assert!(wide(DynamicImage::ImageRgba8(clear), &p3, 100).is_none());
        // (another kind of curve: Adobe's, whose green is far outside)
        let adobe = moxcms::ColorProfile::new_adobe_rgb().encode().unwrap();
        let i = DynamicImage::ImageRgb8(RgbImage::from_fn(300, 200, |x, _| {
            image::Rgb(if x < 150 { [0, 255, 0] } else { [128; 3] })
        }));
        let l = wide(i, &adobe, 100).unwrap();
        assert_eq!((l.w, l.h), (100, 67));
        assert!(near(
            nits(l.pixels[99]),
            WHITE * (128f32 / 255.0).powf(2.2),
            0.03
        ));
    }

    #[test]
    fn colours_stay_themselves() {
        let id = between(&BT2020);
        for (r, row) in id.iter().enumerate() {
            for (c, v) in row.iter().enumerate() {
                assert!((v - f32::from(u8::from(r == c))).abs() < 1e-3);
            }
        }
        // sRGB's red in BT.2020, as the standards have it
        let red = times_m(&between(&SRGB), [1.0, 0.0, 0.0]);
        for (a, b) in red.iter().zip([0.6274, 0.0691, 0.0164]) {
            assert!((a - b).abs() < 2e-3, "{red:?}");
        }
        for v in [0.0, 0.1, 1.0, 100.0, 203.0, 4000.0, 10_000.0] {
            assert!((pq_nits(pq_of(v)) - v).abs() < 0.02 + v * 0.01);
        }
        assert!((pq_of(100.0) - 0.508).abs() < 0.001);
        // (reference white in HLG is at 75 %)
        let l = hlg_scene(0.75);
        assert!((1000.0 * l.powf(1.2) - WHITE).abs() < 2.0);
    }

    #[test]
    fn reads_what_the_notes_say() {
        let one = gain_in_xmp(
            r#"<rdf:Description hdrgm:Version="1.0" hdrgm:GainMapMin="-0.5" hdrgm:GainMapMax="2.3" hdrgm:Gamma="0.8" hdrgm:HDRCapacityMin="0.1" hdrgm:HDRCapacityMax="2.3"/>"#,
        )
        .unwrap();
        assert_eq!((one.min, one.max), ([-0.5; 3], [2.3; 3]));
        assert_eq!((one.gamma, one.room), ([0.8; 3], (0.1, 2.3)));
        assert_eq!(one.offset, [1.0 / 64.0; 3]);
        let many = gain_in_xmp(
            "<hdrgm:GainMapMax><rdf:Seq><rdf:li>1.5</rdf:li>\n<rdf:li>2</rdf:li><rdf:li>2.5</rdf:li></rdf:Seq></hdrgm:GainMapMax>",
        )
        .unwrap();
        assert_eq!((many.max, many.room.1), ([1.5, 2.0, 2.5], 2.5));
        assert!(gain_in_xmp(r#"hdrgm:GainMapMax="x""#).is_none());
        assert!(gain_in_xmp(r#"hdrgm:Version="1.0""#).is_none());
        let both = r#"hdrgm:GainMapMax="2" hdrgm:BaseRenditionIsHDR="True""#;
        assert!(gain_in_xmp(both).is_none());

        let mut iso = vec![0, 0, 0, 0, 0x40];
        for (n, d) in [(0, 1), (3, 1), (-1, 2), (3, 1), (1, 1), (1, 64), (1, 64)] {
            iso.extend(i32::to_be_bytes(n));
            iso.extend(u32::to_be_bytes(d));
        }
        let g = gain_in_iso(&iso).unwrap();
        assert_eq!((g.min, g.max, g.room), ([-0.5; 3], [3.0; 3], (0.0, 3.0)));
        for n in 0..iso.len() {
            assert!(gain_in_iso(&iso[..n]).is_none(), "cut at {n}");
        }
    }

    #[test]
    fn an_avif_that_holds_the_light() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.avif");
        // half at 203 nits, half at 1000, as PQ
        let made = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-f", "lavfi", "-i"])
            .arg("color=black:s=64x32,format=gbrp10le,geq=r='if(lt(X,32),594,769)':g='if(lt(X,32),594,769)':b='if(lt(X,32),594,769)',setparams=color_primaries=bt2020:color_trc=smpte2084:colorspace=gbr:range=pc")
            .args(["-frames:v", "1", "-c:v", "libsvtav1", "-vf", "scale=out_color_matrix=bt2020nc:out_range=pc,format=yuv420p10le"])
            .args(["-colorspace", "bt2020nc", "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-color_range", "pc", "-crf", "5"])
            .arg(&f)
            .status()
            .is_ok_and(|s| s.success());
        if !made || !super::super::heif::there() || super::super::heif::decode(&f).is_none() {
            eprintln!("no AVIF tools here: not tested");
            return;
        }
        let l = read(&f, 4000, 1.0).expect("its light");
        assert_eq!((l.w, l.h), (64, 32));
        assert!(
            near(nits(l.pixels[10 + 64 * 16]), 203.0, 0.05),
            "{:?}",
            nits(l.pixels[10 + 64 * 16])
        );
        assert!(near(nits(l.pixels[54 + 64 * 16]), 1000.0, 0.05));
        let l = read(&f, 32, 1.0).unwrap();
        assert_eq!((l.w, l.h), (32, 16));
    }

    #[test]
    fn an_iphones_two_numbers() {
        let mut n = b"Apple iOS\0\0\x01MM\0\x02".to_vec();
        for (tag, at) in [(0x21u16, 40u32), (0x30, 48)] {
            n.extend(tag.to_be_bytes());
            n.extend([0, 10, 0, 0, 0, 1]);
            n.extend(at.to_be_bytes());
        }
        n.extend([12, 0, 0, 0].iter().take(40usize.saturating_sub(n.len())));
        n.resize(40, 0);
        for v in [1i32, 1, 0, 1] {
            n.extend(v.to_be_bytes());
        }
        assert_eq!(apple_numbers(&n), Some(8.0));
        for cut in 0..n.len() {
            assert!(apple_numbers(&n[..cut]).is_none());
        }
    }
}
