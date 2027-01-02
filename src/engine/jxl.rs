// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! JPEG XL, read by the library its makers wrote in Rust (the one browsers have): it's in Photos
//! itself, so nothing has to be installed for it.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;

use image::{DynamicImage, GrayAlphaImage, GrayImage, ImageBuffer, RgbImage, RgbaImage};
use jxl::api::{
    AlphaMode, Endianness, Event, ExtraChannel, JxlBasicInfo, JxlBitstreamInput, JxlColorEncoding,
    JxlColorProfile, JxlColorType, JxlDataFormat, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer,
    JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat, JxlPrimaries, JxlTransferFunction,
    JxlWhitePoint, ProfileLevel,
};

/// A bigger one isn't a photo: it's damaged, or made to fill the memory. (Phones make them of 200
/// million.)
const MOST_PIXELS: usize = 210_000_000;
/// The same for the notes in it.
const MOST_NOTES: u64 = 16 << 20;

pub fn is(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("jxl"))
}

/// What the file says first.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Basics {
    /// The right way up, as it's read too.
    pub w: u32,
    pub h: u32,
    /// It holds the light itself, as an HDR video does.
    pub bright: bool,
}

pub fn basics(path: &Path) -> Option<Basics> {
    // (a damaged file: nothing, never the end of the thread)
    std::panic::catch_unwind(|| {
        let mut from = BufReader::new(File::open(path).ok()?);
        let (d, size) = begin(&mut from)?;
        Some(Basics {
            w: u32::try_from(size.0).ok()?,
            h: u32::try_from(size.1).ok()?,
            bright: bright(&in_colour(d.embedded_color_profile()?)).is_some(),
        })
    })
    .unwrap_or_default()
}

/// Up to where the pixels begin. And the picture's size.
fn begin(from: &mut dyn JxlBitstreamInput) -> Option<(JxlDecoder, (usize, usize))> {
    let mut how = JxlDecoderOptions::default();
    how.sample_limit = Some(MOST_PIXELS * 4);
    how.alpha_mode = AlphaMode::Unpremultiplied;
    how.max_profile_level = ProfileLevel::Main10;
    let mut d = JxlDecoder::new(how);
    match d.process(from, None, None) {
        Ok(Event::BasicInfo) => {}
        Ok(_) => return None,
        Err(e) => {
            crate::note!("a JPEG XL photo couldn't be opened: {e}");
            return None;
        }
    }
    let size = d.basic_info()?.size;
    let fits = size.0 > 0 && size.1 > 0 && size.0.checked_mul(size.1)? <= MOST_PIXELS;
    fits.then_some((d, size))
}

/// How its light is written (16: PQ, 18: HLG, as the video standards number them), and its colours
/// (9: BT.2020, 12: P3). None: as an ordinary photo's.
fn bright(p: &JxlColorProfile) -> Option<(i32, i32)> {
    let JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace {
        primaries,
        transfer_function,
        ..
    }) = p
    else {
        return None;
    };
    let light = match transfer_function {
        JxlTransferFunction::PQ => 16,
        JxlTransferFunction::HLG => 18,
        _ => return None,
    };
    let colours = match primaries {
        JxlPrimaries::BT2100 => 9,
        JxlPrimaries::P3 => 12,
        _ => 1,
    };
    Some((light, colours))
}

/// A grey one that isn't written as sRGB is, as if it had colours: then it's shown as they are.
fn in_colour(p: &JxlColorProfile) -> JxlColorProfile {
    match p {
        JxlColorProfile::Simple(JxlColorEncoding::GrayscaleColorSpace {
            white_point,
            transfer_function,
            rendering_intent,
        }) if *transfer_function != JxlTransferFunction::SRGB => {
            JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace {
                white_point: white_point.clone(),
                primaries: JxlPrimaries::SRGB,
                transfer_function: transfer_function.clone(),
                rendering_intent: *rendering_intent,
            })
        }
        p => p.clone(),
    }
}

/// The parts of the picture side by side, as many as the computer does at once.
struct Side(usize);

