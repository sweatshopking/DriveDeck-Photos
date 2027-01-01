// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! RAW photos, of every camera: shown as the picture the camera itself made of it, which is
//! inside the file. Where that's only a small one, the RAW is developed, by the system's libraw
//! if it's there (loaded when it's needed).

use std::ffi::{c_char, c_int, c_uint, c_ushort, c_void};
use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;

use exif::{Context, Exif, Field, In, Tag, Value};
use image::{DynamicImage, ImageBuffer, ImageFormat, ImageReader, RgbImage, metadata::Orientation};

/// A picture inside with a longer side than this is as good as the photo.
const PLENTY: u32 = 2000;

/// The photo the right way up, as good as it gets.
pub fn read(path: &Path) -> Option<DynamicImage> {
    let file = std::fs::read(path).ok()?;
    let inside = pictures(&file);
    let big = inside.first().is_some_and(|p| p.1.max(p.2) >= PLENTY);
    let small = upright(&file, &inside);
    if !big && let Some(img) = develop(path, &file) {
        let mut img = img.into_rgb8();
        if let Some(s) = small {
            like(&mut img, &s.into_rgb8());
        }
        return Some(DynamicImage::ImageRgb8(img));
    }
    small
}

/// Gives a developed photo the light and colours of the camera's own picture of it: how they
/// differ, place by place in a coarse grid, is carried over. The details stay its own.
fn like(img: &mut RgbImage, small: &RgbImage) {
    const GRID: u32 = 256;
    let (w, h) = img.dimensions();
    let long = w.max(h).max(1);
    let (gw, gh) = ((GRID * w / long).max(1), (GRID * h / long).max(1));
    // (another shape: not the same picture)
    let shape = |w: u32, h: u32| f64::from(w) / f64::from(h.max(1));
    if (shape(w, h) / shape(small.width(), small.height()) - 1.0).abs() > 0.03 {
        return;
    }
    let mine = image::imageops::thumbnail(img, gw, gh);
    let theirs = image::imageops::thumbnail(small, gw, gh);
    // (in the light itself, not in the numbers of the file, so that edges stay clean)
    let light: [f32; 256] = std::array::from_fn(|i| (i as f32 / 255.0).powf(2.2));
    let gain: Vec<[f32; 3]> = mine
        .pixels()
        .zip(theirs.pixels())
        .map(|(m, t)| {
            std::array::from_fn(|c| {
                let (m, t) = (light[usize::from(m[c])], light[usize::from(t[c])]);
                ((t + 0.004) / (m + 0.004)).clamp(0.1, 10.0)
            })
        })
        .collect();
    // (from light back to the file's numbers, looked up)
    let back: Vec<u8> = (0..=4096)
        .map(|i| ((i as f32 / 4096.0).powf(1.0 / 2.2) * 255.0).round() as u8)
        .collect();
    let at = |x: u32, of: u32, n: u32| {
        let p = ((x as f32 + 0.5) * n as f32 / of as f32 - 0.5).clamp(0.0, (n - 1) as f32);
        let i = p as u32;
        (i as usize, (i + 1).min(n - 1) as usize, p - i as f32)
    };
    let across: Vec<_> = (0..w).map(|x| at(x, w, gw)).collect();
    let gw = gw as usize;
    for (y, row) in img.rows_mut().enumerate() {
        let (y0, y1, fy) = at(y as u32, h, gh);
        for (p, &(x0, x1, fx)) in row.zip(&across) {
            let corner = [y0 * gw + x0, y0 * gw + x1, y1 * gw + x0, y1 * gw + x1].map(|i| gain[i]);
            for c in 0..3 {
                let up = corner[0][c] + (corner[1][c] - corner[0][c]) * fx;
                let down = corner[2][c] + (corner[3][c] - corner[2][c]) * fx;
                let l = light[usize::from(p[c])] * (up + (down - up) * fy);
                p[c] = back[(l.min(1.0) * 4096.0) as usize];
            }
        }
    }
}

