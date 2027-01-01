// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Thumbnails in the desktop's shared cache (~/.cache/thumbnails, the freedesktop standard), so
//! the file manager and Photos make each one once. Written by Fotema's thumbnailify.

use drivedeck_core::tr;
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};

use image::{DynamicImage, ImageDecoder, ImageReader};

use super::flatpak_path::FlatpakPathBuf;
use super::thumbnailify::{ThumbnailQuality, ThumbnailSize, Thumbnailer};

pub fn cache_dir() -> PathBuf {
    drivedeck_core::core::cache_home().join("thumbnails")
}

/// Opens a picture the right way up, in the colours the windows draw in.
pub fn decode(path: &Path) -> Option<DynamicImage> {
    let (img, colours) = decode_with_colours(path)?;
    Some(super::colours::to_srgb(img, colours.as_deref()))
}

/// How much may be open at once: a photo is held whole while it's made smaller, 3 or 4 bytes a
/// pixel and twice over when it has to be turned, and several threads do that side by side.
pub struct Room {
    most: u64,
    /// Pixels open now, the next number to give out, and the one whose turn it is.
    now: Mutex<(u64, u64, u64)>,
    changed: Condvar,
}

/// A place in a `Room`, given back when it's dropped.
pub struct Place<'a>(&'a Room, u64);

impl Room {
    pub const fn new(most: u64) -> Self {
        Room {
            most,
            now: Mutex::new((0, 0, 0)),
            changed: Condvar::new(),
        }
    }

    /// Waits until there's room for this photo. In turn, so a big one isn't passed over for ever;
    /// one bigger than all the room goes in alone.
    pub fn for_photo(&self, path: &Path) -> Place<'_> {
        if crate::storage::files::is_online_only(path) {
            // (asking how big it is would fetch it: at most a small picture of it is looked at)
            return self.take(0);
        }
        if super::file_types::is_raw(path) {
            // (the whole file and the picture in it)
            return self.take(40_000_000);
        }
        if super::jxl::is(path) {
            let size = super::jxl::basics(path).map(|b| (b.w, b.h));
            return self.take(size.map_or(0, |(w, h)| u64::from(w) * u64::from(h)));
        }
        let size = if is_heif(path) {
            super::heif::size(path)
        } else {
            ImageReader::open(path)
                .ok()
                .and_then(|r| r.with_guessed_format().ok()?.into_dimensions().ok())
        };
        // (not known: a big phone photo)
        self.take(size.map_or(24_000_000, |(w, h)| u64::from(w) * u64::from(h)))
    }

    fn take(&self, pixels: u64) -> Place<'_> {
        let need = pixels.min(self.most);
        let mut n = self.now.lock().unwrap();
        let mine = n.1;
        n.1 += 1;
        while n.2 != mine || n.0 + need > self.most {
            n = self.changed.wait(n).unwrap();
        }
        n.0 += need;
        n.2 += 1;
        self.changed.notify_all();
        Place(self, need)
    }
}

impl Drop for Place<'_> {
    fn drop(&mut self) {
        self.0.now.lock().unwrap().0 -= self.1;
        self.0.changed.notify_all();
    }
}

static ROOM: Room = Room::new(100_000_000);

/// A photo as a PNG with every pixel, the right way up and in its own colours; and its size.
/// Nothing else of the file goes along: no place, no time, no camera.
pub fn full_png(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    use image::ImageEncoder;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let (img, colours) = decode_with_colours(path)?;
    // (what every program can read: 8 bits a colour)
    let img = if img.color().has_alpha() {
        DynamicImage::ImageRgba8(img.into_rgba8())
    } else {
        DynamicImage::ImageRgb8(img.into_rgb8())
    };
    let mut out = Vec::new();
    let mut png =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    if let Some(c) = colours {
        let _ = png.set_icc_profile(c);
    }
    let (w, h) = (img.width(), img.height());
    png.write_image(img.as_bytes(), w, h, img.color().into())
        .ok()?;
    Some((out, w, h))
}

/// Why a photo can't be shown, in plain words. (Asked on the thread that just tried.)
pub fn why_not(path: &Path) -> String {
    if !path.exists() {
        tr!("The file isn't there. The drive it's on may not be connected.")
    } else if crate::need::kind(path).is_some_and(|k| !crate::need::works(k)) {
        tr!("This photo can't be shown yet: your system is missing the part that opens this kind.")
    } else if let Some(why) = super::hevc::last().and_then(|w| super::hevc::words(w, false)) {
        why
    } else {
        tr!("This photo can't be read. The file may be damaged, or not all of it is here yet.")
    }
}