impl JxlParallelRunner for Side {
    fn run(&mut self, num: usize, f: &JxlParallelRunnerFun<'_>) -> jxl::error::Result<()> {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let wrong = Mutex::new(None);
        std::thread::scope(|s| {
            for _ in 0..self.0.min(num) {
                s.spawn(|| {
                    loop {
                        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if n >= num {
                            break;
                        }
                        if let Err(e) = f(n) {
                            wrong.lock().unwrap().get_or_insert(e);
                            break;
                        }
                    }
                });
            }
        });
        wrong.into_inner().unwrap().map_or(Ok(()), Err)
    }

    fn num_threads(&self) -> usize {
        self.0
    }
}

/// Its pixels, one after the other, as they're to be (8 or 16 bits each), and the profile they're in.
enum Pixels {
    Plain(Vec<u8>),
    Deep(Vec<u16>),
}

struct Opened {
    w: u32,
    h: u32,
    pixels: Pixels,
    kind: JxlColorType,
    profile: JxlColorProfile,
}

fn kind_of(info: &JxlBasicInfo, profile: &JxlColorProfile) -> JxlColorType {
    let has = |what| info.extra_channels.iter().any(|c| c.ec_type == what);
    match (profile.channels(), has(ExtraChannel::Alpha)) {
        (4, _) if has(ExtraChannel::Black) => JxlColorType::Cmyk,
        (1, false) => JxlColorType::Grayscale,
        (1, true) => JxlColorType::GrayscaleAlpha,
        (_, false) => JxlColorType::Rgb,
        (_, true) => JxlColorType::Rgba,
    }
}

fn open(path: &Path) -> Option<Opened> {
    let all = std::fs::read(path).ok()?;
    let from: &mut dyn JxlBitstreamInput = &mut &all[..];
    let (mut d, (w, h)) = begin(from)?;
    let info = d.basic_info()?.clone();
    let kind = kind_of(&info, d.embedded_color_profile()?);
    let light = bright(&in_colour(d.embedded_color_profile()?)).is_some();
    let deep = (info.bit_depth.bits_per_sample() > 8 || light) && kind != JxlColorType::Cmyk;
    let bits = if deep {
        JxlDataFormat::U16 {
            endianness: Endianness::native(),
            bit_depth: 16,
        }
    } else {
        JxlDataFormat::U8 { bit_depth: 8 }
    };
    let went = |what: jxl::error::Result<_>| match what {
        Ok(e) => Some(e),
        Err(e) => {
            crate::note!("a JPEG XL photo couldn't be read: {e}");
            None
        }
    };
    d.set_pixel_format(JxlPixelFormat {
        color_type: kind,
        color_data_format: Some(bits),
        extra_channel_format: vec![None; info.extra_channels.len()],
    })
    .ok()?;
    let row = w * kind.samples_per_pixel();
    let mut pixels = if deep {
        Pixels::Deep(vec![0; row * h])
    } else {
        Pixels::Plain(vec![0; row * h])
    };
    let (to, row): (&mut [u8], _) = match &mut pixels {
        Pixels::Plain(p) => (p, row),
        Pixels::Deep(p) => (bytemuck::cast_slice_mut(p), row * 2),
    };
    let mut to = [JxlOutputBuffer::new(to, h, row)];
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6));
    let mut side = Side(threads);
    // (of one that moves: its first picture)
    loop {
        match went(d.process(from, Some(&mut to), Some(&mut side)))? {
            Event::FrameComplete { .. } => break,
            Event::FrameHeader | Event::BasicInfo => {}
            // (not all of it is here)
            Event::NeedMoreInput { .. } | Event::Complete => return None,
        }
    }
    let is = d.output_color_profile()?;
    let profile = in_colour(is);
    let (pixels, kind) = if profile == *is {
        (pixels, kind)
    } else {
        let clear = kind == JxlColorType::GrayscaleAlpha;
        let pixels = match pixels {
            Pixels::Plain(p) => Pixels::Plain(three(&p, clear)),
            Pixels::Deep(p) => Pixels::Deep(three(&p, clear)),
        };
        let kind = if clear {
            JxlColorType::Rgba
        } else {
            JxlColorType::Rgb
        };
        (pixels, kind)
    };
    Some(Opened {
        w: u32::try_from(w).ok()?,
        h: u32::try_from(h).ok()?,
        profile,
        pixels,
        kind,
    })
}

