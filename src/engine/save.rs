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
use image::{DynamicImage, GenericImageView, ImageEncoder, RgbaImage};

use super::develop;
use super::edit::{Edit, to_rgba8};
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
    /// It had 16 bits a colour, and has 8 now.
    pub depth_lost: bool,
    /// It had a few seconds of video inside. They'd still show what was cropped out or painted
    /// over, so they're left out.
    pub video_lost: bool,
}

fn ext_of(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase()
}

fn transparent(img: &DynamicImage) -> bool {
    match img {
        DynamicImage::ImageRgba8(img) => img.pixels().any(|p| p[3] != 255),
        DynamicImage::ImageRgba16(img) => img.pixels().any(|p| p[3] != 65535),
        DynamicImage::ImageLumaA8(img) => img.pixels().any(|p| p[1] != 255),
        DynamicImage::ImageLumaA16(img) => img.pixels().any(|p| p[1] != 65535),
        _ => false,
    }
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
                | "jxl"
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
                depth_lost: false,
                video_lost: false,
            });
        }
    }
    let (img, colours) = match &edit.raw {
        Some(how) => {
            let photo = develop::Photo::open(path, None).ok_or(tr!("This photo can't be read."))?;
            let ready = photo.ready(how);
            drop(photo);
            (DynamicImage::ImageRgba16(ready.developed(edit)), None)
        }
        None => thumbs::decode_with_colours(path).ok_or(tr!("This photo can't be read."))?,
    };
    let want_png = how.png.or(edit.raw.map(|d| d.deep).filter(|deep| *deep));
    let left = edit.after_raw();
    let to_do = if edit.raw.is_some() { &left } else { edit };
    let clear = img.color().has_alpha() && transparent(&img);
    let was_hdr = super::metadata::hdr_kind(path).is_some();
    let colour = img.color();
    let deep = colour.bytes_per_pixel() / colour.channel_count() > 1;
    let png_hint = want_png.unwrap_or(ext == "png" || clear);
    let img = if deep && (png_hint || edit.raw.is_some()) {
        // (as fine as it was, when only its size and kind change)
        let edited = if *to_do == Edit::default() {
            img
        } else {
            DynamicImage::ImageRgba16(to_do.apply_deep(img.into_rgba16()))
        };
        smaller_deep(&edited, how.long)
    } else {
        DynamicImage::ImageRgba8(smaller(to_do.apply(img.into_rgba8()), how.long))
    };
    let video_lost = super::motion::inside(path);
    let clear = clear && transparent(&img);
    let png = want_png.unwrap_or(ext == "png" || clear);
    let size = img.dimensions();
    let img = if png && !clear {
        match img {
            DynamicImage::ImageRgba8(img) => {
                DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).into_rgb8())
            }
            DynamicImage::ImageRgba16(img) => {
                DynamicImage::ImageRgb16(DynamicImage::ImageRgba16(img).into_rgb16())
            }
            img => img,
        }
    } else {
        img
    };
    let mut exif = camera_notes(path, size);
    if !how.place {
        exif = exif.and_then(without_place);
    }
    if png {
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
        if how.place
            && let Some(w) = std::fs::read(path).ok().and_then(|o| words_of(path, &o))
        {
            png_words(&mut out, &w[XMP.len()..]);
        }
        return Ok(Finished {
            bytes: out,
            ext: "png",
            hdr_lost: was_hdr,
            depth_lost: false,
            video_lost,
        });
    }

    // (a JPEG has no see-through parts: white there, as on paper)
    let mut img = match img {
        DynamicImage::ImageRgba16(img) => to_rgba8(&img),
        img => img.into_rgba8(),
    };
    if clear {
        for p in img.pixels_mut() {
            let a = u32::from(p[3]);
            for c in 0..3 {
                p[c] = ((u32::from(p[c]) * a + 255 * (255 - a)) / 255) as u8;
            }
            p[3] = 255;
        }
    }
    let original = std::fs::read(path).map_err(|e| e.to_string())?;
    let turn = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&original))
        .and_then(|mut d| image::ImageDecoder::orientation(&mut d))
        .ok();
    // (the layer belongs to the camera's own picture)
    let layer = gain_map(&original)
        .filter(|_| edit.raw.is_none())
        .and_then(|g| edited_layer(g, turn, edit, how.long));
    // (only turned: its own numbers in another order, which loses nothing)
    let turned = turn
        .filter(|_| jpeg && how.long == 0)
        .and_then(|t| super::turning::turned(&original, edit, t, size));
    let main = if let Some(turned) = turned {
        let mut main = vec![0xff, 0xd8];
        for (kind, inside) in parts(&original).0 {
            if kind == 0xe2 && inside.starts_with(b"ICC_PROFILE\0") {
                part(&mut main, kind, inside);
            }
        }
        main.extend(&turned[2..]);
        main
    } else {
        let rgb = DynamicImage::ImageRgba8(img).into_rgb8();
        let mut main = Vec::new();
        let mut to = JpegEncoder::new_with_quality(&mut main, QUALITY);
        if let Some(c) = colours {
            let _ = to.set_icc_profile(c);
        }
        to.write_image(&rgb, size.0, size.1, image::ExtendedColorType::Rgb8)
            .map_err(|e| e.to_string())?;
        main
    };

    let mut before = Vec::new();
    if let Some(e) = exif {
        before.push([EXIF, &e].concat());
    }
    let mut told = None;
    if how.place {
        if layer.is_some() {
            told = carried(&original);
        } else {
            // (what a JPEG part has room for)
            before.extend(words_of(path, &original).filter(|w| w.len() < 65000));
        }
    }
    let hdr_lost = was_hdr && layer.is_none();
    Ok(Finished {
        bytes: put_together(main, before, layer, told.as_deref(), &original),
        ext: "jpg",
        hdr_lost,
        // (a JPEG never has more)
        depth_lost: false,
        video_lost,
    })
}

