// SPDX-FileCopyrightText: © 2025 David Bliss
//
// SPDX-License-Identifier: GPL-3.0-or-later

use std::path::Path;
// From Fotema (core/src/file_types.rs); HEIF (.heif/.hif), BMP and RAW added; EXR, JPEG XL and QOI taken
// out, as nothing here can open them.

const PICTURES_SUFFIXES: [&str; 12] = [
    "avif", "bmp", "heic", "heif", "hif", "jpeg", "jpg", "png", "tiff", "tif", "webp", "gif",
];

// Broad set of video container extensions that FFmpeg (used by the enrich,
// thumbnail and transcode steps) can typically handle. Recognising a file here
// only adds it to the scan; if FFmpeg can't actually decode it, the existing
// broken-media handling marks it as broken rather than crashing.
const VIDEO_SUFFIXES: &[&str] = &[
    "mp4", "m4v", "mov", "qt", "avi", "divx", "mkv", "webm", "3gp", "3g2", "3gpp", "mts", "m2ts",
    "ts", "mpg", "mpeg", "mpe", "m2v", "mpv", "m2p", "wmv", "asf", "flv", "f4v", "vob", "ogv",
    "ogm", "mxf", "dv", "rm", "rmvb", "mod", "tod",
];

pub fn is_supported_picture(path: &Path) -> bool {
    let Some(path_ext) = path.extension() else {
        return false;
    };

    if is_raw(path) {
        return true;
    }
    for pic_ext in PICTURES_SUFFIXES {
        if path_ext.eq_ignore_ascii_case(pic_ext) {
            return true;
        }
    }

    false
}

/// Every ending that's shown, for the choice of files.
#[cfg(windows)]
pub fn all() -> impl Iterator<Item = &'static str> {
    let two = PICTURES_SUFFIXES
        .into_iter()
        .chain(RAW_SUFFIXES.iter().copied());
    two.chain(VIDEO_SUFFIXES.iter().copied())
}

/// Every camera maker's own.
const RAW_SUFFIXES: &[&str] = &[
    "dng", "cr2", "cr3", "crw", "nef", "nrw", "arw", "sr2", "srf", "raf", "orf", "rw2", "rwl",
    "pef", "srw", "3fr", "fff", "iiq", "erf", "mrw", "dcr", "kdc", "mef", "mos",
];

/// What the camera saw, before it made a picture of it.
pub fn is_raw(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| RAW_SUFFIXES.iter().any(|r| e.eq_ignore_ascii_case(r)))
}

/// ".ts" and ".mod" are videos of TV recorders and old camcorders, but also program code. Those
/// videos have a certain byte at the start of every packet.
pub fn is_code(path: &Path) -> bool {
    use std::io::Read;
    let unsure = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ts") || e.eq_ignore_ascii_case("mod"));
    if !unsure {
        return false;
    }
    let mut b = [0u8; 5];
    let read = std::fs::File::open(path).and_then(|mut f| f.read_exact(&mut b));
    read.is_err() || !(b[0] == 0x47 || b[4] == 0x47 || b[..4] == [0, 0, 1, 0xba])
}

pub fn is_supported_video(path: &Path) -> bool {
    let Some(path_ext) = path.extension() else {
        return false;
    };

    for vid_ext in VIDEO_SUFFIXES.iter().copied() {
        if path_ext.eq_ignore_ascii_case(vid_ext) {
            return true;
        }
    }

    false
}
