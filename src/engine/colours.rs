// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a photo's colour profile says. iPhones and many cameras have redder reds and greener
//! greens than the web's sRGB, and write the same numbers for them: shown as if they were sRGB,
//! such a photo looks pale. The windows draw in sRGB, so that's what a photo is made into; the
//! colours outside it go on a layer of their own, where the screen has them (`hdr::wide`).

use image::DynamicImage;
use moxcms::{
    ColorProfile, DataColorSpace, Layout, TransferCharacteristics, Transform8BitExecutor,
    TransformOptions,
};
use std::sync::Arc;

/// One that can be used: for red, green and blue, and up to white only.
fn known(icc: &[u8]) -> Option<ColorProfile> {
    let p = ColorProfile::new_from_slice(icc).ok()?;
    // (HDR ones go far above white: made into sRGB, all of the photo would be nearly black)
    let bright = p.cicp.is_some_and(|c| {
        matches!(
            c.transfer_characteristics,
            TransferCharacteristics::Smpte2084 | TransferCharacteristics::Hlg
        )
    });
    (p.color_space == DataColorSpace::Rgb && !bright).then_some(p)
}

/// How red, green and blue become light, one after the other. None: it isn't that simple a kind.
pub(super) fn curves(icc: &[u8]) -> Option<[[f32; 256]; 3]> {
    let p = known(icc)?;
    if !p.is_matrix_shaper() {
        return None;
    }
    let mut out = [[0f32; 256]; 3];
    for (o, c) in out.iter_mut().zip([&p.red_trc, &p.green_trc, &p.blue_trc]) {
        let c = c.as_ref()?.make_linear_evaluator().ok()?;
        for (v, o) in o.iter_mut().enumerate() {
            // (a gamma's own rounding can go a hair below nothing)
            *o = c.evaluate_value(v as f32 / 255.0);
        }
    }
    let fine = out.iter().flatten().all(|v| (-0.01..=1.01).contains(v));
    fine.then(|| out.map(|c| c.map(|v| v.clamp(0.0, 1.0))))
}

/// The photo as sRGB. Untouched when it's that already, or its profile can't be used.
pub fn to_srgb(img: DynamicImage, icc: Option<&[u8]>) -> DynamicImage {
    let layout = if img.color().has_alpha() {
        Layout::Rgba
    } else {
        Layout::Rgb
    };
    // (a damaged profile: as if there were none, never the end of the thread)
    let way = std::panic::catch_unwind(|| {
        let (from, to) = (known(icc?)?, ColorProfile::new_srgb());
        let make = |l| from.create_transform_8bit(l, &to, l, TransformOptions::default());
        let plain = same(&*make(Layout::Rgb).ok()?);
        (!plain).then(|| make(layout).ok()).flatten()
    });
    let Ok(Some(t)) = way else {
        return img;
    };
    match layout {
        Layout::Rgba => {
            let mut i = img.into_rgba8();
            all(&t, &mut i, 4);
            DynamicImage::ImageRgba8(i)
        }
        _ => {
            let mut i = img.into_rgb8();
            all(&t, &mut i, 3);
            DynamicImage::ImageRgb8(i)
        }
    }
}

/// A picture in sRGB, in the numbers of another profile. As it is, when that can't be used.
pub fn from_srgb(mut img: image::RgbImage, icc: &[u8]) -> image::RgbImage {
    let way = std::panic::catch_unwind(|| {
        let (to, from) = (known(icc)?, ColorProfile::new_srgb());
        let how = TransformOptions::default();
        from.create_transform_8bit(Layout::Rgb, &to, Layout::Rgb, how)
            .ok()
    });
    if let Ok(Some(t)) = way {
        all(&t, &mut img, 3);
    }
    img
}

/// Nobody would see a difference: it's sRGB under another name.
fn same(t: &moxcms::Transform8BitExecutor) -> bool {
    let steps = [0u8, 32, 64, 128, 192, 255];
    let mut from = Vec::new();
    for r in steps {
        for g in steps {
            for b in steps {
                from.extend([r, g, b]);
            }
        }
    }
    let mut to = vec![0; from.len()];
    t.transform(&from, &mut to).is_ok() && from.iter().zip(&to).all(|(a, b)| a.abs_diff(*b) <= 3)
}

