// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HEIC, AVIF and videos on Windows, with the libraries that come with Photos there (packaging/windows-libs), from folders that make
//! trouble on Windows: names in other letters, and paths of more than 260 characters. `DDP_LIBS` says where the libraries are; without
//! it nothing is tested. (tools/windows/test.sh sets it when they're there.)
#![cfg(windows)]

use std::path::{Path, PathBuf};

use drivedeck_photos::engine::thumbnailify::Thumbnailer;
use drivedeck_photos::engine::{heif, mpv, raw, thumbs};
use drivedeck_photos::need::{Kind, help, works};

fn there() -> bool {
    let set = std::env::var_os("DDP_LIBS").is_some();
    if !set {
        eprintln!("DDP_LIBS isn't set: not tested");
    }
    set
}

/// Windows' own part for HEVC, which HEIC needs, isn't on every PC (GitHub's have none), and doesn't come with Photos.
fn heic_too() -> bool {
    let yes = works(Kind::Heic);
    if !yes {
        assert!(help(Kind::Heic).store, "that has to be all that's missing");
        eprintln!("no HEVC Video Extensions here: HEIC not tested");
    }
    yes
}

/// An ordinary folder, one in other letters, and one so deep that its path is too long for old programs.
fn folders(top: &Path) -> Vec<PathBuf> {
    let deep = (0..5).fold(top.join("tief"), |d, n| d.join(format!("{n}").repeat(60)));
    let all = vec![top.join("plain"), top.join("Zoë 日本 – Ünï"), deep];
    for d in &all {
        std::fs::create_dir_all(d).unwrap();
    }
    assert!(all[2].as_os_str().len() > 300);
    all
}

#[test]
fn every_library_is_there() {
    if there() {
        heic_too();
        assert!(works(Kind::Avif) && works(Kind::Video) && raw::develops());
    }
}

#[test]
fn heic_and_avif_from_any_folder() {
    if !there() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let th = Thumbnailer::build(&d.path().join("cache"));
    let (heic, avif) = (
        include_bytes!("../src/engine/samples/t.heic").as_slice(),
        include_bytes!("../src/engine/samples/t.avif").as_slice(),
    );
    let heic_too = heic_too();
    for dir in folders(d.path()) {
        for (name, bytes) in [("a.HEIC", heic), ("b.avif", avif)] {
            if name == "a.HEIC" && !heic_too {
                continue;
            }
            let f = dir.join(name);
            std::fs::write(&f, bytes).unwrap();
            let (img, _) = heif::decode(&f).unwrap_or_else(|| panic!("{}", f.display()));
            assert_eq!(img.width(), 64);
            assert!(thumbs::large(&th, &f).is_some(), "{}", f.display());
        }
        // damaged ones are no trouble
        let cut = dir.join("cut.heic");
        for n in [0, 10, heic.len() / 2, heic.len() - 1] {
            std::fs::write(&cut, &heic[..n]).unwrap();
            let _ = heif::decode(&cut);
        }
    }
}

/// A made-up video, red on the left and blue on the right. None without ffmpeg.
fn video(at: &Path) -> Option<()> {
    let made = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("color=red:s=320x360:r=25:d=2[a];color=blue:s=320x360:r=25:d=2[b];[a][b]hstack")
        .args(["-pix_fmt", "yuv420p", "-c:v", "mpeg4"])
        .arg(at)
        .status();
    made.is_ok_and(|s| s.success()).then_some(())
}

#[test]
fn videos_from_any_folder() {
    if !there() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let one = d.path().join("one.mp4");
    if video(&one).is_none() {
        eprintln!("no ffmpeg here: not tested");
        return;
    }
    for dir in folders(d.path()) {
        let f = dir.join("Ausflug ü.mp4");
        std::fs::copy(&one, &f).unwrap();
        let img = mpv::still(&f, 512).unwrap_or_else(|e| panic!("{e:?}: {}", f.display()));
        assert_eq!(img.dimensions(), (512, 288));
        let (l, r) = (img.get_pixel(100, 140).0, img.get_pixel(400, 140).0);
        assert!(
            l[0] > 200 && l[2] < 60 && r[2] > 200 && r[0] < 60,
            "{l:?} {r:?}"
        );
    }
}