/// Grey as red, green, and blue.
fn three<T: Copy>(p: &[T], clear: bool) -> Vec<T> {
    if clear {
        let (each, _) = p.as_chunks::<2>();
        each.iter().flat_map(|[v, a]| [*v, *v, *v, *a]).collect()
    } else {
        p.iter().flat_map(|v| [*v; 3]).collect()
    }
}

/// The picture, the right way up, and its colour profile.
pub fn decode(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    let o = open(path)?;
    let (w, h) = (o.w, o.h);
    if bright(&o.profile).is_some() {
        return Some((on_a_plain_screen(o)?, None));
    }
    let icc = o.profile.try_as_icc().map(std::borrow::Cow::into_owned);
    let img = match (o.pixels, o.kind) {
        (Pixels::Plain(p), JxlColorType::Grayscale) => GrayImage::from_raw(w, h, p)?.into(),
        (Pixels::Plain(p), JxlColorType::GrayscaleAlpha) => {
            GrayAlphaImage::from_raw(w, h, p)?.into()
        }
        (Pixels::Plain(p), JxlColorType::Rgb) => RgbImage::from_raw(w, h, p)?.into(),
        (Pixels::Plain(p), JxlColorType::Rgba) => RgbaImage::from_raw(w, h, p)?.into(),
        (Pixels::Plain(p), JxlColorType::Cmyk) => without_ink(w, h, &p)?.into(),
        (Pixels::Deep(p), JxlColorType::Grayscale) => {
            DynamicImage::ImageLuma16(ImageBuffer::from_raw(w, h, p)?)
        }
        (Pixels::Deep(p), JxlColorType::GrayscaleAlpha) => {
            DynamicImage::ImageLumaA16(ImageBuffer::from_raw(w, h, p)?)
        }
        (Pixels::Deep(p), JxlColorType::Rgb) => {
            DynamicImage::ImageRgb16(ImageBuffer::from_raw(w, h, p)?)
        }
        (Pixels::Deep(p), JxlColorType::Rgba) => {
            DynamicImage::ImageRgba16(ImageBuffer::from_raw(w, h, p)?)
        }
        _ => return None,
    };
    Some((img, icc))
}

/// Made for print: near enough, without the exact inks. (255 is no ink.)
fn without_ink(w: u32, h: u32, p: &[u8]) -> Option<RgbImage> {
    let (each, _) = p.as_chunks::<4>();
    let mix = |v: u8, k: u8| ((u16::from(v) * u16::from(k) + 127) / 255) as u8;
    let out = each
        .iter()
        .flat_map(|[c, m, y, k]| [mix(*c, *k), mix(*m, *k), mix(*y, *k)])
        .collect();
    RgbImage::from_raw(w, h, out)
}

/// With the white and the colours that come nearest to its own of those that have a name: the library
/// says how the light goes only for these.
fn usual(p: &JxlColorProfile) -> JxlColorProfile {
    let JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace {
        primaries,
        transfer_function,
        rendering_intent,
        ..
    }) = p
    else {
        return p.clone();
    };
    let primaries = match primaries {
        JxlPrimaries::Chromaticities { rx, .. } if *rx > 0.695 => JxlPrimaries::BT2100,
        JxlPrimaries::Chromaticities { rx, .. } if *rx > 0.66 => JxlPrimaries::P3,
        JxlPrimaries::Chromaticities { .. } => JxlPrimaries::SRGB,
        named => named.clone(),
    };
    JxlColorProfile::Simple(JxlColorEncoding::RgbColorSpace {
        white_point: JxlWhitePoint::D65,
        primaries,
        transfer_function: transfer_function.clone(),
        rendering_intent: *rendering_intent,
    })
}