/// The same from the picture inside only: quick, for the timeline.
pub fn quick(path: &Path) -> Option<DynamicImage> {
    let file = std::fs::read(path).ok()?;
    upright(&file, &pictures(&file)).or_else(|| develop(path, &file))
}

/// The biggest of the pictures inside that can be read, turned as the camera says.
fn upright(file: &[u8], inside: &[(usize, u32, u32)]) -> Option<DynamicImage> {
    let mut img = inside.iter().find_map(|p| {
        ImageReader::with_format(Cursor::new(&file[p.0..]), ImageFormat::Jpeg)
            .decode()
            .ok()
    })?;
    let turned = notes(file)
        .and_then(|e| {
            e.get_field(Tag::Orientation, In::PRIMARY)?
                .value
                .get_uint(0)
        })
        .and_then(|o| Orientation::from_exif(o as u8));
    if let Some(o) = turned {
        img.apply_orientation(o);
    }
    Some(img)
}

/// Where the colour JPEGs in the file start, and their size: the biggest first. (Some cameras
/// pack what the sensor saw as a JPEG too: those have more bits, or not three colours.)
fn pictures(file: &[u8]) -> Vec<(usize, u32, u32)> {
    let mut all = Vec::new();
    let mut at = 0;
    while let Some(i) = file[at..].windows(3).position(|w| w == [0xff, 0xd8, 0xff]) {
        at += i;
        all.extend(size_of(&file[at..]).map(|(w, h)| (at, w, h)));
        at += 3;
    }
    all.sort_by_key(|p| std::cmp::Reverse(u64::from(p.1) * u64::from(p.2)));
    all
}

fn size_of(jpeg: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    loop {
        let &[0xff, kind, a, b] = jpeg.get(at..at + 4)? else {
            return None;
        };
        if kind == 0xff {
            at += 1;
            continue;
        }
        let long = usize::from(u16::from_be_bytes([a, b]));
        match kind {
            0xc0..=0xc2 => {
                let &[8, h1, h2, w1, w2, 3] = jpeg.get(at + 4..at + 10)? else {
                    return None;
                };
                let two = |a, b| u32::from(u16::from_be_bytes([a, b]));
                return Some((two(w1, w2), two(h1, h2))).filter(|(w, h)| *w > 0 && *h > 0);
            }
            0xc3 | 0xd8..=0xda => return None,
            _ if long < 2 => return None,
            _ => at += 2 + long,
        }
    }
}

/// How big the photo is: the biggest of all the file says it holds, or of the pictures inside.
pub fn size(path: &Path) -> Option<(u32, u32)> {
    let file = std::fs::read(path).ok()?;
    let inside = pictures(&file).first().map(|p| (p.1, p.2));
    inside
        .into_iter()
        .chain(sizes(&file))
        .max_by_key(|p| u64::from(p.0) * u64::from(p.1))
}

/// The sizes in a TIFF's first list and the ones under it.
fn sizes(file: &[u8]) -> Vec<(u32, u32)> {
    let little = file.starts_with(b"II");
    if !little && !file.starts_with(b"MM") {
        return Vec::new();
    }
    let num = |at: usize, n: usize| -> Option<u32> {
        let b = file.get(at..at.checked_add(n)?)?.iter();
        let add = |s: u32, b: &u8| s << 8 | u32::from(*b);
        Some(if little {
            b.rev().fold(0, add)
        } else {
            b.fold(0, add)
        })
    };
    let mut out = Vec::new();
    let mut lists: Vec<u32> = num(4, 4).into_iter().collect();
    let mut i = 0;
    while let Some(&list) = lists.get(i).filter(|_| i < 16) {
        let list = list as usize;
        let (mut w, mut h) = (None, None);
        for e in 0..num(list, 2).unwrap_or(0) as usize {
            let e = list + 2 + e * 12;
            let (tag, kind, many) = (num(e, 2), num(e + 2, 2), num(e + 4, 4).unwrap_or(0));
            let value = num(e + 8, if kind == Some(3) { 2 } else { 4 });
            match tag {
                Some(0x100) => w = value,
                Some(0x101) => h = value,
                Some(0x14a) if i == 0 && many == 1 => lists.extend(value),
                Some(0x14a) if i == 0 => lists.extend(
                    (0..many.min(8) as usize)
                        .filter_map(|n| num((value? as usize).checked_add(n * 4)?, 4)),
                ),
                None => break,
                _ => {}
            }
        }
        out.extend(w.zip(h));
        i += 1;
    }
    out
}