/// A picture the right way up, in its own numbers, and the colour profile they're meant in. (A damaged file can trip a reader
/// up: that's a photo that can't be read, never the end of the thread that tried.)
pub(crate) fn decode_with_colours(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    super::hevc::note(None);
    std::panic::catch_unwind(|| read(path)).unwrap_or_default()
}

fn is_heif(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str());
    ext.is_some_and(|e| {
        ["heic", "heif", "hif", "avif"]
            .iter()
            .any(|h| e.eq_ignore_ascii_case(h))
    })
}

fn read(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    if is_heif(path) {
        return super::heif::decode(path).map(|(i, c)| (DynamicImage::ImageRgba8(i), c));
    }
    if super::jxl::is(path) {
        return super::jxl::decode(path).map(|(i, c)| (i, c.filter(|c| for_rgb(c))));
    }
    if super::file_types::is_raw(path) {
        return super::raw::read(path).map(|i| (i, None));
    }
    let mut d = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = d.orientation().ok();
    let colours = d.icc_profile().ok().flatten();
    let mut img = DynamicImage::from_decoder(d).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some((img, colours.filter(|c| for_rgb(c))))
}

/// (Grey and print profiles don't fit the RGB it's made into.)
fn for_rgb(icc: &[u8]) -> bool {
    icc.get(16..20) == Some(b"RGB ")
}

/// The large (512 px) thumbnail of a local picture: from the cache when it's up to date, else
/// made now. None when it can't be read (a failure is noted, so it isn't retried every time).
pub fn large(t: &Thumbnailer, path: &Path) -> Option<PathBuf> {
    let size = ThumbnailSize::XLarge;
    let out = t.get_thumbnail_path(path, size);
    if out.exists() && t.is_thumbnail_up_to_date(&out, path) {
        return Some(out);
    }
    if t.is_failed(path) {
        return None;
    }
    // (it would be fetched for that: no failure either, it's made once it's here)
    if crate::storage::files::is_online_only(path) {
        return None;
    }
    let fp = FlatpakPathBuf::build(path, path);
    let video = super::file_types::is_supported_video(path);
    if crate::need::kind(path).is_some_and(|k| !crate::need::works(k)) {
        // (not its fault: tried again once the system can)
        return None;
    }
    // (videos that took too long, and what Windows can't open yet: tried again the next time Photos opens)
    static SLOW: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());
    let slow = || SLOW.lock().unwrap_or_else(|e| e.into_inner());
    if (video || cfg!(windows)) && slow().iter().any(|p| p == path) {
        return None;
    }
    let _place = (!video).then(|| ROOM.for_photo(path));
    let img = if video {
        match super::mpv::still(path, 512) {
            Ok(i) => Some(DynamicImage::ImageRgba8(i)),
            Err(super::mpv::NoStill::Broken) => None,
            Err(super::mpv::NoStill::NotNow) => {
                slow().push(path.to_path_buf());
                return None;
            }
        }
    } else if super::file_types::is_raw(path) {
        std::panic::catch_unwind(|| super::raw::quick(path)).unwrap_or_default()
    } else {
        decode(path)
    };
    if !video && img.is_none() && super::hevc::last() == Some(super::hevc::Why::Refused) {
        slow().push(path.to_path_buf());
        return None;
    }
    match img {
        Some(img) => t
            .generate_thumbnail(&fp, size, ThumbnailQuality::Normal, img)
            .ok()
            .map(|_| out),
        // (it ended Photos before, or Photos is closing: that says nothing for good)
        None if super::tried::notes().left_alone(path) => None,
        None => {
            let _ = t.write_failed_thumbnail(&fp);
            None
        }
    }
}

