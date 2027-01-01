// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::engine::{metadata, save, thumbs};

const PLAIN: &[u8] = include_bytes!("samples/plain.jxl");
const PACKED: &[u8] = include_bytes!("samples/notes.jxl");
const DEEP: &[u8] = include_bytes!("samples/hdr.jxl");

struct At(tempfile::TempDir);
impl At {
    fn new() -> Self {
        At(tempfile::tempdir().unwrap())
    }
    fn put(&self, name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let f = self.0.path().join(name);
        std::fs::write(&f, bytes).unwrap();
        f
    }
}

fn near(a: [u8; 3], b: [u8; 3]) -> bool {
    a.iter().zip(b).all(|(a, b)| a.abs_diff(b) < 14)
}

/// Each corner has its own colour: it's the right way up, and the right colours.
fn corners(img: &DynamicImage) -> [[u8; 3]; 4] {
    let i = img.to_rgb8();
    let (w, h) = (i.width() - 6, i.height() - 6);
    [(5, 5), (w, 5), (5, h), (w, h)].map(|(x, y)| i.get_pixel(x, y).0)
}

const RED: [u8; 3] = [220, 40, 40];
const GREEN: [u8; 3] = [40, 180, 60];
const BLUE: [u8; 3] = [40, 60, 210];
const SAND: [u8; 3] = [230, 210, 160];

#[test]
fn a_photo_and_what_it_says() {
    let at = At::new();
    let f = at.put("a.JXL", PLAIN);
    let img = thumbs::decode(&f).unwrap();
    assert_eq!((img.width(), img.height()), (96, 64));
    for (is, want) in corners(&img).into_iter().zip([RED, GREEN, BLUE, SAND]) {
        assert!(near(is, want), "{is:?} {want:?}");
    }
    let m = metadata::from_path(&f).unwrap();
    assert_eq!((m.width, m.height, m.hdr), (Some(96), Some(64), None));
    // (no date of its own: the one in its name)
    let f = at.put("IMG_20240506_070809.jxl", PLAIN);
    let m = metadata::from_path(&f).unwrap();
    assert_eq!(m.taken_local.unwrap().to_string(), "2024-05-06 07:08:09");
    assert!(save::editable(&f) && !save::same_kind(&f));
}

/// Made of a JPEG that lies on its side, with the camera's notes and another app's words packed.
#[test]
fn a_camera_s_notes_and_which_way_up() {
    let at = At::new();
    let f = at.put("b.jxl", PACKED);
    let img = thumbs::decode(&f).unwrap();
    let m = metadata::from_path(&f).unwrap();
    assert_eq!((img.width(), img.height()), (64, 96));
    assert_eq!((m.width, m.height), (Some(64), Some(96)));
    // (turned already: not once more)
    assert_eq!(m.orientation, None);
    // (a quarter to the right: what was at the bottom left is at the top left)
    for (is, want) in corners(&img).into_iter().zip([BLUE, RED, SAND, GREEN]) {
        assert!(near(is, want), "{is:?} {want:?}");
    }
    assert_eq!(m.taken_local.unwrap().to_string(), "2023-07-08 09:10:11");
    assert_eq!(m.model.as_deref(), Some("Test 1"));
    let (lat, lon) = m.latitude.zip(m.longitude).unwrap();
    assert!((lat + 27.5).abs() < 1e-6 && (lon - 153.0).abs() < 1e-6);
    assert_eq!((m.stars, m.tags), (Some(4), vec!["Beach".to_string()]));
    // an edited copy keeps them, and lies as it's seen
    let new = save::finish(&f, &Default::default()).unwrap();
    assert_eq!(new.ext, "jpg");
    let f = at.put("c.jpg", &new.bytes);
    let (is, was) = (metadata::from_path(&f).unwrap(), m.taken_local);
    assert_eq!((is.taken_local, is.width), (was, Some(64)));
    assert!(is.orientation.is_none_or(|o| o == 1) && is.latitude.is_some());
    assert_eq!((is.stars, is.tags), (Some(4), vec!["Beach".to_string()]));
}

/// Half its light is four times the usual white.
#[test]
fn an_hdr_photo() {
    let at = At::new();
    let f = at.put("d.jxl", DEEP);
    assert_eq!(metadata::hdr_kind(&f), Some(metadata::Hdr::PqHlg));
    assert_eq!(
        metadata::from_path(&f).unwrap().hdr,
        Some(metadata::Hdr::PqHlg)
    );
    let light = crate::engine::hdr::read(&f, 500, 8.0).unwrap();
    assert_eq!((light.w, light.h), (64, 32));
    assert!((3.5..4.5).contains(&light.most), "{}", light.most);
    // on a screen without: neither black nor pale
    let img = thumbs::decode(&f).unwrap().into_rgb8();
    let (dark, bright) = (img.get_pixel(5, 5).0, img.get_pixel(60, 5).0);
    assert!(bright.iter().all(|v| *v > 225), "{bright:?}");
    assert!(dark.iter().all(|v| (70..210).contains(v)), "{dark:?}");
}