/// An HDR photo in sRGB: the profile says how its light goes on a screen that has less.
fn on_a_plain_screen(o: Opened) -> Option<DynamicImage> {
    use moxcms::{ColorProfile, Layout, TransformOptions};
    let mut from = ColorProfile::new_from_slice(&usual(&o.profile).try_as_icc()?).ok()?;
    // (or its light would be taken as it is, and nearly all of the photo be black)
    from.cicp = None;
    let layout = match o.kind {
        JxlColorType::Rgb => Layout::Rgb,
        JxlColorType::Rgba => Layout::Rgba,
        _ => return None,
    };
    let was = match o.pixels {
        Pixels::Deep(p) => p,
        Pixels::Plain(p) => p.into_iter().map(|v| u16::from(v) * 257).collect(),
    };
    let way = from
        .create_transform_16bit(
            layout,
            &ColorProfile::new_srgb(),
            layout,
            TransformOptions::default(),
        )
        .ok()?;
    let mut out = vec![0u8; was.len()];
    let row = o.w as usize * o.kind.samples_per_pixel();
    let mut now = vec![0u16; row];
    for (from, to) in was.chunks(row).zip(out.chunks_mut(row)) {
        way.transform(from, &mut now).ok()?;
        for (to, v) in to.iter_mut().zip(&now) {
            *to = ((u32::from(*v) * 255 + 32767) / 65535) as u8;
        }
    }
    Some(match layout {
        Layout::Rgba => RgbaImage::from_raw(o.w, o.h, out)?.into(),
        _ => RgbImage::from_raw(o.w, o.h, out)?.into(),
    })
}

/// The light itself of an HDR one.
pub fn deep(path: &Path) -> Option<super::heif::Deep> {
    let o = open(path)?;
    let (transfer, primaries) = bright(&o.profile)?;
    let each = o.kind.samples_per_pixel();
    let pixels = match o.pixels {
        Pixels::Deep(p) if each == 3 => p,
        Pixels::Deep(p) => p.chunks(each).flat_map(|p| [p[0], p[1], p[2]]).collect(),
        Pixels::Plain(_) => return None,
    };
    (each >= 3).then_some(super::heif::Deep {
        w: o.w,
        h: o.h,
        pixels,
        bits: 16,
        primaries,
        transfer,
    })
}

/// The camera's notes, as a TIFF holds them, and the words other apps wrote. They're in parts of
/// their own, before the picture or after it, and mostly packed.
pub fn notes(path: &Path) -> (Option<Vec<u8>>, Vec<u8>) {
    let (mut exif, mut words) = (None, None);
    // (one without parts is only the picture)
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        parts(path, &mut exif, &mut words)
    }));
    // (first how far on they begin)
    let exif = exif.and_then(|e| {
        let from = u32::from_be_bytes(*e.first_chunk::<4>()?) as usize;
        e.get(from.checked_add(4)?..).map(<[u8]>::to_vec)
    });
    (exif, words.unwrap_or_default())
}

/// The first of each kind: a file made to keep Photos busy could have a thousand.
fn parts(
    path: &Path,
    exif: &mut Option<Vec<u8>>,
    words: &mut Option<Vec<u8>>,
) -> std::io::Result<()> {
    let mut f = BufReader::new(File::open(path)?);
    let long = f.get_ref().metadata()?.len();
    let mut at = 0u64;
    // (no file has nearly as many)
    for n in 0..1000 {
        if at + 8 > long || exif.is_some() && words.is_some() {
            break;
        }
        f.seek(SeekFrom::Start(at))?;
        let mut head = [0u8; 8];
        f.read_exact(&mut head)?;
        let mut kind = [head[4], head[5], head[6], head[7]];
        if n == 0 && &kind != b"JXL " {
            break;
        }
        let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        let mut inside = at + 8;
        if size == 1 {
            let mut more = [0u8; 8];
            f.read_exact(&mut more)?;
            size = u64::from_be_bytes(more);
            inside += 8;
        }
        // (0: up to the end)
        let end = if size == 0 {
            long
        } else {
            at.saturating_add(size)
        };
        if end < inside || end > long {
            break;
        }
        let packed = &kind == b"brob";
        if packed {
            f.read_exact(&mut kind)?;
            inside += 4;
        }
        let to = match &kind {
            b"Exif" => Some(&mut *exif),
            b"xml " => Some(&mut *words),
            _ => None,
        };
        if let Some(to) = to.filter(|t| t.is_none())
            && inside < end
            && end - inside <= MOST_NOTES
        {
            // (also when it can't be unpacked: it isn't tried again)
            let is = to.insert(Vec::new());
            let mut from = f.by_ref().take(end - inside);
            // (a broken one: what could be read of it, and on to the next)
            let _ = if packed {
                brotli_decompressor::Decompressor::new(&mut from, 4096)
                    .take(MOST_NOTES)
                    .read_to_end(is)
            } else {
                from.read_to_end(is)
            };
        }
        at = end;
    }
    Ok(())
}

#[cfg(test)]
#[path = "jxl_tests.rs"]
mod tests;