/// A few rows at a time, on a few threads.
fn all(t: &Arc<Transform8BitExecutor>, pixels: &mut [u8], each: usize) {
    const PIXELS: usize = 4096;
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 6));
    let some = (pixels.len() / each).div_ceil(threads).max(1) * each;
    std::thread::scope(|s| {
        let parts = pixels.chunks_mut(some).map(|part| {
            s.spawn(move || {
                let mut was = Vec::with_capacity(PIXELS * each);
                for p in part.chunks_mut(PIXELS * each) {
                    was.clear();
                    was.extend_from_slice(p);
                    // (it only fails for sizes that don't fit together, which these do)
                    let _ = t.transform(&was, p);
                }
            })
        });
        // (all of them started first; one that failed leaves its part as it was)
        for t in parts.collect::<Vec<_>>() {
            let _ = t.join();
        }
    });
}

/// P3's profile, for the photos that only give its number.
pub(super) fn p3() -> Option<Vec<u8>> {
    let mut p = ColorProfile::new_display_p3();
    p.cicp = None;
    p.encode().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn one(p: [u8; 3], icc: &[u8]) -> [u8; 3] {
        let i = DynamicImage::ImageRgb8(RgbImage::from_pixel(5, 3, Rgb(p)));
        to_srgb(i, Some(icc)).into_rgb8().get_pixel(4, 2).0
    }

    #[test]
    fn there_and_back_again() {
        let p3 = p3().unwrap();
        let all = [[200, 90, 40], [70, 200, 130], [128, 128, 128]];
        for c in all {
            let i = RgbImage::from_pixel(40, 30, Rgb(c));
            let own = from_srgb(i, &p3);
            near(one(own.get_pixel(3, 3).0, &p3), c);
        }
        let i = RgbImage::from_pixel(4, 3, Rgb([1, 2, 3]));
        assert_eq!(from_srgb(i.clone(), b"nonsense"), i);
    }

    fn near(a: [u8; 3], b: [u8; 3]) {
        assert!(
            a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2),
            "{a:?} {b:?}"
        );
    }

    #[test]
    fn a_wide_photo_becomes_what_a_plain_screen_shows() {
        let p3 = p3().unwrap();
        near(one([255; 3], &p3), [255; 3]);
        near(one([0; 3], &p3), [0; 3]);
        near(one([128; 3], &p3), [128; 3]);
        // (as the standards have it: P3's own red is outside, a milder one is a stronger sRGB one)
        near(one([255, 0, 0], &p3), [255, 0, 0]);
        near(one([200, 100, 100], &p3), [214, 95, 98]);
        let adobe = ColorProfile::new_adobe_rgb().encode().unwrap();
        near(one([128; 3], &adobe), [128; 3]);
        near(one([100, 150, 100], &adobe), [66, 151, 97]);
    }

    #[test]
    fn what_is_plain_or_not_understood_stays_as_it_is() {
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        for icc in [&srgb[..], b"", b"not a profile", &srgb[..200]] {
            assert_eq!(one([200, 100, 50], icc), [200, 100, 50]);
        }
        // (an HDR one: far too dark if it were taken at its word)
        let pq = ColorProfile::new_bt2020_pq().encode().unwrap();
        assert_eq!(one([200, 100, 50], &pq), [200, 100, 50]);
        assert!(curves(&pq).is_none());
        // (damaged anywhere: no trouble, whatever comes out)
        let p3 = p3().unwrap();
        for at in 0..p3.len() {
            for v in [0, 1, 0x7f, 0xff] {
                let mut bad = p3.clone();
                bad[at] = v;
                one([200, 100, 50], &bad);
                curves(&bad);
            }
            one([200, 100, 50], &p3[..at]);
        }
        let i = DynamicImage::ImageRgb8(RgbImage::from_pixel(1, 1, Rgb([9, 8, 7])));
        assert_eq!(to_srgb(i.clone(), None), i);
    }

    #[test]
    fn every_pixel_is_done_and_what_can_be_seen_through_stays_so() {
        let p3 = p3().unwrap();
        let i = RgbaImage::from_fn(301, 97, |x, y| Rgba([200, 100, 100, (x + y) as u8]));
        let i = to_srgb(DynamicImage::ImageRgba8(i), Some(&p3)).into_rgba8();
        assert_eq!(i.dimensions(), (301, 97));
        for (x, y, p) in i.enumerate_pixels() {
            near([p.0[0], p.0[1], p.0[2]], [214, 95, 98]);
            assert_eq!(p.0[3], (x + y) as u8);
        }
    }
}