/// The same one, saying its white by numbers that have no name.
#[test]
fn hdr_with_a_white_of_its_own() {
    let at = At::new();
    let f = at.put("k.jxl", include_bytes!("samples/hdr-numbers.jxl"));
    let img = thumbs::decode(&f).unwrap().into_rgb8();
    let (dark, bright) = (img.get_pixel(5, 5).0, img.get_pixel(60, 5).0);
    assert!(bright.iter().all(|v| *v > 215), "{bright:?}");
    assert!(dark.iter().all(|v| (70..210).contains(v)), "{dark:?}");
}

/// Grey, and written as light itself is, or in PQ with 8 bits: as bright as it is.
#[test]
fn a_grey_one_in_another_way() {
    let at = At::new();
    for (name, want) in [("linear", [188, 255]), ("pq", [120, 240])] {
        let bytes: &[u8] = match name {
            "linear" => include_bytes!("samples/grey-linear.jxl"),
            _ => include_bytes!("samples/grey-pq.jxl"),
        };
        let f = at.put("g.jxl", bytes);
        let img = thumbs::decode(&f).unwrap().into_rgb8();
        for (x, want) in [(5, want[0]), (60, want[1])] {
            let is = img.get_pixel(x, 5).0;
            assert!(is.iter().all(|v| v.abs_diff(want) < 16), "{name} {is:?}");
        }
        let light = crate::engine::hdr::read(&f, 500, 8.0);
        assert_eq!(light.is_some(), name == "pq");
    }
}

/// Small, with a thousand packed parts that are each much bigger inside.
#[test]
fn notes_that_only_keep_it_busy() {
    let at = At::new();
    let (head, rest) = PACKED.split_at(12);
    let one = {
        let i = PACKED.windows(8).position(|w| w == b"brobExif").unwrap() - 4;
        let long = u32::from_be_bytes(PACKED[i..i + 4].try_into().unwrap()) as usize;
        &PACKED[i..i + long]
    };
    let f = at.put("h.jxl", &[head, &one.repeat(900), rest].concat());
    let begun = std::time::Instant::now();
    let m = metadata::from_path(&f).unwrap();
    assert_eq!((m.model.as_deref(), m.stars), (Some("Test 1"), Some(4)));
    assert!(begun.elapsed().as_secs() < 5);
    // one that can't be unpacked: the photo is there all the same
    let mut wrong = PACKED.to_vec();
    let i = wrong.windows(8).position(|w| w == b"brobxml ").unwrap();
    wrong[i + 8..i + 40].fill(0xff);
    let f = at.put("i.jxl", &wrong);
    let m = metadata::from_path(&f).unwrap();
    assert!(m.model.is_some() && m.width.is_some());
    // and the other way round: the words are there still
    let mut wrong = PACKED.to_vec();
    let i = wrong.windows(8).position(|w| w == b"brobExif").unwrap();
    wrong[i + 8..i + 40].fill(0xff);
    let f = at.put("j.jxl", &wrong);
    assert_eq!(metadata::from_path(&f).unwrap().stars, Some(4));
}

#[test]
fn a_damaged_one_is_only_not_shown() {
    let at = At::new();
    for all in [PLAIN, PACKED, DEEP] {
        for some in 0..12 {
            let f = at.put("e.jxl", &all[..all.len() * some / 12]);
            assert!(thumbs::decode(&f).is_none());
            let _ = metadata::from_path(&f).unwrap();
        }
        // a byte that's wrong, here and there
        for n in (0..all.len()).step_by(all.len() / 150 + 1) {
            let mut wrong = all.to_vec();
            wrong[n] ^= 0x5a;
            let f = at.put("e.jxl", &wrong);
            let _ = thumbs::decode(&f);
            let _ = metadata::from_path(&f).unwrap();
        }
    }
    // something else with its name
    let f = at.put("e.jxl", b"not a picture at all");
    assert!(thumbs::decode(&f).is_none() && basics(&f).is_none());
    // only the kind in the name counts
    assert!(is(&f) && !is(Path::new("a.jxl.jpg")) && !is(Path::new("jxl")));
}