/// A photo as a camera's sensor saw it (DNG), with no picture of it inside: red on the left, blue on the right.
fn dng(w: u32, h: u32) -> Vec<u8> {
    let ratio = |v: &[(i32, i32)]| -> Vec<u8> {
        v.iter()
            .flat_map(|(a, b)| [a.to_le_bytes(), b.to_le_bytes()].concat())
            .collect()
    };
    let short = |v: &[u16]| -> Vec<u8> { v.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let long = |v: u32| v.to_le_bytes().to_vec();
    // (from the light's colours to a camera's that sees as a screen does)
    let matrix = [32405, -15371, -4985, -9693, 18760, 416, 556, -2040, 10572].map(|v| (v, 10000));
    // (number, kind, how many, what)
    let mut tags: Vec<(u16, u16, u32, Vec<u8>)> = vec![
        (254, 4, 1, long(0)),
        (256, 4, 1, long(w)),
        (257, 4, 1, long(h)),
        (258, 3, 1, short(&[16])),
        (259, 3, 1, short(&[1])),
        (262, 3, 1, short(&[32803])),
        (271, 2, 6, b"Photos".to_vec()),
        (272, 2, 5, b"Test\0".to_vec()),
        (273, 4, 1, long(0)),
        (274, 3, 1, short(&[1])),
        (277, 3, 1, short(&[1])),
        (278, 4, 1, long(h)),
        (279, 4, 1, long(w * h * 2)),
        (284, 3, 1, short(&[1])),
        (33421, 3, 2, short(&[2, 2])),
        (33422, 1, 4, vec![0, 1, 1, 2]),
        (50706, 1, 4, vec![1, 4, 0, 0]),
        (50708, 2, 12, b"Photos Test\0".to_vec()),
        (50714, 3, 1, short(&[0])),
        (50717, 4, 1, long(65535)),
        (50721, 10, 9, ratio(&matrix)),
        (50728, 5, 3, ratio(&[(1, 1), (1, 1), (1, 1)])),
        (50778, 3, 1, short(&[21])),
    ];
    let head = 8 + 2 + tags.len() * 12 + 4;
    let more: usize = tags.iter().map(|t| t.3.len()).filter(|n| *n > 4).sum();
    let start = head + more;
    tags[8].3 = long(start as u32);
    let mut out = b"II*\0\x08\0\0\0".to_vec();
    out.extend((tags.len() as u16).to_le_bytes());
    let mut extra: Vec<u8> = Vec::new();
    for (number, kind, many, what) in &tags {
        out.extend(number.to_le_bytes());
        out.extend(kind.to_le_bytes());
        out.extend(many.to_le_bytes());
        if what.len() > 4 {
            out.extend(((head + extra.len()) as u32).to_le_bytes());
            extra.extend(what);
        } else {
            let mut four = what.clone();
            four.resize(4, 0);
            out.extend(four);
        }
    }
    out.extend([0; 4]);
    out.extend(extra);
    assert_eq!(out.len(), start);
    for y in 0..h {
        for x in 0..w {
            // (each dot sees one colour: red and green in one row, green and blue in the next)
            let sees = [[0, 1], [1, 2]][y as usize % 2][x as usize % 2];
            let there = if x < w / 2 {
                [40000u16, 2000, 2000]
            } else {
                [2000, 2000, 40000]
            };
            out.extend(there[sees].to_le_bytes());
        }
    }
    out
}

#[test]
fn raw_photos_are_developed_from_any_folder() {
    if !there() {
        return;
    }
    let d = tempfile::tempdir().unwrap();
    let photo = dng(640, 480);
    for dir in folders(d.path()) {
        let f = dir.join("Rohbild ü.DNG");
        std::fs::write(&f, &photo).unwrap();
        let img = thumbs::decode(&f).unwrap_or_else(|| panic!("{}", f.display()));
        let img = img.into_rgb8();
        assert!(
            img.width() >= 600 && img.height() >= 440,
            "{:?}",
            img.dimensions()
        );
        let (l, r) = (img.get_pixel(150, 200).0, img.get_pixel(480, 200).0);
        assert!(
            l[0] > 120 && l[2] < 90 && r[2] > 120 && r[0] < 90,
            "{l:?} {r:?}"
        );
    }
}
