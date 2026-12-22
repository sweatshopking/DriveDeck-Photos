// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Thumbnails in the desktop's shared cache (~/.cache/thumbnails, the freedesktop standard), so
//! the file manager and Photos make each one once. Written by Fotema's thumbnailify.

use std::path::{Path, PathBuf};

use image::{DynamicImage, ImageDecoder, ImageReader};

use super::flatpak_path::FlatpakPathBuf;
use super::thumbnailify::{ThumbnailQuality, ThumbnailSize, Thumbnailer};

pub fn cache_dir() -> PathBuf {
    drivedeck_core::core::cache_home().join("thumbnails")
}

/// HEIC/HEIF/AVIF through the system's libheif (which turns them upright itself).
fn decode_heif(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    use libheif_rs::{ColorSpace, HeifContext, LibHeif, RgbChroma};
    let ctx = HeifContext::read_from_file(path.to_str()?).ok()?;
    let handle = ctx.primary_image_handle().ok()?;
    let img = LibHeif::new()
        .decode(&handle, ColorSpace::Rgb(RgbChroma::Rgba), None)
        .ok()?;
    let planes = img.planes();
    let p = planes.interleaved?;
    let (w, h) = (p.width, p.height);
    let mut out = Vec::with_capacity(w as usize * h as usize * 4);
    for row in 0..h as usize {
        let start = row * p.stride;
        out.extend_from_slice(p.data.get(start..start + w as usize * 4)?);
    }
    let colours = handle.color_profile_raw().map(|c| c.data);
    image::RgbaImage::from_raw(w, h, out).map(|i| (DynamicImage::ImageRgba8(i), colours))
}

/// Opens a picture the right way up.
pub fn decode(path: &Path) -> Option<DynamicImage> {
    decode_with_colours(path).map(|d| d.0)
}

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

/// A picture the right way up, and the colour profile it's in.
pub(crate) fn decode_with_colours(path: &Path) -> Option<(DynamicImage, Option<Vec<u8>>)> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if matches!(ext.as_deref(), Some("heic" | "heif" | "hif" | "avif")) {
        return decode_heif(path);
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
    // (grey and print profiles don't fit the RGB it's made into)
    let colours = colours.filter(|c| c.get(16..20) == Some(b"RGB "));
    Some((img, colours))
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
    let fp = FlatpakPathBuf::build(path, path);
    let video = super::file_types::is_supported_video(path);
    if video && !super::mpv::there() {
        // (not its fault: tried again once there's a player)
        return None;
    }
    let img = if video {
        super::mpv::still(path, 512).map(DynamicImage::ImageRgba8)
    } else {
        decode(path)
    };
    match img {
        Some(img) => t
            .generate_thumbnail(&fp, size, ThumbnailQuality::Normal, img)
            .ok()
            .map(|_| out),
        None => {
            let _ = t.write_failed_thumbnail(&fp);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
