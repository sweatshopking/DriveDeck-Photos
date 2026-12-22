// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! An edited photo as a file: at full size and in its own colours, with what the camera wrote
//! (when, where, how) and, for Ultra HDR photos, the layer that makes them bright.
//!
//! What must not come along: the small preview cameras put inside a photo, and their private
//! notes, which can hold one. They'd still show what was cropped out or painted over.

use drivedeck_core::tr;
use std::path::Path;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ImageEncoder, RgbaImage};

use super::edit::Edit;
use super::thumbs;

const QUALITY: u8 = 95;
const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
pub(super) const EXIF: &[u8] = b"Exif\0\0";
pub(super) const MPF: &[u8] = b"MPF\0";
pub(super) const ISO_HDR: &[u8] = b"urn:iso:std:iso:ts:21496:-1\0";

pub struct Finished {
    pub bytes: Vec<u8>,
    /// "jpg" or "png".
    pub ext: &'static str,
    /// It had an HDR layer that couldn't be kept.
    pub hdr_lost: bool,
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

/// Can Photos edit this kind? (A GIF may move, and would stop.)
pub fn editable(path: &Path) -> bool {
    super::file_types::is_raw(path)
        || matches!(
            ext_of(path).as_str(),
            "jpg"
                | "jpeg"
                | "png"
                | "webp"
                | "tif"
                | "tiff"
                | "bmp"
                | "heic"
                | "heif"
                | "hif"
                | "avif"
        )
}

/// Can the result take the photo's place? Other kinds become a JPEG or PNG beside it.
pub fn same_kind(path: &Path) -> bool {
    matches!(ext_of(path).as_str(), "jpg" | "jpeg" | "png")
}

/// What a copy is to be like.
#[derive(Debug, Clone, Copy, Default)]
pub struct How {
    /// PNG or JPEG; None: what suits the photo.
    pub png: Option<bool>,
    /// No side longer than this; 0: as big as it is.
    pub long: u32,
    /// It may say where it was taken.
    pub place: bool,
}

/// An edited photo, as big as it is.
pub fn finish(path: &Path, edit: &Edit) -> Result<Finished, String> {
    let how = How {
        place: true,
        ..How::default()
    };
    finish_as(path, edit, &how)
}

pub fn finish_as(path: &Path, edit: &Edit, how: &How) -> Result<Finished, String> {
    let ext = ext_of(path);
    let jpeg = matches!(ext.as_str(), "jpg" | "jpeg");
    // (nothing to change: the photo itself, not one more JPEG of a JPEG)
    if how.png == Some(false) && how.place && jpeg && *edit == Edit::default() {
        let fits = || {
            let (w, h) = image::image_dimensions(path).ok()?;
            (how.long == 0 || w.max(h) <= how.long).then_some(())
        };
        if fits().is_some() {
            return Ok(Finished {
                bytes: std::fs::read(path).map_err(|e| e.to_string())?,
                ext: "jpg",
                hdr_lost: false,
            });
        }
    }
    let (img, colours) =
        thumbs::decode_with_colours(path).ok_or(tr!("This photo can't be read."))?;
    let clear = img.color().has_alpha();
    let img = smaller(edit.apply(img.into_rgba8()), how.long);
    let size = img.dimensions();
    let clear = clear && img.pixels().any(|p| p[3] != 255);
    let mut exif = camera_notes(path, size);
    if !how.place {
        exif = exif.and_then(without_place);
    }
    if how.png.unwrap_or(ext == "png" || clear) {
        let img = if clear {
            DynamicImage::ImageRgba8(img)
        } else {
            DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).into_rgb8())
        };
        let mut out = Vec::new();
        let mut to =
            PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive);
        if let Some(c) = colours {
            let _ = to.set_icc_profile(c);
        }
        if let Some(e) = exif {
            let _ = to.set_exif_metadata(e);
        }
        to.write_image(img.as_bytes(), size.0, size.1, img.color().into())
            .map_err(|e| e.to_string())?;
        return Ok(Finished {
            bytes: out,
            ext: "png",
            hdr_lost: false,
        });
    }

    // (a JPEG has no see-through parts: white there, as on paper)
    let mut img = img;
    if clear {
        for p in img.pixels_mut() {
            let a = u32::from(p[3]);
            for c in 0..3 {
                p[c] = ((u32::from(p[c]) * a + 255 * (255 - a)) / 255) as u8;
            }
            p[3] = 255;
        }
    }
    let original = if jpeg {
        std::fs::read(path).map_err(|e| e.to_string())?
    } else {
        Vec::new()
    };
    let was_hdr = super::metadata::hdr_kind(path).is_some();
    let layer = gain_map(&original).and_then(|g| edited_layer(g, edit, how.long));
    let rgb = DynamicImage::ImageRgba8(img).into_rgb8();
    let mut main = Vec::new();
    let mut to = JpegEncoder::new_with_quality(&mut main, QUALITY);
    if let Some(c) = colours {
        let _ = to.set_icc_profile(c);
    }
    to.write_image(&rgb, size.0, size.1, image::ExtendedColorType::Rgb8)
        .map_err(|e| e.to_string())?;

    let mut before = Vec::new();
    if let Some(e) = exif {
        before.push([EXIF, &e].concat());
    }
    if layer.is_none() && how.place {
        before.extend(words(&original));
    }
    let hdr_lost = was_hdr && layer.is_none();
    Ok(Finished {
        bytes: put_together(main, before, layer, &original),
        ext: "jpg",
        hdr_lost,
    })
}