/// What the camera wrote. `file`: all of it, or its first part.
pub fn notes(file: &[u8]) -> Option<Exif> {
    let read = |b: Vec<u8>| {
        exif::Reader::new()
            .continue_on_error(true)
            .read_raw(b)
            .or_else(|e| e.distill_partial_result(|_| {}))
            .ok()
    };
    match file.get(..12)? {
        [b'I', b'I', ..] | [b'M', b'M', ..] => {
            let mut b = file.to_vec();
            // (Olympus and Panasonic have a number of their own where others say it's a TIFF)
            let tiff: [u8; 2] = if b[0] == b'I' { [42, 0] } else { [0, 42] };
            b[2..4].copy_from_slice(&tiff);
            read(b)
        }
        // Canon's CR3: one small list for the camera, one for the exposure, one for the place
        [_, _, _, _, b'f', b't', b'y', b'p', ..] => {
            let list = |name: &[u8]| {
                let head = &file[..file.len().min(1 << 20)];
                let at = head.windows(4).position(|w| w == name)?;
                let long = u32::from_be_bytes(head.get(at.checked_sub(4)?..at)?.try_into().ok()?);
                let end = at.checked_add((long as usize).checked_sub(4)?)?;
                read(head.get(at + 4..end)?.to_vec())
            };
            let mut all: Vec<Field> = Vec::new();
            for (name, of) in [
                (b"CMT1", Context::Tiff),
                (b"CMT2", Context::Exif),
                (b"CMT4", Context::Gps),
            ] {
                let Some(l) = list(name) else { continue };
                all.extend(l.fields().filter(|f| f.ifd_num == In::PRIMARY).map(|f| {
                    let mut f = f.clone();
                    f.tag = Tag(of, f.tag.number());
                    f
                }));
            }
            read(written(all.iter())?)
        }
        // the others (Fujifilm): those of the picture inside
        _ => {
            let at = file.windows(3).position(|w| w == [0xff, 0xd8, 0xff])?;
            exif::Reader::new()
                .continue_on_error(true)
                .read_from_container(&mut Cursor::new(&file[at..]))
                .or_else(|e| e.distill_partial_result(|_| {}))
                .ok()
        }
    }
}

/// The notes worth keeping in a JPEG made of it, as a block of their own.
pub fn notes_for_a_copy(path: &Path) -> Option<Vec<u8>> {
    kept(&notes(&std::fs::read(path).ok()?)?)
}

/// Written anew, so there's nothing else in it.
pub fn kept(e: &Exif) -> Option<Vec<u8>> {
    let keep = |f: &&Field| match f.tag {
        Tag::MakerNote | Tag::UserComment => false,
        Tag(Context::Exif | Context::Gps, _) => true,
        t => [
            Tag::Make,
            Tag::Model,
            Tag::Orientation,
            Tag::DateTime,
            Tag::Artist,
            Tag::Copyright,
            Tag::ImageDescription,
        ]
        .contains(&t),
    };
    written(e.fields().filter(|f| f.ifd_num == In::PRIMARY).filter(keep))
}

