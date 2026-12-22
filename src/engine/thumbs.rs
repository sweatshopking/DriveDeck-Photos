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

/// Opens a picture the right way up.
pub fn decode(path: &Path) -> Option<DynamicImage> {
    let mut d = ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = d.orientation().ok();
    let mut img = DynamicImage::from_decoder(d).ok()?;
    if let Some(o) = orientation {
        img.apply_orientation(o);
    }
    Some(img)
}

/// The large (512 px) thumbnail of a local picture: from the cache when it's up to date, else
/// made now. None when it can't be read (a failure is noted, so it isn't retried every time).
pub fn large(t: &Thumbnailer, path: &Path) -> Option<PathBuf> {
    let size = ThumbnailSize::XLarge;
    let out = t.get_thumbnail_path(path, size);
    if out.exists() && t.is_thumbnail_up_to_date(path) {
        return Some(out);
    }
    if t.is_failed(path) {
        return None;
    }
    let fp = FlatpakPathBuf::build(path, path);
    match decode(path) {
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

        let junk = t.join("junk.jpg");
        std::fs::write(&junk, b"not a picture").unwrap();
        assert!(large(&th, &junk).is_none());
        assert!(th.is_failed(&junk), "noted as failed");
        std::fs::remove_dir_all(&t).unwrap();
    }
}