/// With no side longer than `long` (0: as it is). Never made bigger.
fn smaller(img: RgbaImage, long: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    if long == 0 || w.max(h) <= long {
        return img;
    }
    let side = |s: u32| {
        let s = u64::from(s) * u64::from(long) + u64::from(w.max(h)) / 2;
        (s / u64::from(w.max(h))).max(1) as u32
    };
    let mut out = RgbaImage::new(side(w), side(h));
    let done = fast_image_resize::Resizer::new().resize(&img, &mut out, None);
    if done.is_err() {
        return image::imageops::thumbnail(&img, side(w), side(h));
    }
    out
}

/// The camera's notes with nothing about the place in them.
fn without_place(mut raw: Vec<u8>) -> Option<Vec<u8>> {
    let t = Tiff::new(&raw)?;
    let mut blank = Vec::new();
    for e in t.entries(t.long(4)? as usize) {
        if e.tag == 0x8825 {
            let list = t.long(e.at + 8)? as usize;
            let all = t.entries(list);
            blank.push((list, 2 + all.len() * 12));
            blank.extend(all.iter().map(|e| (e.data, e.bytes())));
        }
    }
    for (at, long) in blank {
        let to = at.saturating_add(long).min(raw.len());
        raw.get_mut(at..to)?.fill(0);
    }
    Some(raw)
}

/// The parts of a JPEG before its picture: each marker and what's in it. And where they end.
pub(super) fn parts(jpeg: &[u8]) -> (Vec<(u8, &[u8])>, usize) {
    let mut out = Vec::new();
    let mut at = 2;
    if !jpeg.starts_with(&[0xff, 0xd8]) {
        return (out, 0);
    }
    while let Some(&[0xff, kind]) = jpeg.get(at..at + 2) {
        if kind == 0xff {
            at += 1;
            continue;
        }
        if kind == 0xda || kind == 0xd9 {
            break;
        }
        let Some(&[a, b]) = jpeg.get(at + 2..at + 4) else {
            break;
        };
        let long = usize::from(u16::from_be_bytes([a, b]));
        let Some(inside) = jpeg.get(at + 4..at + 2 + long) else {
            break;
        };
        out.push((kind, inside));
        at += 2 + long;
    }
    (out, at)
}