/// The thumbnail made of a file that isn't there any more, as it was at `modified`.
pub fn left_of(path: &Path, modified: i64) -> Option<PathBuf> {
    let t = Thumbnailer::build(&cache_dir()).get_thumbnail_path(path, ThumbnailSize::XLarge);
    let made = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&t).ok()?));
    let of = made.read_info().ok()?;
    let of = of.info().uncompressed_latin1_text.iter();
    let when = of.clone().find(|c| c.keyword == "Thumb::MTime")?;
    (when.text.parse() == Ok(modified)).then_some(t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_so_much_is_open_at_once_and_everyone_gets_a_turn() {
        use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
        let (room, now, peak) = (Room::new(100), AtomicU64::new(0), AtomicU64::new(0));
        std::thread::scope(|s| {
            for t in 0..8 {
                let (room, now, peak) = (&room, &now, &peak);
                s.spawn(move || {
                    for i in 0..60 {
                        // (now and again one bigger than all the room)
                        let want = if (t + i) % 13 == 0 { 500 } else { 20 + t * 5 };
                        let place = room.take(want);
                        peak.fetch_max(now.fetch_add(place.1, SeqCst) + place.1, SeqCst);
                        std::thread::yield_now();
                        now.fetch_sub(place.1, SeqCst);
                    }
                });
            }
        });
        assert!(peak.load(SeqCst) <= 100);
        assert_eq!(room.now.lock().unwrap().0, 0, "all given back");
    }

    #[test]
    fn a_copy_has_every_pixel_and_its_colours() {
        use image::ImageEncoder;
        let f = std::env::temp_dir().join(format!("ddp-copy-{}.jpg", std::process::id()));
        // (the least that says "an RGB profile")
        let mut icc = vec![0u8; 128];
        icc[16..20].copy_from_slice(b"RGB ");
        let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(
            std::fs::File::create(&f).unwrap(),
            95,
        );
        e.set_icc_profile(icc.clone()).unwrap();
        e.write_image(
            &[90; 300 * 200 * 3],
            300,
            200,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
        let (png, w, h) = full_png(&f).unwrap();
        assert_eq!((w, h), (300, 200));
        std::fs::write(&f, &png).unwrap();
        let (img, colours) = decode_with_colours(&f).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert_eq!((img.width(), img.height()), (300, 200));
        assert_eq!(colours, Some(icc));
        assert!(full_png(&f).is_none(), "gone: nothing, no crash");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn reads_heic_through_libheif() {
        use libheif_rs::{
            Channel, ColorSpace, CompressionFormat, HeifContext, Image, LibHeif, RgbChroma,
        };
        let lib = LibHeif::new();
        let Ok(mut enc) = lib.encoder_for_format(CompressionFormat::Hevc) else {
            eprintln!("no HEVC encoder here: skipped");
            return;
        };
        let (w, h) = (64u32, 32u32);
        let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).unwrap();
        img.create_plane(Channel::Interleaved, w, h, 8).unwrap();
        {
            let planes = img.planes_mut();
            let p = planes.interleaved.unwrap();
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let i = y * p.stride + x * 3;
                    p.data[i..i + 3].copy_from_slice(&[200, 40, 40]);
                }
            }
        }
        let mut ctx = HeifContext::new().unwrap();
        ctx.encode_image(&img, &mut enc, None).unwrap();
        let t = std::env::temp_dir().join(format!("ddp-heic-{}.heic", std::process::id()));
        ctx.write_to_file(t.to_str().unwrap()).unwrap();
        let back = decode(&t).expect("decoded").to_rgba8();
        assert_eq!(back.dimensions(), (w, h));
        let px = back.get_pixel(32, 16).0;
        assert!(px[0] > 150 && px[1] < 90 && px[2] < 90, "still red: {px:?}");
        std::fs::remove_file(&t).unwrap();
    }

    #[test]
    fn makes_then_reuses_a_thumbnail() {
        let t = std::env::temp_dir().join(format!("ddp-thumb-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        let pic = t.join("p.png");
        image::RgbImage::from_pixel(1600, 900, image::Rgb([10, 120, 200]))
            .save(&pic)
            .unwrap();
        let th = Thumbnailer::build(&t.join("cache"));
        let out = large(&th, &pic).expect("made");
        let img = image::open(&out).unwrap();
        assert!(img.width() <= 512 && img.height() <= 512 && img.width() > img.height());
        let made = std::fs::metadata(&out).unwrap().modified().unwrap();
        assert_eq!(large(&th, &pic).unwrap(), out);
        assert_eq!(
            std::fs::metadata(&out).unwrap().modified().unwrap(),
            made,
            "reused, not made again"
        );

        // (unreadable now, but the same size and date: only the cache can answer)
        let meta = std::fs::metadata(&pic).unwrap();
        std::fs::write(&pic, vec![0; meta.len() as usize]).unwrap();
        let f = std::fs::File::options().write(true).open(&pic).unwrap();
        f.set_modified(meta.modified().unwrap()).unwrap();
        assert_eq!(large(&th, &pic).unwrap(), out, "without reading the photo");

        let junk = t.join("junk.jpg");
        std::fs::write(&junk, b"not a picture").unwrap();
        assert!(large(&th, &junk).is_none());
        assert!(th.is_failed(&junk), "noted as failed");
        image::RgbImage::from_pixel(60, 40, image::Rgb([10, 120, 200]))
            .save(&junk)
            .unwrap();
        assert!(large(&th, &junk).is_some(), "it changed: tried again");
        let away = t.join("away.jpg");
        assert!(large(&th, &away).is_none() && !th.is_failed(&away));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