/// The size with no side longer than `long`. None: it's no bigger.
fn size_for((w, h): (u32, u32), long: u32) -> Option<(u32, u32)> {
    if long == 0 || w.max(h) <= long {
        return None;
    }
    let side = |s: u32| {
        let s = u64::from(s) * u64::from(long) + u64::from(w.max(h)) / 2;
        (s / u64::from(w.max(h))).max(1) as u32
    };
    Some((side(w), side(h)))
}

/// With 16 bits a colour.
fn smaller_deep(img: &DynamicImage, long: u32) -> DynamicImage {
    let img = match size_for((img.width(), img.height()), long) {
        Some((w, h)) => &img.resize_exact(w, h, image::imageops::FilterType::CatmullRom),
        None => img,
    };
    match img.color().has_alpha() {
        true => DynamicImage::ImageRgba16(img.to_rgba16()),
        false => DynamicImage::ImageRgb16(img.to_rgb16()),
    }
}

/// With no side longer than `long` (0: as it is). Never made bigger.
fn smaller(img: RgbaImage, long: u32) -> RgbaImage {
    let Some((w, h)) = size_for(img.dimensions(), long) else {
        return img;
    };
    let mut out = RgbaImage::new(w, h);
    let done = fast_image_resize::Resizer::new().resize(&img, &mut out, None);
    if done.is_err() {
        return image::imageops::thumbnail(&img, w, h);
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

/// What other apps wrote about a photo, for a copy of it.
fn words_of(path: &Path, original: &[u8]) -> Option<Vec<u8>> {
    if super::jxl::is(path) {
        // (mostly packed in there)
        return words(&super::jxl::notes(path).1);
    }
    words(original)
}

/// Title, rating, keywords: kept, unless something in there would no longer be true, or shows
/// the photo as it was: then only what people write.
fn words(original: &[u8]) -> Option<Vec<u8>> {
    let gone: [&[u8]; 14] = [
        b"Orientation",
        b"PixelXDimension",
        b"PixelYDimension",
        b"ImageWidth",
        b"camera-raw-settings",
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
    // (another kind of file may say more in there than is true of a copy)
    if let Some(all) = xmp(original)
        && !gone.iter().any(|g| holds(all, g))
    {
        let end = b"</rdf:RDF>";
        let at = all.windows(end.len()).rposition(|w| w == end);
        if let Some((at, more)) = at.zip(older_words(original)) {
            return Some([XMP, &all[..at], more.as_bytes(), &all[at..]].concat());
        }
        return Some([XMP, all].concat());
    }
    let only = carried(original)?;
    Some([XMP, START.as_bytes(), only.as_bytes(), END.as_bytes()].concat())
}

const START: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#;
const END: &str = "</rdf:RDF></x:xmpmeta>";

fn xmp(jpeg: &[u8]) -> Option<&[u8]> {
    let all = parts(jpeg).0.into_iter();
    all.filter(|(k, _)| *k == 0xe1)
        .find_map(|(_, d)| d.strip_prefix(XMP))
}

/// The notes in any other kind of file, which has them as plain text: a phone's may have some about
/// its HDR layer too.
fn packets(file: &[u8]) -> Vec<&[u8]> {
    if file.starts_with(&[0xff, 0xd8]) {
        return xmp(file).into_iter().collect();
    }
    const END: &[u8] = b"</x:xmpmeta>";
    let find = |from: usize, what: &[u8]| {
        let rest = &file[from..];
        Some(from + rest.windows(what.len()).position(|w| w == what)?)
    };
    let (mut all, mut at) = (Vec::new(), 0);
    while let Some(start) = find(at, b"<x:xmpmeta")
        && let Some(end) = find(start, END)
        && all.len() < 8
    {
        at = end + END.len();
        all.push(&file[start..at]);
    }
    all
}

/// Puts notes into a finished PNG, right after its first part.
fn png_words(png: &mut Vec<u8>, xmp: &[u8]) {
    const AFTER: usize = 8 + 4 + 4 + 13 + 4;
    let inside = [b"iTXtXML:com.adobe.xmp\0\0\0\0\0", xmp].concat();
    let mut crc = u32::MAX;
    for b in &inside {
        crc ^= u32::from(*b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    let long = (inside.len() - 4) as u32;
    let part = [&long.to_be_bytes()[..], &inside, &(!crc).to_be_bytes()].concat();
    if png.len() > AFTER {
        png.splice(AFTER..AFTER, part);
    }
}

/// What people write in a photo with other apps (stars, tags, title, description, whose it is), as
/// a block of its own for new notes. Nothing else of the old ones: that was about the old picture.
fn carried(original: &[u8]) -> Option<String> {
    let mut all = packets(original).into_iter().filter_map(carried_in);
    let told = all.find(|s| !s.is_empty());
    match older_words(original) {
        Some(more) => Some(told.unwrap_or_default() + &more),
        None => told,
    }
}

/// Words that are only there the older way go along the newer one, as a block for the notes.
fn older_words(original: &[u8]) -> Option<String> {
    if !super::motion::said(original).tags.is_empty() {
        return None;
    }
    let notes = super::metadata::read_exif(&mut std::io::Cursor::new(original));
    let all = super::iptc::tags(original, notes.as_ref());
    let words: String = all
        .iter()
        .map(|t| {
            let t = t.replace('&', "&amp;").replace('<', "&lt;");
            format!("<rdf:li>{}</rdf:li>", t.replace('>', "&gt;"))
        })
        .collect();
    (!words.is_empty()).then(|| {
        format!(
            r#"<rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:subject><rdf:Bag>{words}</rdf:Bag></dc:subject></rdf:Description>"#
        )
    })
}

fn carried_in(xmp: &[u8]) -> Option<String> {
    const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
    const XML: &str = "http://www.w3.org/XML/1998/namespace";
    const BASIC: &str = "http://ns.adobe.com/xap/1.0/";
    const PEOPLE: [&str; 8] = [
        "http://purl.org/dc/elements/1.1/",
        "http://ns.adobe.com/xap/1.0/rights/",
        "http://ns.adobe.com/lightroom/1.0/",
        "http://ns.adobe.com/photoshop/1.0/",
        "http://iptc.org/std/Iptc4xmpCore/1.0/xmlns/",
        "http://ns.microsoft.com/photo/1.0/",
        "http://ns.microsoft.com/photo/1.0",
        "http://www.digikam.org/ns/1.0/",
    ];
    let text = std::str::from_utf8(xmp).ok()?;
    let text = text.trim_matches(|c: char| c == '\0' || c == '\u{feff}' || c.is_whitespace());
    let doc = roxmltree::Document::parse(text).ok()?;
    let ours = |space: Option<&str>, name: &str| match space {
        Some(BASIC) => ["Rating", "Label"].contains(&name),
        Some(s) => PEOPLE.contains(&s) && name != "DocumentAncestors" && name != "History",
        None => false,
    };
    let known = |space: Option<&str>| {
        space.is_none_or(|s| s == RDF || s == XML || s == BASIC || PEOPLE.contains(&s))
    };
    let (mut names, mut says, mut lists) = (Vec::new(), String::new(), String::new());
    let mut spaces = |n: roxmltree::Node| {
        for s in n.namespaces() {
            // (what isn't used here isn't named either)
            if let Some(p) = s.name().filter(|_| known(Some(s.uri())) && s.uri() != XML) {
                let one = (p.to_string(), s.uri().to_string());
                if !names.contains(&one) {
                    names.push(one);
                }
            }
        }
    };
    let is = |n: &roxmltree::Node| n.has_tag_name((RDF, "Description"));
    for d in doc.descendants().filter(is) {
        // (one inside something else is part of that)
        if !d.parent().is_some_and(|p| p.has_tag_name((RDF, "RDF"))) {
            continue;
        }
        spaces(d);
        for a in d.attributes().filter(|a| ours(a.namespace(), a.name())) {
            says.push(' ');
            says.push_str(&text[a.range()]);
        }
        for e in d.children().filter(|e| e.is_element()) {
            let all = |n: roxmltree::Node| {
                known(n.tag_name().namespace()) && n.attributes().all(|a| known(a.namespace()))
            };
            let name = e.tag_name();
            if ours(name.namespace(), name.name()) && e.descendants().all(all) {
                e.descendants().for_each(&mut spaces);
                lists.push_str(&text[e.range()]);
            }
        }
    }
    if says.is_empty() && lists.is_empty() {
        return None;
    }
    // (one short name for two things: can't be told apart when they're put together)
    let twice = |(n, (p, _)): (usize, &(String, String))| names[..n].iter().any(|x| x.0 == *p);
    if names.iter().enumerate().any(twice) || names.iter().any(|(p, u)| p == "rdf" && u != RDF) {
        return None;
    }
    let names: String = names
        .iter()
        .filter(|(p, _)| p != "rdf")
        .map(|(p, u)| format!(r#" xmlns:{p}="{u}""#))
        .collect();
    Some(format!(
        r#"<rdf:Description rdf:about=""{names}{says}>{lists}</rdf:Description>"#
    ))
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
pub(super) fn pictures(jpeg: &[u8], index: usize) -> Vec<&[u8]> {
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

/// The layer, turned and cropped like the photo. `turn`: how the photo lies in its file; the layer
/// lies the same way, whatever it says itself.
fn edited_layer(
    layer: &[u8],
    turn: Option<image::metadata::Orientation>,
    edit: &Edit,
    long: u32,
) -> Option<Vec<u8>> {
    let mut img = image::load_from_memory_with_format(layer, image::ImageFormat::Jpeg).ok()?;
    let grey = !img.color().has_color();
    if let Some(t) = turn {
        img.apply_orientation(t);
    }
    let mut img = img.into_rgba8();
    for p in &edit.gone {
        p.heal(&mut img);
    }
    if let Some(s) = &edit.sky {
        s.sky.plain(&mut img, super::hdr::no_gain(layer)?);
    }
    if let Some(b) = &edit.blur {
        b.front.lay(&mut img, b.much, true);
    }
    if !edit.marks.is_empty() {
        edit.cover(&mut img, super::hdr::no_gain(layer)?);
    }
    let img = DynamicImage::ImageRgba8(smaller(edit.shape(img), long));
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
    told: Option<&str>,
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
    let hdr = format!(
        concat!(
            r#"<rdf:Description rdf:about="" xmlns:Container="http://ns.google.com/photos/1.0/container/" "#,
            r#"xmlns:Item="http://ns.google.com/photos/1.0/container/item/" "#,
            r#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0">"#,
            r#"<Container:Directory><rdf:Seq>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li>"#,
            r#"<rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{}"/></rdf:li>"#,
            r#"</rdf:Seq></Container:Directory></rdf:Description>"#
        ),
        layer.len()
    );
    // (more than there's room for: the picture's own is what counts)
    let told = told.filter(|t| t.len() < 60_000).unwrap_or_default();
    let words = [START, &hdr, told, END].concat();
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
    let exif = if super::jxl::is(path) {
        super::metadata::loose_exif(super::jxl::notes(path).0?)?
    } else {
        let f = std::fs::File::open(path).ok()?;
        super::metadata::read_exif(&mut std::io::BufReader::new(f))?
    };
    let fits = |mut raw: Vec<u8>| {
        clean(&mut raw, w, h)?;
        // (what a JPEG part has room for)
        (raw.len() < 65000).then_some(raw)
    };
    // (of a TIFF that's the whole file, picture and all: only the notes themselves then)
    let tiff = std::fs::File::open(path).and_then(|f| is_tiff(&f)).ok()?;
    let as_they_are = (!tiff).then(|| fits(exif.buf().to_vec())).flatten();
    // (too big, or put together in a way that can't be made safe: what counts of them, written anew)
    as_they_are.or_else(|| fits(super::raw::kept(&exif)?))
}

fn is_tiff(mut f: &std::fs::File) -> std::io::Result<bool> {
    let mut start = [0; 4];
    std::io::Read::read_exact(&mut f, &mut start)?;
    Ok(matches!(&start, b"II*\0" | b"MM\0*" | b"II+\0" | b"MM\0+"))
}

fn clean(raw: &mut Vec<u8>, w: u32, h: u32) -> Option<()> {
    let t = Tiff::new(raw)?;
    let main = t.long(4)? as usize;
    let mut set: Vec<(Entry, u32)> = Vec::new();
    let mut blank: Vec<(usize, usize)> = Vec::new();
    // (where what they say is)
    let mut used: Vec<(usize, usize)> = Vec::new();
    for e in t.entries(main) {
        used.push((e.data, e.bytes()));
        match e.tag {
            0x0112 => set.push((e, 1)),
            0x0100 => set.push((e, w)),
            0x0101 => set.push((e, h)),
            0x8769 => {
                let inside = t.long(e.at + 8)? as usize;
                used.push((inside, 2));
                for e in t.entries(inside) {
                    used.push((e.data, e.bytes()));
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
    // (some programs forget to say whether there is one: something else is there then)
    if used
        .iter()
        .any(|(at, long)| *at < end + 4 && at.saturating_add(*long) > end)
    {
        return None;
    }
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
    fn stars_and_tags_stay_with_an_edited_png_and_its_copies() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("scan.png");
        let mut png = std::io::Cursor::new(Vec::new());
        (DynamicImage::new_rgb8(40, 20))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut png = png.into_inner();
        let other = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:h="http://example.com/h/" h:Layer="1"/></rdf:RDF></x:xmpmeta>"#;
        let ours = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:h="http://example.com/h/" h:Layer="1" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#;
        png_words(&mut png, other.as_bytes());
        png_words(&mut png, ours.as_bytes());
        std::fs::write(&f, &png).unwrap();
        assert_eq!(
            crate::engine::metadata::from_path(&f).unwrap().stars,
            Some(4)
        );
        let turned = Edit {
            turns: 1,
            ..Edit::default()
        };
        for png in [true, false] {
            let how = How {
                png: Some(png),
                long: 0,
                place: true,
            };
            let made = finish_as(&f, &turned, &how).unwrap();
            assert!(!holds(&made.bytes, b"Layer"));
            let to = d.path().join(format!("to.{}", made.ext));
            std::fs::write(&to, &made.bytes).unwrap();
            assert_eq!(image::image_dimensions(&to).unwrap(), (20, 40));
            assert_eq!(
                crate::engine::metadata::from_path(&to).unwrap().stars,
                Some(4)
            );
        }
    }

    #[test]
    fn older_words_stay_with_an_edited_photo_too() {
        use crate::engine::iptc::tests::{note, part as photoshop};
        let words = [note(2, 25, b"Tom & Zo\xeb"), note(2, 25, b"<3")].concat();
        let stars = concat!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
            r#"<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="4"/></rdf:RDF></x:xmpmeta>"#
        );
        let said = (0xe1, [XMP, stars.as_bytes()].concat());
        for (more, had) in [(vec![], None), (vec![said], Some(4))] {
            let all = [vec![(0xed, photoshop(&words))], more].concat();
            let (_d, p) = file("old.jpg", &jpeg(100, 60, &all));
            // (twice: what was saved can be edited again)
            for _ in 0..2 {
                std::fs::write(&p, finish(&p, &half()).unwrap().bytes).unwrap();
                let m = crate::engine::metadata::from_path(&p).unwrap();
                assert_eq!(
                    (m.stars, m.tags),
                    (had, vec!["Tom & Zoë".into(), "<3".into()])
                );
            }
        }
    }

    #[test]
    fn a_png_copy_keeps_sixteen_bits() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("scan.png");
        let img = image::ImageBuffer::from_pixel(40, 20, image::Rgb([257u16, 300, 65000]));
        DynamicImage::ImageRgb16(img).save(&f).unwrap();
        let how = How {
            png: Some(true),
            long: 20,
            place: true,
        };
        let made = finish_as(&f, &Edit::default(), &how).unwrap();
        let back = image::load_from_memory(&made.bytes).unwrap();
        assert!(!made.depth_lost && (back.width(), back.height()) == (20, 10));
        assert_eq!(
            back.as_rgb16().unwrap().get_pixel(5, 5).0,
            [257, 300, 65000]
        );
        let turned = Edit {
            turns: 1,
            ..Edit::default()
        };
        let made = finish(&f, &turned).unwrap();
        assert!(!made.depth_lost && !made.hdr_lost);
        assert!(matches!(
            image::load_from_memory(&made.bytes).unwrap().color(),
            image::ColorType::Rgb16
        ));
    }

    #[test]
    fn a_developed_raw_is_saved_beside_the_original() {
        if !develop::there() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("one.dng");
        let raw = develop::tests::made_up(320, 200, develop::tests::scene(320, 200));
        std::fs::write(&file, &raw).unwrap();
        let mut edit = Edit {
            raw: Some(develop::Develop::default()),
            crop: Crop {
                w: 0.5,
                ..Crop::ALL
            },
            ..Edit::default()
        };
        edit.light.exposure = -0.3;
        let made = finish(&file, &edit).unwrap();
        assert_eq!(made.ext, "jpg");
        let jpeg = image::load_from_memory(&made.bytes).unwrap();
        assert_eq!((jpeg.width(), jpeg.height()), (160, 200));
        edit.raw = Some(develop::Develop {
            deep: true,
            ..develop::Develop::default()
        });
        let made = finish(&file, &edit).unwrap();
        assert_eq!(made.ext, "png");
        let png = image::load_from_memory(&made.bytes).unwrap();
        assert_eq!(png.color(), image::ColorType::Rgb16);
        let many: std::collections::HashSet<u16> = png.to_rgb16().pixels().map(|p| p[1]).collect();
        assert!(many.len() > 2000, "{}", many.len());
        // (the same picture, and darker than without the exposure)
        let mean = |i: &DynamicImage| {
            let i = i.to_rgb8();
            i.pixels().map(|p| f64::from(p[1])).sum::<f64>() / f64::from(i.width() * i.height())
        };
        assert!((mean(&png) - mean(&jpeg)).abs() < 1.5);
        edit.light.exposure = 0.0;
        let plain = finish(&file, &edit).unwrap();
        assert!(mean(&image::load_from_memory(&plain.bytes).unwrap()) > mean(&png) + 5.0);
        assert!(std::fs::read(&file).unwrap() == raw);
    }

    #[test]
    fn edited_deep_png_keeps_sixteen_bits_but_jpeg_does_not() {
        let d = tempfile::tempdir().unwrap();
        let deep = d.path().join("deep.png");
        let source = image::ImageBuffer::from_fn(40, 20, |x, y| {
            image::Rgb([
                (x * 1501 + y * 11) as u16,
                (x * 31 + y * 2901) as u16,
                (x * 701 + y * 503) as u16,
            ])
        });
        DynamicImage::ImageRgb16(source).save(&deep).unwrap();
        let edit = Edit {
            light: Light {
                exposure: 0.15,
                ..Light::default()
            },
            ..Edit::default()
        };
        let png = finish_as(
            &deep,
            &edit,
            &How {
                png: Some(true),
                ..How::default()
            },
        )
        .unwrap();
        assert_eq!(png.ext, "png");
        assert!(!png.depth_lost);
        let decoded = image::load_from_memory(&png.bytes).unwrap();
        assert_eq!(decoded.color(), image::ColorType::Rgb16);
        assert_ne!(
            *decoded.as_rgb16().unwrap().get_pixel(20, 10),
            image::Rgb([
                20 * 1501 + 10 * 11,
                20 * 31 + 10 * 2901,
                20 * 701 + 10 * 503
            ])
        );

        let jpeg = finish_as(
            &deep,
            &edit,
            &How {
                png: Some(false),
                ..How::default()
            },
        )
        .unwrap();
        assert_eq!(jpeg.ext, "jpg");
        assert!(!jpeg.depth_lost);
        assert_eq!(
            image::load_from_memory(&jpeg.bytes).unwrap().color(),
            image::ColorType::Rgb8
        );

        let shallow = d.path().join("shallow.png");
        DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            40,
            20,
            image::Rgb([20, 30, 40]),
        ))
        .save(&shallow)
        .unwrap();
        let shallow = finish_as(
            &shallow,
            &edit,
            &How {
                png: Some(true),
                ..How::default()
            },
        )
        .unwrap();
        assert!(!shallow.depth_lost);
        assert_eq!(
            image::load_from_memory(&shallow.bytes).unwrap().color(),
            image::ColorType::Rgb8
        );
    }

    #[test]
    fn a_copy_of_a_tiff_holds_nothing_of_the_picture() {
        let make = exif::Field {
            tag: exif::Tag::Make,
            ifd_num: exif::In::PRIMARY,
            value: exif::Value::Ascii(vec![b"Scanner".to_vec()]),
        };
        let mut w = exif::experimental::Writer::new();
        w.push_field(&make);
        let mut file = std::io::Cursor::new(Vec::new());
        w.write(&mut file, true).unwrap();
        let mut file = file.into_inner();
        file.extend(b"what was cut away");
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("letter.tif");
        std::fs::write(&f, &file).unwrap();
        let notes = camera_notes(&f, (10, 10)).unwrap();
        let has = |what: &[u8]| notes.windows(what.len()).any(|w| w == what);
        assert!(has(b"Scanner") && !has(b"cut away"));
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
    fn oddly_written_notes_still_say_when_it_was_taken() {
        let when = b"2026:12:14 06:42:10\0";
        // (after the list not a word on whether there's a second one: right there it goes on)
        let mut odd = b"II\x2a\0\x08\0\0\0".to_vec();
        odd.extend(1u16.to_le_bytes());
        le(&mut odd, 0x8769, 4, 1, 42);
        odd.extend(when);
        assert_eq!(odd.len(), 42);
        odd.extend(1u16.to_le_bytes());
        le(&mut odd, 0x9003, 2, 20, 22);
        // (or it ends there)
        let mut ends = b"II\x2a\0\x2c\0\0\0".to_vec();
        ends.extend(when);
        ends.extend([0; 2]);
        ends.extend(1u16.to_le_bytes());
        le(&mut ends, 0x9003, 2, 20, 8);
        assert_eq!(ends.len(), 44);
        ends.extend(1u16.to_le_bytes());
        le(&mut ends, 0x8769, 4, 1, 30);
        // (the preview is said to be further than there is)
        let mut far = b"II\x2a\0\x08\0\0\0\x02\0".to_vec();
        le(&mut far, 0x010f, 2, 4, u32::from_le_bytes(*b"Cam\0"));
        le(&mut far, 0x8769, 4, 1, 58);
        far.extend(76u32.to_le_bytes());
        assert_eq!(far.len(), 38);
        far.extend(when);
        far.extend(1u16.to_le_bytes());
        le(&mut far, 0x9003, 2, 20, 38);
        far.extend([0; 4]);
        assert_eq!(far.len(), 76);
        far.extend(2u16.to_le_bytes());
        le(&mut far, 0x0111, 4, 2, 9_000_000);
        le(&mut far, 0x0117, 4, 2, 9_000_000);
        far.extend([0; 4]);
        for (name, notes) in [("goes on", odd), ("ends", ends), ("too far", far)] {
            let all = [EXIF, &notes].concat();
            let (_d, p) = file("a.jpg", &jpeg(100, 60, &[(0xe1, all)]));
            let taken = |p: &Path| metadata::from_path(p).unwrap().taken_local;
            let was = taken(&p);
            assert!(was.is_some(), "{name}");
            std::fs::write(&p, finish(&p, &half()).unwrap().bytes).unwrap();
            assert_eq!(taken(&p), was, "{name}");
        }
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
        let whole = put_together(main, vec![], Some(gain.clone()), None, &[]);
        assert_eq!(
            gain_map(&whole),
            Some(&gain[..]),
            "finds the layer it wrote"
        );
        // (a place put in the photo makes it longer: the layer is still found)
        let mut placed = whole.clone();
        for at in [Some((47.6, -122.4)), Some((1.5, 2.5)), None] {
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
    fn a_photo_on_its_side_keeps_its_layer_and_what_people_wrote() {
        // (the camera's notes here say it's on its side; the layer is bright at one end only)
        let mut g = image::GrayImage::new(50, 30);
        for (x, _, p) in g.enumerate_pixels_mut() {
            p[0] = if x < 25 { 250 } else { 5 };
        }
        let mut gain = Vec::new();
        JpegEncoder::new_with_quality(&mut gain, 95)
            .write_image(&g, 50, 30, image::ExtendedColorType::L8)
            .unwrap();
        let mut layer = vec![0xff, 0xd8];
        part(
            &mut layer,
            0xe1,
            &[
                XMP,
                br#"xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/""#,
            ]
            .concat(),
        );
        layer.extend(&gain[2..]);
        let told = concat!(
            r#"<rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" "#,
            r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:c="http://example.com/c/" "#,
            r#"xmp:Rating="4" xmp:CreatorTool="old" c:Crop="secret">"#,
            r#"<dc:subject><rdf:Bag><rdf:li>Beach &amp; sea</rdf:li></rdf:Bag></dc:subject>"#,
            r#"<c:Where>secret</c:Where></rdf:Description>"#
        );
        let notes = [EXIF, &notes()].concat();
        let main = jpeg(100, 60, &[]);
        let whole = put_together(main, vec![notes], Some(layer), Some(told), &[]);
        let (_d, p) = file("side.jpg", &whole);
        let img = thumbs::decode(&p).unwrap();
        assert_eq!((img.width(), img.height()), (60, 100), "it's on its side");
        let (map, turn) = (image::load_from_memory(gain_map(&whole).unwrap()), {
            let mut d =
                image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(&whole)).unwrap();
            image::ImageDecoder::orientation(&mut d).unwrap()
        });
        let mut right = map.unwrap();
        right.apply_orientation(turn);
        let light = Edit {
            light: Light {
                warmth: 0.4,
                ..Light::default()
            },
            ..Edit::default()
        };
        // (twice: what was saved can be edited again)
        for _ in 0..2 {
            let f = finish(&p, &light).unwrap();
            assert!(!f.hdr_lost && !f.video_lost);
            let l = image::load_from_memory(gain_map(&f.bytes).unwrap()).unwrap();
            assert_eq!((l.width(), l.height()), (30, 50));
            let (l, right) = (l.into_luma8(), right.to_luma8());
            for (x, y) in [(15, 5), (15, 45)] {
                assert!(l.get_pixel(x, y)[0].abs_diff(right.get_pixel(x, y)[0]) < 20);
            }
            let said = crate::engine::motion::said(&f.bytes);
            assert_eq!(
                (said.stars, said.tags),
                (Some(4), vec!["Beach & sea".into()])
            );
            let new = xmp(&f.bytes).unwrap();
            assert!(!holds(new, b"secret") && !holds(new, b"old"));
            roxmltree::Document::parse(std::str::from_utf8(new).unwrap()).unwrap();
            std::fs::write(&p, &f.bytes).unwrap();
        }
    }

    #[test]
    fn whats_painted_over_is_gone_from_the_layer_too() {
        // (a bright sign on dark, in the layer as well)
        let mut g = image::GrayImage::from_pixel(100, 60, image::Luma([0]));
        for (x, y, p) in g.enumerate_pixels_mut() {
            if (40..60).contains(&x) && (25..35).contains(&y) {
                p[0] = 255;
            }
        }
        let mut gain = Vec::new();
        JpegEncoder::new_with_quality(&mut gain, 95)
            .write_image(&g, 100, 60, image::ExtendedColorType::L8)
            .unwrap();
        let mut layer = vec![0xff, 0xd8];
        let says = br#"<x hdrgm:GainMapMin="0" hdrgm:GainMapMax="2" hdrgm:Gamma="1" hdrgm:OffsetSDR="0" hdrgm:OffsetHDR="0" hdrgm:HDRCapacityMin="0" hdrgm:HDRCapacityMax="2" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/"/>"#;
        part(&mut layer, 0xe1, &[XMP, says].concat());
        layer.extend(&gain[2..]);
        let whole = put_together(jpeg(200, 120, &[]), vec![], Some(layer), None, &[]);
        let (_d, p) = file("sign.jpg", &whole);
        let e = Edit {
            marks: vec![crate::engine::edit::Mark {
                pen: crate::engine::edit::Pen::Pen,
                colour: [0, 0, 0],
                width: 0.25,
                points: vec![(0.35, 0.5), (0.65, 0.5)],
            }],
            ..Edit::default()
        };
        let f = finish(&p, &e).unwrap();
        let l = image::load_from_memory(gain_map(&f.bytes).unwrap()).unwrap();
        assert!(l.into_luma8().pixels().all(|p| p[0] < 12));
        // the same when it's taken out
        let blue = image::RgbaImage::from_pixel(60, 40, image::Rgba([10, 20, 220, 255]));
        let e = Edit {
            gone: vec![std::sync::Arc::new(crate::engine::eraser::Patch {
                at: (70, 40),
                of: (200, 120),
                picture: blue,
                shown: None,
                marks: vec![],
                by: "",
            })],
            ..Edit::default()
        };
        let f = finish(&p, &e).unwrap();
        assert!(!f.hdr_lost);
        let l = image::load_from_memory(gain_map(&f.bytes).unwrap()).unwrap();
        assert!(l.into_luma8().pixels().all(|p| p[0] < 14));
        let i = image::load_from_memory(&f.bytes).unwrap().into_rgb8();
        assert!(i.get_pixel(100, 60)[2] > 190 && i.get_pixel(100, 60)[0] < 40);
    }

    #[test]
    fn a_video_inside_is_left_out_and_that_is_said() {
        let video = [&[0, 0, 0, 24][..], b"ftypmp42", &[7; 4000]].concat();
        let notes = format!(
            concat!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
                r#"<rdf:Description rdf:about="" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" "#,
                r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="3" GCamera:MicroVideo="1" "#,
                r#"GCamera:MicroVideoOffset="{}"/></rdf:RDF></x:xmpmeta>"#
            ),
            video.len()
        );
        let still = jpeg(100, 60, &[(0xe1, [XMP, notes.as_bytes()].concat())]);
        let (_d, p) = file("moves.jpg", &[still, video].concat());
        let f = finish(&p, &half()).unwrap();
        assert!(f.video_lost);
        assert!(!holds(&f.bytes, b"ftyp") && !holds(&f.bytes, b"MicroVideo"));
        // (but its stars stay)
        assert_eq!(crate::engine::motion::said(&f.bytes).stars, Some(3));
        let (_d, p) = file("plain.jpg", &jpeg(100, 60, &[]));
        assert!(!finish(&p, &half()).unwrap().video_lost);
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