fn part(out: &mut Vec<u8>, kind: u8, inside: &[u8]) {
    // (longer than a part can be: left out rather than breaking the file)
    let Ok(long) = u16::try_from(inside.len() + 2) else {
        return;
    };
    out.extend([0xff, kind]);
    out.extend(long.to_be_bytes());
    out.extend(inside);
}

/// Title, rating, keywords: kept, unless something in there would no longer be true, or shows
/// the photo as it was.
fn words(original: &[u8]) -> Option<Vec<u8>> {
    let gone: [&[u8]; 9] = [
        b"Thumbnails",
        b"GDepth",
        b"GImage",
        b"Container",
        b"MotionPhoto",
        b"MicroVideo",
        b"GPano",
        b"HasExtendedXMP",
        b"mwg-rs",
    ];
    parts(original)
        .0
        .into_iter()
        .find(|(k, d)| *k == 0xe1 && d.starts_with(XMP))
        .filter(|(_, d)| !gone.iter().any(|g| holds(d, g)))
        .map(|(_, d)| d.to_vec())
}

fn holds(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// The brightness layer of an Ultra HDR photo: a second, smaller JPEG behind the first.
pub(super) fn gain_map(jpeg: &[u8]) -> Option<&[u8]> {
    let mut at = 2;
    for (kind, inside) in parts(jpeg).0 {
        if kind == 0xe2 && inside.starts_with(MPF) {
            let index = at + 4 + MPF.len();
            return pictures(jpeg, index).into_iter().find(|g| {
                holds(&g[..g.len().min(65536)], b"hdr-gain-map")
                    || holds(&g[..g.len().min(65536)], ISO_HDR)
            });
        }
        at += 4 + inside.len();
    }
    None
}

/// The other pictures a JPEG's index says are in the same file. `index`: where it starts.
fn pictures(jpeg: &[u8], index: usize) -> Vec<&[u8]> {
    let Some(t) = jpeg.get(index..).and_then(Tiff::new) else {
        return Vec::new();
    };
    let Some(first) = t.long(4) else {
        return Vec::new();
    };
    let Some(e) = t
        .entries(first as usize)
        .into_iter()
        .find(|e| e.tag == 0xb002)
    else {
        return Vec::new();
    };
    (1..(e.count as usize / 16).min(16))
        .filter_map(|n| {
            let from = e.data + n * 16;
            let (size, at) = (t.long(from + 4)? as usize, t.long(from + 8)? as usize);
            let start = index.checked_add(at)?;
            jpeg.get(start..start.checked_add(size)?)
                .filter(|p| at > 0 && p.starts_with(&[0xff, 0xd8]))
        })
        .collect()
}

/// The layer, turned and cropped like the photo.
fn edited_layer(layer: &[u8], edit: &Edit, long: u32) -> Option<Vec<u8>> {
    let img = image::load_from_memory_with_format(layer, image::ImageFormat::Jpeg).ok()?;
    let grey = !img.color().has_color();
    // (its own turn is the photo's, which was already turned upright)
    let img = DynamicImage::ImageRgba8(smaller(edit.shape(img.into_rgba8()), long));
    let mut out = Vec::new();
    let to = JpegEncoder::new_with_quality(&mut out, QUALITY);
    let (w, h) = (img.width(), img.height());
    if grey {
        to.write_image(&img.into_luma8(), w, h, image::ExtendedColorType::L8)
    } else {
        to.write_image(&img.into_rgb8(), w, h, image::ExtendedColorType::Rgb8)
    }
    .ok()?;
    let mut done = vec![0xff, 0xd8];
    // (how bright it goes is written beside it)
    for (kind, inside) in parts(layer).0 {
        if (kind == 0xe1 && inside.starts_with(XMP)) || (kind == 0xe2 && !inside.starts_with(MPF)) {
            part(&mut done, kind, inside);
        }
    }
    done.extend(&out[2..]);
    Some(done)
}

fn put_together(
    main: Vec<u8>,
    before: Vec<Vec<u8>>,
    layer: Option<Vec<u8>>,
    original: &[u8],
) -> Vec<u8> {
    let mut out = vec![0xff, 0xd8];
    for b in &before {
        part(&mut out, 0xe1, b);
    }
    let Some(layer) = layer else {
        out.extend(&main[2..]);
        return out;
    };
    let words = format!(
        concat!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
            r#"<rdf:Description rdf:about="" xmlns:Container="http://ns.google.com/photos/1.0/container/" "#,
            r#"xmlns:Item="http://ns.google.com/photos/1.0/container/item/" "#,
            r#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0">"#,
            r#"<Container:Directory><rdf:Seq>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{}"/></rdf:li>"#,
            r#"</rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#
        ),
        layer.len()
    );
    part(&mut out, 0xe1, &[XMP, words.as_bytes()].concat());
    for (kind, inside) in parts(original).0 {
        if kind == 0xe2 && inside.starts_with(ISO_HDR) {
            part(&mut out, kind, inside);
        }
    }
    // the index of the two pictures: places counted from just after its own name
    let index = out.len() + 4 + MPF.len();
    let long = 8 + 2 + 3 * 12 + 4 + 2 * 16;
    let total = index + long + main.len() - 2;
    let mut i = Vec::with_capacity(long);
    i.extend(b"MM\0\x2a\0\0\0\x08\0\x03");
    let entry = |i: &mut Vec<u8>, tag: u16, kind: u16, count: u32, v: [u8; 4]| {
        i.extend(tag.to_be_bytes());
        i.extend(kind.to_be_bytes());
        i.extend(count.to_be_bytes());
        i.extend(v);
    };
    entry(&mut i, 0xb000, 7, 4, *b"0100");
    entry(&mut i, 0xb001, 4, 1, 2u32.to_be_bytes());
    entry(&mut i, 0xb002, 7, 32, 50u32.to_be_bytes());
    i.extend([0; 4]);
    for (what, size, at) in [(0x0003_0000u32, total, 0), (0, layer.len(), total - index)] {
        i.extend(what.to_be_bytes());
        i.extend((size as u32).to_be_bytes());
        i.extend((at as u32).to_be_bytes());
        i.extend([0; 4]);
    }
    part(&mut out, 0xe2, &[MPF, &i].concat());
    out.extend(&main[2..]);
    out.extend(layer);
    out
}

