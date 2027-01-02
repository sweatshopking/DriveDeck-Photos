// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use image::Rgba;

/// A RAW photo as the simplest cameras write it (a DNG), 16 bits and not packed, with the camera's own picture after it.
/// `seen`: what's there, in the sensor's colours, 1 being the most it can tell.
pub(crate) fn made_up(w: usize, h: usize, seen: impl Fn(usize, usize) -> [f32; 3]) -> Vec<u8> {
    // (the white of its light is where red is half as strong as green, and blue two thirds)
    const WHITE: [f32; 3] = [0.5, 1.0, 0.66];
    let mut lists: Vec<(u16, u16, u32, Vec<u8>)> = Vec::new();
    let short = |v: &[u16]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    let long = |v: &[u32]| v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>();
    let part = |v: &[f32]| {
        v.iter()
            .flat_map(|v| [((v * 10000.0).round() as i32), 10000])
            .flat_map(i32::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    let text = |v: &str| [v.as_bytes(), &[0]].concat();
    let mut add = |tag, kind, n: usize, data| lists.push((tag, kind, n as u32, data));
    add(254, 4, 1, long(&[0]));
    add(256, 4, 1, long(&[w as u32]));
    add(257, 4, 1, long(&[h as u32]));
    add(258, 3, 1, short(&[16]));
    add(259, 3, 1, short(&[1]));
    add(262, 3, 1, short(&[32803]));
    add(271, 2, 8, text("Made up"));
    add(272, 2, 4, text("One"));
    add(273, 4, 1, long(&[0]));
    add(274, 3, 1, short(&[1]));
    add(277, 3, 1, short(&[1]));
    add(278, 4, 1, long(&[h as u32]));
    add(279, 4, 1, long(&[(w * h * 2) as u32]));
    add(33421, 3, 2, short(&[2, 2]));
    add(33422, 1, 4, vec![0, 1, 1, 2]);
    add(50706, 1, 4, vec![1, 4, 0, 0]);
    add(50708, 2, 12, text("Made up One"));
    add(50714, 3, 1, short(&[0]));
    add(50717, 3, 1, short(&[65535]));
    // (from XYZ to the camera: sRGB's own colours, each as strong as its light lets it be)
    let m = [
        [3.2405, -1.5371, -0.4985],
        [-0.9693, 1.8760, 0.0416],
        [0.0556, -0.2040, 1.0572],
    ];
    let m: Vec<f32> = (0..9).map(|i| m[i / 3][i % 3] * WHITE[i / 3]).collect();
    add(50721, 10, 9, part(&m));
    add(50728, 5, 3, part(&WHITE));
    add(50778, 3, 1, short(&[21]));
    let n = lists.len();
    let start = 8 + 2 + n * 12 + 4;
    let more: usize = lists
        .iter()
        .map(|l| l.3.len().max(4).next_multiple_of(4))
        .sum();
    let pixels = start + more;
    let (mut out, mut data) = (Vec::new(), Vec::new());
    out.extend(b"II*\0");
    out.extend(8u32.to_le_bytes());
    out.extend((n as u16).to_le_bytes());
    for (tag, kind, count, mut d) in lists {
        if tag == 273 {
            d = long(&[pixels as u32]);
        }
        out.extend(tag.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(count.to_le_bytes());
        d.resize(d.len().max(4).next_multiple_of(4), 0);
        if d.len() == 4 {
            out.extend(&d);
        } else {
            out.extend(((start + data.len()) as u32).to_le_bytes());
            data.extend(&d);
        }
    }
    out.extend([0; 4]);
    out.extend(&data);
    out.resize(pixels, 0);
    let mut jpeg = image::RgbImage::new(w as u32, h as u32);
    for y in 0..h {
        for x in 0..w {
            let p = seen(x, y);
            let c = [0, 1, 1, 2][y % 2 * 2 + x % 2];
            let v = (p[c] * WHITE[c]).clamp(0.0, 1.0);
            out.extend(((v * 65535.0).round() as u16).to_le_bytes());
            let shown = Curve::usual();
            let l = luma(p);
            let k = if l > 0.0 {
                shown.apply(l * 0.5) / l
            } else {
                0.0
            };
            jpeg.put_pixel(
                x as u32,
                y as u32,
                image::Rgb(p.map(|v| (encode((v * k).clamp(0.0, 1.0)) * 255.0).round() as u8)),
            );
        }
    }
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95)
        .encode_image(&jpeg)
        .unwrap();
    out
}

/// A picture with every brightness, and a few colours.
pub(crate) fn scene(w: usize, h: usize) -> impl Fn(usize, usize) -> [f32; 3] {
    move |x, y| {
        let l = (x as f32 / w as f32 * 0.9 + 0.01) * (0.4 + 0.6 * y as f32 / h as f32);
        match y * 4 / h {
            1 => [l, l * 0.7, l * 0.5],
            2 => [l * 0.6, l * 0.8, l],
            _ => [l; 3],
        }
    }
}

fn ready(w: usize, h: usize, f: impl Fn(usize, usize) -> [f32; 3]) -> Ready {
    let px = (0..w * h)
        .map(|i| f(i % w, i / w).map(|v| (v * 65535.0).round() as u16))
        .collect();
    let matrix = [[1.6, -0.5, -0.1], [-0.2, 1.5, -0.3], [0.0, -0.5, 1.5]];
    Ready {
        w,
        h,
        px,
        way: Arc::new(Way {
            matrix,
            as_shot: balance::as_shot(matrix, [1.0, 1.0, 1.0]),
            curve: Curve::usual(),
            full: [1.0; 3],
            white: 1.0,
        }),
        corners: None,
        put: Vec::new(),
    }
}

fn mean(d: &Rgba16Image) -> [f64; 3] {
    let n = f64::from(d.width() * d.height());
    std::array::from_fn(|c| d.pixels().map(|p| f64::from(p[c])).sum::<f64>() / n)
}

fn one(f: impl Fn(&mut Light)) -> Light {
    let mut l = Light::default();
    f(&mut l);
    l
}

#[test]
fn each_slider_does_what_it_says() {
    let all = scene(90, 60);
    let r = ready(90, 60, |x, y| all(x, y).map(|v| v * 0.4));
    let at = |l: &Light| mean(&r.light(Balance::Camera, l));
    let plain = at(&Light::default());
    assert!(at(&one(|l| l.exposure = 0.3))[1] > plain[1] * 1.1);
    assert!(at(&one(|l| l.exposure = -0.3))[1] < plain[1] * 0.9);
    assert!(at(&one(|l| l.shadows = 1.0))[1] > plain[1] * 1.05);
    assert!(at(&one(|l| l.highlights = -1.0))[1] < plain[1] * 0.98);
    let warm = at(&one(|l| l.warmth = 0.5));
    assert!(warm[0] / warm[2] > plain[0] / plain[2] * 1.1, "{warm:?}");
    let pink = at(&one(|l| l.tint = 0.5));
    assert!(pink[1] / pink[0] < plain[1] / plain[0] * 0.97, "{pink:?}");
    // (in a lamp's light the sensor saw too much red: it goes)
    let lamp = mean(&r.light(Balance::Lamp, &Light::default()));
    assert!(lamp[2] / lamp[0] > plain[2] / plain[0] * 1.1, "{lamp:?}");
}

/// What's white in a photo is read as the light it was taken in.
#[test]
fn a_lamp_is_read_as_a_lamp() {
    if !there() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.dng");
    std::fs::write(&file, made_up(64, 48, scene(64, 48))).unwrap();
    // (the made-up camera's white is its daylight)
    let day = Photo::open(&file, None).unwrap().way.as_shot;
    assert!((5800.0..7200.0).contains(&day.temp), "{day:?}");
    let matrix = Photo::open(&file, None).unwrap().way.matrix;
    // (in a lamp's light there's little blue: it's multiplied by more, and red by less)
    let lamp = balance::as_shot(matrix, [0.45, 1.0, 2.4]);
    assert!((2200.0..3800.0).contains(&lamp.temp), "{lamp:?}");
}

#[test]
fn contrast_keeps_black_grey_and_white() {
    for much in [-1.0, -0.4, 0.4, 1.0] {
        for v in [0.0, 0.18, 1.0] {
            assert!((contrast(v, much) - v).abs() < 1e-4, "{much} {v}");
        }
        let all: Vec<f32> = (0..=1000)
            .map(|i| contrast(i as f32 / 1000.0, much))
            .collect();
        assert!(all.windows(2).all(|p| p[1] >= p[0]), "{much}");
    }
}

#[test]
fn grey_stays_grey_and_white_stays_white() {
    let r = ready(64, 8, |x, _| [x as f32 / 63.0; 3]);
    for l in [
        Light::default(),
        one(|l| l.exposure = 1.0),
        one(|l| (l.highlights, l.shadows, l.contrast) = (-1.0, 1.0, 1.0)),
    ] {
        let d = r.light(Balance::Camera, &l);
        for p in d.pixels() {
            let (a, b) = (
                p.0[..3].iter().max().unwrap(),
                p.0[..3].iter().min().unwrap(),
            );
            assert!(a - b < 120, "{p:?}");
        }
        // (brighter light is never darker)
        let row: Vec<u16> = (0..64).map(|x| d.get_pixel(x, 4)[1]).collect();
        assert!(row.windows(2).all(|p| p[1] >= p[0]), "{row:?}");
    }
    // (nothing but white there: no other light makes it blue)
    let d = r.light(Balance::Lamp, &Light::default());
    let p = d.get_pixel(63, 4);
    assert!(p.0.iter().all(|v| *v > 65000), "{p:?}");
}

#[test]
fn a_colour_too_bright_for_the_screen_fits_in() {
    for c in [
        [1.8, 0.2, 0.1],
        [0.1, 1.4, -0.2],
        [0.3, 0.3, 3.0],
        [1.2, 1.1, 1.0],
        [-0.1, 0.4, 0.5],
        [5.0, 5.0, 5.0],
    ] {
        let to = fitted(c, luma(c));
        assert!(
            to.iter().all(|v| (-1e-4..=1.0001).contains(v)),
            "{c:?} {to:?}"
        );
    }
    let c = [0.5, 0.4, 0.3];
    let to = fitted(c, luma(c));
    assert!((0..3).all(|i| (to[i] - c[i]).abs() < 1e-5), "{to:?}");
}

#[test]
fn what_was_changed_in_the_picture_comes_out_the_same() {
    let r = ready(60, 40, scene(60, 40));
    let plain = r.plain();
    let mut new = plain.clone();
    for y in 10..20 {
        for x in 10..30 {
            new.put_pixel(x, y, Rgba([180, 90 + x as u8, 60, 255]));
        }
    }
    let made = r.with(&plain, &new);
    let out = made.plain();
    for (x, y, p) in out.enumerate_pixels() {
        let to = new.get_pixel(x, y);
        assert!(
            (0..3).all(|c| p[c].abs_diff(to[c]) <= 2),
            "{x} {y} {p:?} {to:?}"
        );
        if !(10..30).contains(&x) || !(10..20).contains(&y) {
            let at = y as usize * 60 + x as usize;
            assert_eq!(made.px[at], r.px[at]);
        }
    }
}

#[test]
fn a_shape_is_cut_only_when_its_about_the_same() {
    assert_eq!(cut((6024, 4024), Some((6000, 4000))), (6024, 4016));
    assert_eq!(cut((6000, 4000), Some((3000, 2000))), (6000, 4000));
    assert_eq!(cut((6000, 4000), Some((1600, 900))), (6000, 4000));
    assert_eq!(cut((1, 1), Some((1, 1))), (1, 1));
    assert_eq!(cut((5, 5), Some((0, 9))), (5, 5));
}

#[test]
fn any_size_is_developed() {
    for w in 1..=6 {
        for h in 1..=6 {
            let r = ready(w, h, scene(w, h));
            let plain = r.plain();
            let new = RgbaImage::from_pixel(w as u32, h as u32, Rgba([255, 0, 9, 255]));
            let r = r.with(&plain, &new);
            let l = one(|l| (l.shadows, l.highlights, l.warmth) = (1.0, -1.0, 1.0));
            let d = r.light(Balance::Auto(r.auto()), &l);
            assert_eq!(d.dimensions(), (w as u32, h as u32));
            let _ = r.spot(1.0, 0.0);
        }
    }
}

#[test]
fn a_raw_file_is_developed_small_and_whole() {
    if !there() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.dng");
    std::fs::write(&file, made_up(640, 420, scene(640, 420))).unwrap();
    let whole = Photo::open(&file, None).unwrap();
    let small = Photo::open(&file, Some(200)).unwrap();
    assert_eq!(whole.size(), small.size());
    let how = Develop::default();
    let (whole, small) = (whole.ready(&how).plain(), small.ready(&how).plain());
    let (w, h) = small.dimensions();
    let little = image::imageops::thumbnail(&whole, w, h);
    let off: u32 = little
        .pixels()
        .zip(small.pixels())
        .map(|(a, b)| (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>())
        .sum();
    assert!(off < w * h * 3 * 3, "{}", off as f32 / (w * h * 3) as f32);
    // (and it looks like the camera's own picture)
    let camera = crate::engine::raw::quick(&file).unwrap().into_rgb8();
    let camera = image::imageops::thumbnail(&camera, w, h);
    let off: u32 = camera
        .pixels()
        .zip(small.pixels())
        .map(|(a, b)| (0..3).map(|c| u32::from(a[c].abs_diff(b[c]))).sum::<u32>())
        .sum();
    assert!(off < w * h * 3 * 6, "{}", off as f32 / (w * h * 3) as f32);
}

fn photo(r: &Ready, lens: Option<lens::Lens>) -> Photo {
    Photo {
        seen: Straight {
            w: r.w,
            h: r.h,
            px: r.px.clone(),
            full: r.way.full,
        },
        way: r.way.clone(),
        lens,
        scale: 1.0,
        shape: None,
        whole: (r.w, r.h),
    }
}

/// Room for bright corners is made by making all of it darker: that isn't to be seen.
#[test]
fn a_lens_put_right_leaves_the_middle_as_bright() {
    let r = ready(90, 60, |x, y| {
        if x < 12 && y < 12 {
            [0.95; 3]
        } else {
            [0.3; 3]
        }
    });
    let p = photo(&r, Some(lens::Lens::dark_corners()));
    let at = |lens: bool| {
        let how = Develop {
            lens,
            colour_noise: 0.0,
            ..Develop::default()
        };
        let r = p.ready(&how);
        let grey = r.spot(0.5, 0.5).is_some();
        (
            r.plain().get_pixel(45, 30).0,
            r.plain().get_pixel(89, 59).0,
            grey,
        )
    };
    let (off, on) = (at(false), at(true));
    assert!(off.0[1].abs_diff(on.0[1]) <= 1, "{off:?} {on:?}");
    assert!(
        on.1[1] > off.1[1] + 20,
        "the corner is lighter: {off:?} {on:?}"
    );
    assert!(off.2 && on.2);
}

/// Full is still known as full when it was made darker with the rest.
#[test]
fn white_stays_white_with_the_lens_put_right() {
    let r = ready(90, 60, |_, _| [1.0; 3]);
    let r = photo(&r, Some(lens::Lens::dark_corners())).ready(&Develop::default());
    assert!(r.spot(0.5, 0.5).is_none());
    let d = r.light(Balance::Lamp, &Light::default());
    assert!(
        d.get_pixel(45, 30).0.iter().all(|v| *v > 65000),
        "{:?}",
        d.get_pixel(45, 30)
    );
}

/// A corner that got much lighter isn't taken for one that was too bright for the sensor.
#[test]
fn a_bright_corner_gets_the_chosen_white_too() {
    // (dark where the lens darkened it: an even sky)
    let (w, h) = (90usize, 60usize);
    let r = ready(w, h, |x, y| {
        let d = (x as f32 - 44.5).hypot(y as f32 - 29.5) / 44.5f32.hypot(29.5);
        [0.95 * (1.0 - 0.6 * d * d); 3]
    });
    let r = photo(&r, Some(lens::Lens::dark_corners())).ready(&Develop {
        colour_noise: 0.0,
        ..Develop::default()
    });
    assert!(r.spot(0.02, 0.02).is_some());
    let r = ready(w, h, |x, y| {
        let d = (x as f32 - 44.5).hypot(y as f32 - 29.5) / 44.5f32.hypot(29.5);
        [0.8 * (1.0 - 0.3 * d * d); 3]
    });
    let r = photo(&r, Some(lens::Lens::dark_corners())).ready(&Develop {
        colour_noise: 0.0,
        ..Develop::default()
    });
    // (the same as if nothing could be too bright)
    let mut never = r.with(&r.plain(), &r.plain());
    never.way = Arc::new(Way {
        full: [99.0; 3],
        ..(*r.way).clone()
    });
    let l = Light::default();
    assert!(r.light(Balance::Lamp, &l) == never.light(Balance::Lamp, &l));
}

/// What's put over a burnt-out corner is as white as the corner was.
#[test]
fn white_put_into_a_corner_stays_white() {
    let r = ready(90, 60, |_, _| [1.0; 3]);
    let r = photo(&r, Some(lens::Lens::dark_corners())).ready(&Develop::default());
    let plain = r.plain();
    let mut new = plain.clone();
    for y in 0..6 {
        for x in 0..6 {
            new.put_pixel(x, y, Rgba([254, 254, 254, 255]));
        }
    }
    let d = r.with(&plain, &new).light(Balance::Lamp, &Light::default());
    for at in [(2, 2), (10, 2)] {
        let p = d.get_pixel(at.0, at.1);
        let (a, b) = (p.0.iter().max().unwrap(), p.0.iter().min().unwrap());
        assert!(a - b < 1500, "{at:?} {p:?}");
    }
}

/// Near white, what's put in still goes over to white evenly.
#[test]
fn what_is_put_in_goes_evenly_to_white() {
    let r = ready(56, 4, |_, _| [0.3; 3]);
    let plain = r.plain();
    let new = RgbaImage::from_fn(56, 4, |x, _| {
        Rgba([200 + x as u8, 200 + x as u8, 200 + x as u8, 255])
    });
    let made = r.with(&plain, &new);
    let (out, lamp) = (made.plain(), made.light(Balance::Lamp, &Light::default()));
    for x in 0..56 {
        let (a, b) = (out.get_pixel(x, 1)[1], new.get_pixel(x, 1)[1]);
        assert!(a.abs_diff(b) <= 5, "{x}: {a} {b}");
        if x > 0 {
            let red = |x| i32::from(lamp.get_pixel(x, 1)[0]);
            assert!(red(x) > red(x - 1) - 300, "{x}: {} {}", red(x - 1), red(x));
        }
    }
}

/// What's too dark goes by the photo's own white.
#[test]
fn a_dark_grey_place_counts_the_same_in_every_photo() {
    for white in [1.0, 0.4] {
        let mut r = ready(20, 20, |_, _| [0.015 * white; 3]);
        r.way = Arc::new(Way {
            white,
            full: [white; 3],
            ..(*r.way).clone()
        });
        assert!(r.spot(0.5, 0.5).is_some(), "{white}");
    }
}

#[test]
fn improving_a_raw_looks_at_the_corners_as_they_will_be() {
    // (a bright, even sky whose corners the lens darkened, over dark ground)
    let (w, h) = (300usize, 200usize);
    let r = ready(w, h, |x, y| {
        let d = (x as f32 - 149.5).hypot(y as f32 - 99.5) / 149.5f32.hypot(99.5);
        let l = if y < 40 && !(70..230).contains(&x) {
            0.6
        } else {
            0.03
        };
        [l * (1.0 - 0.6 * d * d); 3]
    });
    let p = photo(&r, Some(lens::Lens::dark_corners()));
    let how = Develop::default();
    let (l, r) = (p.improved(&how), p.ready(&how));
    let burnt = |l: &Light| {
        let d = r.light(how.balance, l);
        d.pixels().filter(|p| p[1] >= 252 * 257).count()
    };
    let (was, is) = (burnt(&Light::default()), burnt(&l));
    assert!(is <= was + w * h / 50, "{was} {is} {l:?}");
}

#[test]
fn a_place_thats_too_dark_isnt_taken_for_grey() {
    let r = ready(20, 20, |_, _| [0.005; 3]);
    assert_eq!(r.spot(0.5, 0.5), None);
    let r = ready(20, 20, |_, _| [0.05; 3]);
    assert!(r.spot(0.5, 0.5).is_some());
}

#[test]
fn improving_a_raw_burns_nothing_and_leaves_its_white() {
    let all = scene(300, 200);
    for (much, cast) in [
        (0.1, [1.0, 1.0, 1.0]),
        (0.3, [1.0, 0.8, 0.45]),
        (0.9, [0.6, 0.8, 1.0]),
    ] {
        let r = ready(300, 200, |x, y| {
            let p = all(x, y);
            std::array::from_fn(|i| p[i] * much * cast[i])
        });
        let p = photo(&r, None);
        let how = Develop {
            balance: Balance::Auto(r.auto()),
            ..Develop::default()
        };
        let l = p.improved(&how);
        assert_eq!((l.warmth, l.tint), (0.0, 0.0), "{l:?}");
        let burnt = |l: &Light| {
            let d = r.light(how.balance, l);
            d.pixels()
                .filter(|p| p.0[..3].iter().any(|v| *v >= 252 * 257))
                .count()
        };
        let (was, is) = (burnt(&Light::default()), burnt(&l));
        assert!(is <= was + 300 * 200 / 40, "{much}: {was} {is} {l:?}");
        if much < 0.2 {
            assert!(l.exposure > 0.1, "a dark one gets brighter: {l:?}");
        }
    }
}

#[test]
fn a_raw_that_ended_photos_is_left_alone() {
    if !there() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("one.dng");
    std::fs::write(&file, made_up(64, 48, scene(64, 48))).unwrap();
    let at = dir.path().join("notes");
    let notes = Notes::new(at.clone());
    assert!(Photo::open_noted(&notes, &file, None).is_some());
    for _ in 0..2 {
        crate::engine::tried::tests::crash_over(&at, &file);
    }
    assert!(Photo::open_noted(&Notes::new(at), &file, None).is_none());
}

/// DDP_RAWS: a folder with RAW photos of many cameras; DDP_ONLY: part of a name; DDP_TO: a folder for pictures of what
/// comes out. Says how each is read, how long it takes, and how far it is from the camera's own picture.
#[test]
#[ignore]
fn probe() {
    let only = std::env::var("DDP_ONLY").unwrap_or_default();
    let to = std::env::var("DDP_TO").ok();
    let mut all: Vec<_> = std::fs::read_dir(std::env::var("DDP_RAWS").unwrap())
        .unwrap()
        .map(|f| f.unwrap().path())
        .filter(|p| p.to_string_lossy().contains(&only))
        .collect();
    all.sort();
    for f in all {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        let t = std::time::Instant::now();
        let ms = |t: std::time::Instant| t.elapsed().as_millis();
        let Some(photo) = Photo::open(&f, Some(1920)) else {
            println!("{name}: no");
            continue;
        };
        let open = ms(t);
        let t = std::time::Instant::now();
        let r = photo.ready(&Develop::default());
        let quiet = ms(t);
        let t = std::time::Instant::now();
        let plain = r.plain();
        let plainly = ms(t);
        let t = std::time::Instant::now();
        let l = one(|l| (l.exposure, l.highlights, l.shadows) = (-0.2, -0.8, 0.6));
        let other = r.light(Balance::Auto(r.auto()), &l);
        let lit = ms(t);
        let Some(j) = crate::engine::raw::quick(&f) else {
            println!("{name}: no picture inside");
            continue;
        };
        let (w, h) = (300, 200);
        let (a, b) = (
            image::imageops::thumbnail(&j.to_rgba8(), w, h),
            image::imageops::thumbnail(&plain, w, h),
        );
        let off: [f32; 3] = std::array::from_fn(|c| {
            a.pixels()
                .zip(b.pixels())
                .map(|(a, b)| f32::from(a[c]) - f32::from(b[c]))
                .sum::<f32>()
                / (w * h) as f32
        });
        let far = a
            .pixels()
            .zip(b.pixels())
            .map(|(a, b)| (0..3).map(|c| f32::from(a[c].abs_diff(b[c]))).sum::<f32>() / 3.0)
            .sum::<f32>()
            / (w * h) as f32;
        println!(
            "{name}: {:?} {}x{} usual {} colour {:.2} lens {:?} white {:?} auto {:?} | open {open} ready {quiet} plain {plainly} light {lit} ms | off {off:.1?} far {far:.1}",
            photo.size(),
            r.w,
            r.h,
            r.way.curve.colour == 1.15,
            r.way.curve.colour,
            photo.lens(),
            r.way.as_shot,
            r.auto(),
        );
        if let Some(to) = &to {
            let save = |what: &str, img: image::DynamicImage| {
                let img = img.thumbnail(900, 900).into_rgb8();
                img.save(Path::new(to).join(format!("{name}-{what}.jpg")))
                    .unwrap();
            };
            save("1-camera", j);
            save("2-plain", plain.into());
            save("3-light", other.into());
            let light = photo.improved(&Develop::default());
            println!("    {light:?}");
            let edit = Edit {
                raw: Some(Develop::default()),
                light,
                ..Edit::default()
            };
            let better = edit.after_raw().apply_deep(r.developed(&edit));
            save("4-improved", to_rgba8(&better).into());
        }
    }
}

#[test]
fn a_photo_too_big_for_the_memory_is_refused_beforehand() {
    let gb = 1u64 << 30;
    assert!(
        !super::room_for(100_000_000, Some(4 * gb)),
        "100 megapixels on 8 GB"
    );
    assert!(
        super::room_for(24_000_000, Some(4 * gb)) && super::room_for(100_000_000, Some(8 * gb))
    );
    assert!(super::room_for(100_000_000, None), "not known: tried");
    let free = crate::desktop::free_memory().unwrap();
    assert!(free > gb / 8 && free < 1 << 50, "{free}");
}
