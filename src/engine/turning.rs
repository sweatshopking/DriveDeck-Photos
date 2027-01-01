// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Turns and mirrors a JPEG without making it a JPEG once more: its own numbers are put in another
//! order, by libjpeg-turbo, which is built into Photos.

use image::{DynamicImage, Rgba, RgbaImage, metadata::Orientation};
use turbojpeg_sys as tj;

use super::edit::Edit;

/// Exact or not at all (most photos can be, those with an odd size can't), without what's written beside the picture (that's put in
/// again where it's made true), and as small as it goes.
const HOW: u32 = tj::TJXOPT_PERFECT | tj::TJXOPT_COPYNONE | tj::TJXOPT_OPTIMIZE;

/// The library's number for what turns the picture as it lies in the file into the edited one.
/// None: more is done to it than that.
fn op(edit: &Edit, lies: Orientation) -> Option<std::ffi::c_int> {
    let only = Edit {
        turns: edit.turns,
        mirrored: edit.mirrored,
        ..Edit::default()
    };
    if *edit != only || !edit.shapes() {
        return None;
    }
    // (tried on a picture of six pixels, rather than reckoned)
    let six = RgbaImage::from_fn(3, 2, |x, y| Rgba([(x + 3 * y) as u8 * 40, 0, 0, 255]));
    let six = DynamicImage::ImageRgba8(six);
    let mut upright = six.clone();
    upright.apply_orientation(lies);
    let wanted = edit.shape(upright.into_rgba8());
    let ways: [fn(&DynamicImage) -> DynamicImage; 8] = [
        |i| i.clone(),
        |i| i.fliph(),
        |i| i.flipv(),
        |i| i.rotate90().fliph(),
        |i| i.rotate270().fliph(),
        |i| i.rotate90(),
        |i| i.rotate180(),
        |i| i.rotate270(),
    ];
    ways.iter()
        .position(|w| w(&six).into_rgba8() == wanted)
        .and_then(|n| n.try_into().ok())
}

/// The turned JPEG, without its notes. `lies`: how its notes say it lies. None: it can't be done
/// this way.
pub fn turned(jpeg: &[u8], edit: &Edit, lies: Orientation, size: (u32, u32)) -> Option<Vec<u8>> {
    let op = op(edit, lies)?;
    // SAFETY: `jpeg` and `how` outlive the call, and what it gives is copied, and given back with its own function
    let out = unsafe {
        let handle = tj::tjInitTransform();
        if handle.is_null() {
            return None;
        }
        let mut how = tj::tjtransform {
            r: tj::tjregion {
                x: 0,
                y: 0,
                w: 0,
                h: 0,
            },
            op,
            options: HOW as _,
            data: std::ptr::null_mut(),
            customFilter: None,
        };
        let (mut to, mut n) = (std::ptr::null_mut(), 0);
        let long = jpeg.len() as _;
        let went = tj::tjTransform(handle, jpeg.as_ptr(), long, 1, &mut to, &mut n, &mut how, 0);
        let out = (went == 0 && !to.is_null())
            .then(|| std::slice::from_raw_parts(to, n as usize).to_vec());
        tj::tjFree(to);
        tj::tjDestroy(handle);
        out?
    };
    // (as the edited photo is to be, or not at all)
    let read =
        image::ImageReader::with_format(std::io::Cursor::new(&out), image::ImageFormat::Jpeg);
    (read.into_dimensions().ok()? == size).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x * 3) as u8, (y * 4) as u8, ((x / 8 + y / 8) * 30) as u8])
        });
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&img)
            .unwrap();
        out
    }

    #[test]
    fn every_turn_is_the_right_one_and_loses_nothing() {
        let was = jpeg(96, 64);
        let read = |b: &[u8]| image::load_from_memory(b).unwrap();
        for lies in 1..=8 {
            let lies = Orientation::from_exif(lies).unwrap();
            for turns in 0..4 {
                for mirrored in [false, true] {
                    let e = Edit {
                        turns,
                        mirrored,
                        ..Edit::default()
                    };
                    let mut upright = read(&was);
                    upright.apply_orientation(lies);
                    let want = e.shape(upright.into_rgba8());
                    let got = turned(&was, &e, lies, want.dimensions());
                    if turns == 0 && !mirrored {
                        assert!(got.is_none());
                        continue;
                    }
                    let got = read(&got.unwrap()).into_rgba8();
                    // (the colours are spread out from fewer pixels, which goes either way round)
                    let off = got.as_raw().iter().zip(want.as_raw());
                    let off = off.map(|(a, b)| a.abs_diff(*b)).max().unwrap();
                    assert!(off <= 3, "{lies:?} {turns} {mirrored}: {off}");
                }
            }
        }
        // four times around is the very same picture
        let once = Edit {
            turns: 1,
            ..Edit::default()
        };
        let mut now = was.clone();
        for n in 0..4 {
            let size = if n % 2 == 0 { (64, 96) } else { (96, 64) };
            now = turned(&now, &once, Orientation::NoTransforms, size).unwrap();
        }
        assert_eq!(read(&now), read(&was));
    }

    #[test]
    fn what_cannot_be_exact_is_left_to_the_other_way() {
        let once = Edit {
            turns: 1,
            ..Edit::default()
        };
        let as_is = Orientation::NoTransforms;
        assert!(turned(&jpeg(101, 67), &once, as_is, (67, 101)).is_none());
        assert!(turned(b"no jpeg", &once, as_is, (1, 1)).is_none());
        let mut more = once.clone();
        more.light.exposure = 0.2;
        assert!(op(&more, as_is).is_none());
    }
}