/// What the camera wrote, made true again for the edited photo: upright, the new size, and
/// without the old preview and the maker's private notes.
fn camera_notes(path: &Path, (w, h): (u32, u32)) -> Option<Vec<u8>> {
    if super::file_types::is_raw(path) {
        let mut raw = super::raw::notes_for_a_copy(path)?;
        clean(&mut raw, w, h)?;
        return (raw.len() < 65000).then_some(raw);
    }
    let f = std::fs::File::open(path).ok()?;
    let exif = exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(&mut std::io::BufReader::new(f))
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()?;
    let mut raw = exif.buf().to_vec();
    clean(&mut raw, w, h)?;
    // (what a JPEG part has room for)
    (raw.len() < 65000).then_some(raw)
}

fn clean(raw: &mut Vec<u8>, w: u32, h: u32) -> Option<()> {
    let t = Tiff::new(raw)?;
    let main = t.long(4)? as usize;
    let mut set: Vec<(Entry, u32)> = Vec::new();
    let mut blank: Vec<(usize, usize)> = Vec::new();
    for e in t.entries(main) {
        match e.tag {
            0x0112 => set.push((e, 1)),
            0x0100 => set.push((e, w)),
            0x0101 => set.push((e, h)),
            0x8769 => {
                for e in t.entries(t.long(e.at + 8)? as usize) {
                    match e.tag {
                        0xa002 => set.push((e, w)),
                        0xa003 => set.push((e, h)),
                        0x927c => blank.push((e.data, e.bytes())),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    // the preview: a second list, after the first
    let end = main + 2 + t.entries(main).len() * 12;
    let next = t.long(end)? as usize;
    let mut preview = Vec::new();
    if next > 0 {
        let all = t.entries(next);
        let find = |tag| all.iter().find(|e| e.tag == tag);
        // (as a JPEG, or as strips of plain pixels)
        for (at, long) in [(0x0201, 0x0202), (0x0111, 0x0117)] {
            if let (Some(a), Some(l)) = (find(at), find(long)) {
                for n in 0..a.count.min(l.count) as usize {
                    preview.push((t.number(a, n)? as usize, t.number(l, n)? as usize));
                }
            }
        }
    }
    let big = t.big;
    for (e, v) in set {
        let at = e.data;
        let bytes = match (e.kind, big) {
            (3, true) => (v as u16).to_be_bytes().to_vec(),
            (3, false) => (v as u16).to_le_bytes().to_vec(),
            (4, true) => v.to_be_bytes().to_vec(),
            (4, false) => v.to_le_bytes().to_vec(),
            _ => continue,
        };
        raw.get_mut(at..at + bytes.len())?.copy_from_slice(&bytes);
    }
    raw.get_mut(end..end + 4)?.fill(0);
    for (at, long) in blank.into_iter().chain(preview.iter().copied()) {
        let to = at.saturating_add(long).min(raw.len());
        if at < to {
            raw[at..to].fill(0);
        }
    }
    // (usually the preview is last: then its empty place needn't be kept either)
    if let Some((at, long)) = preview.last()
        && at.saturating_add(*long).saturating_add(8) >= raw.len()
        && *at > end + 4
    {
        raw.truncate(*at);
    }
    Some(())
}

/// Enough of the TIFF format to find things in it.
pub(super) struct Tiff<'a> {
    raw: &'a [u8],
    pub(super) big: bool,
}

pub(super) struct Entry {
    pub(super) tag: u16,
    kind: u16,
    count: u32,
    /// Where the entry is, and where its value is.
    pub(super) at: usize,
    pub(super) data: usize,
}

impl Entry {
    pub(super) fn bytes(&self) -> usize {
        let one = match self.kind {
            3 | 8 => 2,
            4 | 9 | 11 => 4,
            5 | 10 | 12 => 8,
            _ => 1,
        };
        (self.count as usize).saturating_mul(one)
    }
}

impl<'a> Tiff<'a> {
    pub(super) fn new(raw: &'a [u8]) -> Option<Self> {
        let big = match raw.get(..4)? {
            b"MM\0\x2a" => true,
            b"II\x2a\0" => false,
            _ => return None,
        };
        Some(Tiff { raw, big })
    }

    pub(super) fn short(&self, at: usize) -> Option<u16> {
        let b = self.raw.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if self.big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    pub(super) fn long(&self, at: usize) -> Option<u32> {
        let b = self.raw.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if self.big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    fn number(&self, e: &Entry, n: usize) -> Option<u32> {
        match e.kind {
            3 => self.short(e.data + n * 2).map(u32::from),
            4 => self.long(e.data + n * 4),
            _ => None,
        }
    }

    pub(super) fn entries(&self, list: usize) -> Vec<Entry> {
        let n = self.short(list).unwrap_or(0) as usize;
        (0..n)
            .map_while(|i| {
                let at = list + 2 + i * 12;
                let mut e = Entry {
                    tag: self.short(at)?,
                    kind: self.short(at + 2)?,
                    count: self.long(at + 4)?,
                    at,
                    data: at + 8,
                };
                self.long(at + 8)?;
                if e.bytes() > 4 {
                    e.data = self.long(at + 8)? as usize;
                }
                Some(e)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::edit::{Crop, Light};
    use super::super::metadata;
    use super::*;

    fn le(v: &mut Vec<u8>, tag: u16, kind: u16, count: u32, value: u32) {
        v.extend(tag.to_le_bytes());
        v.extend(kind.to_le_bytes());
        v.extend(count.to_le_bytes());
        v.extend(value.to_le_bytes());
    }

    /// Notes as a camera writes them: lying on its side, with a preview and private notes.
    fn notes() -> Vec<u8> {
        let mut v = b"II\x2a\0\x08\0\0\0".to_vec();
        v.extend(3u16.to_le_bytes());
        le(&mut v, 0x010f, 2, 4, u32::from_le_bytes(*b"Cam\0"));
        le(&mut v, 0x0112, 3, 1, 6);
        le(&mut v, 0x8769, 4, 1, 50);
        v.extend(92u32.to_le_bytes());
        assert_eq!(v.len(), 50);
        v.extend(3u16.to_le_bytes());
        le(&mut v, 0x927c, 7, 7, 122);
        le(&mut v, 0xa002, 4, 1, 100);
        le(&mut v, 0xa003, 4, 1, 60);
        v.extend([0; 4]);
        assert_eq!(v.len(), 92);
        v.extend(2u16.to_le_bytes());
        le(&mut v, 0x0201, 4, 1, 129);
        le(&mut v, 0x0202, 4, 1, 7);
        v.extend([0; 4]);
        assert_eq!(v.len(), 122);
        v.extend(b"private");
        v.extend(b"preview");
        v
    }

    fn jpeg(w: u32, h: u32, extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let img =
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 2) as u8, (y * 3) as u8, 90]));
        let mut j = Vec::new();
        JpegEncoder::new_with_quality(&mut j, 95)
            .write_image(&img, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let mut out = vec![0xff, 0xd8];
        for (k, d) in extra {
            part(&mut out, *k, d);
        }
        out.extend(&j[2..]);
        out
    }

    fn file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        std::fs::write(&p, bytes).unwrap();
        (d, p)
    }

    fn half() -> Edit {
        Edit {
            crop: Crop {
                x: 0.5,
                y: 0.0,
                w: 0.5,
                h: 1.0,
            },
            ..Edit::default()
        }
    }

    #[test]
    fn keeps_what_the_camera_wrote_but_not_the_old_preview() {
        let all = [EXIF, &notes()].concat();
        let title = [XMP, b"<xmp:Rating>5</xmp:Rating>"].concat();
        let (_d, p) = file("a.jpg", &jpeg(100, 60, &[(0xe1, all), (0xe1, title)]));
        let f = finish(&p, &half()).unwrap();
        assert_eq!(f.ext, "jpg");
        for secret in [&b"private"[..], b"preview"] {
            assert!(
                !holds(&f.bytes, secret),
                "what was cropped out must be gone"
            );
        }
        assert!(holds(&f.bytes, b"Rating"));
        std::fs::write(&p, &f.bytes).unwrap();
        let e = exif::Reader::new()
            .read_from_container(&mut std::io::BufReader::new(
                std::fs::File::open(&p).unwrap(),
            ))
            .unwrap();
        let v = |tag| {
            e.get_field(tag, exif::In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
        };
        // (it was on its side: 60 × 100 upright, and half of that's width is left)
        assert_eq!(v(exif::Tag::Orientation), Some(1));
        assert_eq!(v(exif::Tag::PixelXDimension), Some(30));
        assert_eq!(v(exif::Tag::PixelYDimension), Some(100));
        assert_eq!(
            image::image_dimensions(&p).unwrap(),
            (30, 100),
            "upright in the file itself"
        );
        assert!(e.get_field(exif::Tag::Make, exif::In::PRIMARY).is_some());
        assert!(!holds(&words(&[]).unwrap_or_default(), b"x"));
    }

    #[test]
    fn keeps_the_hdr_layer_and_shapes_it_the_same() {
        let gain = jpeg(
            50,
            30,
            &[(
                0xe1,
                [XMP, br#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:GainMapMax="2.3""#]
                    .concat(),
            )],
        );
        let main = jpeg(100, 60, &[]);
        let whole = put_together(main, vec![], Some(gain.clone()), &[]);
        assert_eq!(
            gain_map(&whole),
            Some(&gain[..]),
            "finds the layer it wrote"
        );
        // (a place put in the photo makes it longer: the layer is still found)
        let mut placed = whole.clone();
        for at in [Some((-16.9, 145.8)), Some((1.5, 2.5)), None] {
            placed = crate::engine::place_in::with_place(&placed, at).unwrap();
            assert_eq!(gain_map(&placed), Some(&gain[..]));
        }
        let (_d, p) = file("hdr.jpg", &whole);
        assert!(metadata::hdr_kind(&p).is_some());
        let mut e = half();
        e.light = Light {
            warmth: 0.4,
            ..Light::default()
        };
        let f = finish(&p, &e).unwrap();
        assert!(!f.hdr_lost);
        let layer = gain_map(&f.bytes).expect("still there");
        assert!(holds(layer, b"GainMapMax=\"2.3\""));
        let l = image::load_from_memory(layer).unwrap();
        assert_eq!((l.width(), l.height()), (25, 30));
        std::fs::write(&p, &f.bytes).unwrap();
        assert_eq!(image::image_dimensions(&p).unwrap(), (50, 60));
        assert_eq!(metadata::hdr_kind(&p), Some(metadata::Hdr::GainMapJpeg));
    }

    #[test]
    fn a_png_stays_a_png_and_see_through() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("a.png");
        image::RgbaImage::from_pixel(20, 10, image::Rgba([200, 10, 10, 100]))
            .save(&p)
            .unwrap();
        let f = finish(&p, &half()).unwrap();
        assert_eq!(f.ext, "png");
        let i = image::load_from_memory(&f.bytes).unwrap().into_rgba8();
        assert_eq!(i.dimensions(), (10, 10));
        assert_eq!(i.get_pixel(3, 3).0, [200, 10, 10, 100]);
    }

    #[test]
    fn a_copy_says_nothing_of_the_place_when_asked() {
        // one list with a camera, and one with a place
        let mut t: Vec<u8> = b"II*\0\x08\0\0\0".to_vec();
        t.extend([2, 0]);
        t.extend([0x0f, 1, 2, 0, 3, 0, 0, 0, b'M', b'e', 0, 0]);
        t.extend([0x25, 0x88, 4, 0, 1, 0, 0, 0, 38, 0, 0, 0]);
        t.extend([0; 4]);
        t.extend([1, 0, 2, 0, 5, 0, 1, 0, 0, 0, 56, 0, 0, 0, 0, 0, 0, 0]);
        t.extend([17, 0, 0, 0, 1, 0, 0, 0]);
        let out = without_place(t.clone()).unwrap();
        assert_eq!(out.len(), t.len());
        assert_eq!(out[..38], t[..38]);
        assert!(out[38..].iter().all(|b| *b == 0));
        let none = t[..34].to_vec();
        // (damaged: no notes at all, rather than a place that was asked to go)
        assert!(without_place(none).is_none());
        let big = RgbaImage::new(4000, 3000);
        assert_eq!(smaller(big.clone(), 2048).dimensions(), (2048, 1536));
        assert_eq!(smaller(big, 0).dimensions(), (4000, 3000));
        assert_eq!(smaller(RgbaImage::new(5000, 1), 100).dimensions(), (100, 1));
    }

    #[test]
    fn broken_files_give_an_error_and_never_a_crash() {
        let all = [EXIF, &notes()].concat();
        let good = jpeg(100, 60, &[(0xe1, all)]);
        for cut in (0..good.len()).step_by(7) {
            let mut bad = good.clone();
            bad[cut] ^= 0xff;
            let _ = parts(&bad);
            let _ = gain_map(&bad);
            let mut n = notes();
            let at = cut % n.len();
            n[at] ^= 0xff;
            let _ = clean(&mut n, 5, 5);
            let _ = pictures(&n, 0);
        }
        let (_d, p) = file("no.jpg", b"not a photo");
        assert!(finish(&p, &half()).is_err());
        assert!(!editable(Path::new("a.gif")) && !same_kind(Path::new("a.heic")));
    }
}