fn written<'a>(fields: impl Iterator<Item = &'a Field>) -> Option<Vec<u8>> {
    let fields: Vec<&Field> = fields
        // (nothing big, and nothing that couldn't be read)
        .filter(|f| match &f.value {
            Value::Unknown(..) => false,
            Value::Undefined(b, _) | Value::Byte(b) => b.len() < 2000,
            Value::Ascii(a) => a.iter().map(Vec::len).sum::<usize>() < 2000,
            _ => true,
        })
        .collect();
    let mut w = exif::experimental::Writer::new();
    for f in &fields {
        w.push_field(f);
    }
    let mut out = Cursor::new(Vec::new());
    w.write(&mut out, true).ok()?;
    Some(out.into_inner())
}

/// The start of what libraw gives back: its pixels come right after.
#[repr(C)]
struct Made {
    kind: c_int,
    height: c_ushort,
    width: c_ushort,
    colors: c_ushort,
    bits: c_ushort,
    long: c_uint,
    data: [u8; 1],
}

type Any = *mut c_void;

/// The system's libraw, if there is one.
fn library() -> Option<&'static libloading::Library> {
    // (it stays: the threads it starts may outlive the photo)
    static LIBRARY: OnceLock<libloading::Library> = OnceLock::new();
    if LIBRARY.get().is_none() {
        let l = ["25", "24", "23", "22", "20", "19"]
            .iter()
            // SAFETY: opening it only runs its own start, which does nothing of note
            .find_map(|n| unsafe { libloading::Library::new(format!("libraw_r.so.{n}")) }.ok())?;
        let _ = LIBRARY.set(l);
    }
    LIBRARY.get()
}

/// Whether RAW photos that hold only a small picture can be developed.
pub fn develops() -> bool {
    library().is_some()
}

/// Develops it with libraw: the camera's white, in sRGB, the right way up.
fn develop(path: &Path, file: &[u8]) -> Option<DynamicImage> {
    let l = library()?;
    let _trying = super::tried::notes().begin(path)?;
    // SAFETY: the names and types are those of libraw's own C header (the same since 0.17); what
    // it gives is given back below, whatever happens; `file` outlives it
    unsafe {
        macro_rules! get {
            ($n:literal, $t:ty) => {
                *l.get::<$t>($n.to_bytes_with_nul()).ok()?
            };
        }
        let new = get!(c"libraw_init", unsafe extern "C" fn(c_uint) -> Any);
        let open = get!(
            c"libraw_open_buffer",
            unsafe extern "C" fn(Any, *const c_char, usize) -> c_int
        );
        let unpack = get!(c"libraw_unpack", unsafe extern "C" fn(Any) -> c_int);
        let white = get!(
            c"libraw_get_cam_mul",
            unsafe extern "C" fn(Any, c_int) -> f32
        );
        let set_white = get!(
            c"libraw_set_user_mul",
            unsafe extern "C" fn(Any, c_int, f32)
        );
        let process = get!(c"libraw_dcraw_process", unsafe extern "C" fn(Any) -> c_int);
        let make = get!(
            c"libraw_dcraw_make_mem_image",
            unsafe extern "C" fn(Any, *mut c_int) -> *mut Made
        );
        let clear = get!(c"libraw_dcraw_clear_mem", unsafe extern "C" fn(*mut Made));
        let close = get!(c"libraw_close", unsafe extern "C" fn(Any));
        struct Open(Any, unsafe extern "C" fn(Any));
        impl Drop for Open {
            fn drop(&mut self) {
                unsafe { (self.1)(self.0) }
            }
        }
        let raw = new(0);
        if raw.is_null() {
            return None;
        }
        let raw = Open(raw, close);
        if open(raw.0, file.as_ptr().cast(), file.len()) != 0 || unpack(raw.0) != 0 {
            return None;
        }
        let w: [f32; 4] = std::array::from_fn(|i| white(raw.0, i as c_int));
        if w[0] > 0.0 && w[1] > 0.0 {
            for (i, w) in w.into_iter().enumerate() {
                set_white(raw.0, i as c_int, w);
            }
        }
        if process(raw.0) != 0 {
            return None;
        }
        let mut wrong = 0;
        let made = make(raw.0, &mut wrong);
        if made.is_null() {
            return None;
        }
        let m = &*made;
        let (w, h) = (u32::from(m.width), u32::from(m.height));
        // (2: plain pixels)
        let fine = m.kind == 2
            && m.bits == 8
            && m.colors == 3
            && u64::from(m.long) == u64::from(w) * u64::from(h) * 3;
        let pixels = fine.then(|| {
            std::slice::from_raw_parts(
                std::ptr::addr_of!((*made).data).cast::<u8>(),
                m.long as usize,
            )
            .to_vec()
        });
        clear(made);
        drop(raw);
        ImageBuffer::from_raw(w, h, pixels?).map(DynamicImage::ImageRgb8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut b = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(w, h)
            .write_to(&mut b, ImageFormat::Jpeg)
            .unwrap();
        b.into_inner()
    }

    #[test]
    fn the_biggest_picture_inside_turned() {
        let turned = Field {
            tag: Tag::Orientation,
            ifd_num: In::PRIMARY,
            value: Value::Short(vec![6]),
        };
        let mut file = written([&turned].into_iter()).unwrap();
        // (as Panasonic writes it)
        file[2..4].copy_from_slice(&[0x55, 0]);
        let head = file.len();
        file.extend(jpeg(16, 12));
        // (what the sensor saw, packed as a JPEG of another kind)
        file.extend([0xff, 0xd8, 0xff, 0xc3, 0, 11, 14, 9, 9, 9, 9, 2, 0, 0]);
        file.extend(jpeg(64, 40));
        file.extend([0xff, 0xd8, 0xff]);
        let all = pictures(&file);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].1, all[0].2, all[1].0), (64, 40, head));
        let img = upright(&file, &all).unwrap();
        assert_eq!((img.width(), img.height()), (40, 64));
        // (the camera's light, the photo's own details)
        let grey = |w, h, a: u8, b: u8| {
            RgbImage::from_fn(w, h, |x, _| image::Rgb([if x < w / 2 { a } else { b }; 3]))
        };
        let mut dark = grey(2560, 1280, 60, 90);
        like(&mut dark, &grey(512, 256, 120, 200));
        let near = |x: u32, to: i32| (i32::from(dark.get_pixel(x, 9)[0]) - to).abs() < 6;
        assert!(
            near(9, 120) && near(2550, 200),
            "{:?}",
            dark.get_pixel(9, 9)
        );
        assert!(sizes(&file).is_empty() && sizes(b"II*\0\xff\xff\xff\xff").is_empty());
        assert!(pictures(b"").is_empty() && notes(b"").is_none());
        assert!(notes(b"II").is_none() && develop(Path::new("not one"), b"not one").is_none());
    }

    /// DDP_RAWS: a folder with RAW photos of many cameras (raw.pixls.us).
    #[test]
    #[ignore]
    fn every_camera_s() {
        for f in std::fs::read_dir(std::env::var("DDP_RAWS").unwrap()).unwrap() {
            let f = f.unwrap().path();
            let t = std::time::Instant::now();
            let q = quick(&f).map(|i| (i.width(), i.height()));
            let quick = t.elapsed().as_millis();
            let r = read(&f).map(|i| (i.width(), i.height()));
            let m = crate::engine::metadata::from_path(&f).unwrap();
            println!(
                "{}: {q:?} in {quick} ms, {r:?} in {} ms; {:?} {:?} {:?}x{:?} o{:?} {:?} f{:?} {:?}s iso{:?} {:?}mm {:?}, copy {:?}",
                f.file_name().unwrap().display(),
                t.elapsed().as_millis() - quick,
                m.make,
                m.model,
                m.width,
                m.height,
                m.orientation,
                m.taken_local,
                m.f_number,
                m.exposure,
                m.iso,
                m.focal_length,
                m.latitude,
                notes_for_a_copy(&f).map(|n| n.len()),
            );
        }
    }
}
