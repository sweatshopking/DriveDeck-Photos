// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Writes where a photo was taken into the photo itself, so other apps see it too. The picture
//! isn't touched, not even decoded: only the camera's notes get longer. Everything that was in
//! them stays where it was (makers keep notes that point at places in there), the new lists go
//! behind it, and the result is only used when all the rest still reads the same.

use drivedeck_core::tr;
use std::path::Path;

use super::save::{EXIF, MPF, Tiff};

const GPS: u16 = 0x8825;
fn no() -> String {
    tr!("This photo's notes can't be changed safely.")
}

/// Can this kind of file hold it (as far as Photos writes it)?
pub fn can(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| ["jpg", "jpeg", "png"].contains(&e.to_ascii_lowercase().as_str()))
}

/// The file with this place in it, or, with None, without one.
pub fn with_place(file: &[u8], at: Option<(f64, f64)>) -> Result<Vec<u8>, String> {
    let new = if file.starts_with(&[0xff, 0xd8]) {
        jpeg(file, at)
    } else if file.starts_with(b"\x89PNG\r\n\x1a\n") {
        png(file, at)
    } else {
        None
    };
    new.filter(|n| only_that_changed(file, n, at) && same_picture(file, n))
        .ok_or_else(no)
}

/// Byte for byte the same picture, and everything else in the file too, but for the camera's notes
/// and the index that says where a second picture begins.
fn same_picture(old: &[u8], new: &[u8]) -> bool {
    match (rest_of(old), rest_of(new)) {
        (Some(a), Some(b)) => !a.is_empty() && a == b,
        _ => false,
    }
}

fn rest_of(file: &[u8]) -> Option<Vec<&[u8]>> {
    let mut out = Vec::new();
    if file.starts_with(b"\x89PNG") {
        let (mut i, mut notes) = (8, false);
        while i < file.len() {
            let long = u32::from_be_bytes(file.get(i..i + 4)?.try_into().ok()?) as usize;
            let end = i.checked_add(long)?.checked_add(12)?;
            let part = file.get(i..end)?;
            if notes || &part[4..8] != b"eXIf" {
                out.push(part);
            } else {
                notes = true;
            }
            i = end;
        }
        return Some(out);
    }
    let (mut i, mut notes, mut index) = (2, false, false);
    while let &[0xff, kind] = file.get(i..i + 2)? {
        if kind == 0xff {
            i += 1;
            continue;
        }
        if kind == 0xda || kind == 0xd9 {
            break;
        }
        let long = usize::from(u16::from_be_bytes(file.get(i + 2..i + 4)?.try_into().ok()?));
        let part = file.get(i..i + 2 + long.max(2))?;
        if !notes && kind == 0xe1 && part[4..].starts_with(EXIF) {
            notes = true;
        } else if !index && kind == 0xe2 && part[4..].starts_with(MPF) {
            index = true;
        } else {
            out.push(part);
        }
        i += part.len();
    }
    out.push(file.get(i..)?);
    Some(out)
}

/// Reads both again, as any app would: the place is there, and everything else as it was.
fn only_that_changed(old: &[u8], new: &[u8], at: Option<(f64, f64)>) -> bool {
    let read = |b: &[u8]| {
        exif::Reader::new()
            .continue_on_error(true)
            .read_from_container(&mut std::io::Cursor::new(b))
            .or_else(|e| e.distill_partial_result(|_| {}))
            .ok()
    };
    let rest = |e: &Option<exif::Exif>| {
        let mut v: Vec<String> = e
            .iter()
            .flat_map(|e| e.fields())
            .filter(|f| f.tag.0 != exif::Context::Gps || f.tag.1 > 4)
            .map(|f| format!("{:?} {:?} {:?}", f.tag, f.ifd_num, f.value))
            .collect();
        v.sort();
        v
    };
    let (was, is) = (read(old), read(new));
    if rest(&was) != rest(&is) {
        return false;
    }
    let found = is.as_ref().and_then(super::metadata::place_of);
    match (at, found) {
        (None, None) => true,
        (Some(a), Some(f)) => (a.0 - f.0).abs() < 1e-5 && (a.1 - f.1).abs() < 1e-5,
        _ => false,
    }
}

/// The camera's notes with the place in them. None: nothing (left) to note, or not safe to.
fn notes(old: Option<&[u8]>, at: Option<(f64, f64)>) -> Option<Vec<u8>> {
    let mut raw = match old {
        Some(o) => o.to_vec(),
        None => b"MM\0\x2a\0\0\0\x08\0\0\0\0\0\0".to_vec(),
    };
    let t = Tiff::new(&raw)?;
    let big = t.big;
    let main = t.long(4)? as usize;
    let list = t.entries(main);
    if t.short(main)? as usize != list.len() {
        return None;
    }
    let next = t.long(main + 2 + list.len() * 12)?;
    // (each as it's written: 12 bytes)
    let as_is = |at: usize| raw.get(at..at + 12).map(<[u8]>::to_vec);
    let mut all: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut gps: Vec<(u16, Vec<u8>)> = Vec::new();
    let mut blank = Vec::new();
    for e in &list {
        if e.tag != GPS {
            all.push((e.tag, as_is(e.at)?));
            continue;
        }
        for g in t.entries(t.long(e.at + 8)? as usize) {
            match g.tag {
                0..=4 => blank.push((g.data, g.bytes())),
                n => gps.push((n, as_is(g.at)?)),
            }
        }
    }
    // (the old place doesn't stay behind, unread, in the file)
    for (at, long) in blank {
        raw.get_mut(at..at.checked_add(long)?)?.fill(0);
    }
    let short = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let long = |v: u32| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let entry = |tag: u16, kind: u16, count: u32, v: [u8; 4]| {
        let e = [&short(tag)[..], &short(kind), &long(count), &v].concat();
        (tag, e)
    };
    if raw.len() % 2 == 1 {
        raw.push(0);
    }
    if let Some((lat, lon)) = at {
        let mut put = |v: f64| {
            let from = raw.len() as u32;
            // (degrees, minutes, and seconds to a ten-thousandth: 3 mm)
            let all = (v.abs() * 36_000_000.0).round() as u64;
            for (n, d) in [
                (all / 36_000_000, 1),
                (all / 600_000 % 60, 1),
                (all % 600_000, 10_000),
            ] {
                raw.extend(long(n as u32));
                raw.extend(long(d));
            }
            long(from)
        };
        let (a, o) = (put(lat), put(lon));
        let side = |c: u8| [c, 0, 0, 0];
        gps.push(entry(0, 1, 4, [2, 3, 0, 0]));
        gps.push(entry(1, 2, 2, side(if lat < 0.0 { b'S' } else { b'N' })));
        gps.push(entry(2, 5, 3, a));
        gps.push(entry(3, 2, 2, side(if lon < 0.0 { b'W' } else { b'E' })));
        gps.push(entry(4, 5, 3, o));
    } else if !gps.is_empty() {
        gps.push(entry(0, 1, 4, [2, 3, 0, 0]));
    }
    let mut put_list = |mut l: Vec<(u16, Vec<u8>)>, next: u32| {
        l.sort_by_key(|e| e.0);
        let from = raw.len() as u32;
        raw.extend(short(l.len() as u16));
        l.iter().for_each(|e| raw.extend(&e.1));
        raw.extend(long(next));
        from
    };
    if !gps.is_empty() {
        let from = put_list(gps, 0);
        all.push(entry(GPS, 4, 1, long(from)));
    }
    let from = put_list(all, next);
    raw[4..8].copy_from_slice(&long(from));
    Some(raw)
}

fn jpeg(file: &[u8], at: Option<(f64, f64)>) -> Option<Vec<u8>> {
    // (where the notes are, where new ones go, and the index of a second picture in the file)
    let (mut have, mut put, mut index) = (None, 2, None);
    let mut i = 2;
    while let Some(&[0xff, kind]) = file.get(i..i + 2) {
        if kind == 0xff {
            i += 1;
            continue;
        }
        if kind == 0xda || kind == 0xd9 {
            break;
        }
        let long = usize::from(u16::from_be_bytes(file.get(i + 2..i + 4)?.try_into().ok()?));
        let inside = file.get(i + 4..(i + 2 + long).max(i + 4))?;
        let end = i + 2 + long;
        if kind == 0xe0 && i == 2 {
            put = end;
        }
        if kind == 0xe1 && inside.starts_with(EXIF) && have.is_none() {
            have = Some((i, end));
        }
        if kind == 0xe2 && inside.starts_with(MPF) && index.is_none() {
            index = Some(i + 4 + MPF.len());
        }
        i = end;
    }
    let old = have.map(|(a, b)| &file[a + 4 + EXIF.len()..b]);
    let new = [EXIF, &notes(old, at)?].concat();
    let size = u16::try_from(new.len() + 2).ok()?;
    let (from, to) = have.unwrap_or((put, put));
    let mut out = Vec::with_capacity(file.len() + new.len() + 4);
    out.extend(&file[..from]);
    out.extend([0xff, 0xe1]);
    out.extend(size.to_be_bytes());
    out.extend(&new);
    out.extend(&file[to..]);
    // The index says how long the first picture is, and where the others are, counted from the
    // index itself.
    if let Some(index) = index {
        let more = (out.len() - file.len()) as u32;
        let before = from < index;
        let t = Tiff::new(file.get(index..)?)?;
        let e = t
            .entries(t.long(4)? as usize)
            .into_iter()
            .find(|e| e.tag == 0xb002)?;
        let base = if before { index + more as usize } else { index };
        for n in 0..e.bytes() / 16 {
            let e = e.data + n * 16;
            let mut set = |at: usize, v: u32| {
                let v = if t.big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                };
                out.get_mut(base + at..base + at + 4)
                    .map(|b| b.copy_from_slice(&v))
            };
            if n == 0 {
                set(e + 4, t.long(e + 4)?.checked_add(more)?)?;
            } else if !before && t.long(e + 8)? > 0 {
                set(e + 8, t.long(e + 8)?.checked_add(more)?)?;
            }
        }
    }
    Some(out)
}

fn png(file: &[u8], at: Option<(f64, f64)>) -> Option<Vec<u8>> {
    let (mut have, mut put) = (None, None);
    let mut i = 8;
    while i < file.len() {
        let long = u32::from_be_bytes(file.get(i..i + 4)?.try_into().ok()?) as usize;
        let end = i.checked_add(long)?.checked_add(12)?;
        let inside = file.get(i + 8..end - 4)?;
        match &file[i + 4..i + 8] {
            b"eXIf" if have.is_none() => have = Some((i, end, inside)),
            b"IDAT" if put.is_none() => put = Some(i),
            _ => {}
        }
        i = end;
    }
    let new = notes(have.map(|h| h.2), at)?;
    let (from, to) = have.map(|h| (h.0, h.1)).or(put.map(|p| (p, p)))?;
    let chunk = [b"eXIf", &new[..]].concat();
    let mut out = Vec::with_capacity(file.len() + new.len() + 12);
    out.extend(&file[..from]);
    out.extend((new.len() as u32).to_be_bytes());
    out.extend(&chunk);
    out.extend(check(&chunk).to_be_bytes());
    out.extend(&file[to..]);
    Some(out)
}

/// PNG's sum over a part.
fn check(b: &[u8]) -> u32 {
    !b.iter().fold(!0u32, |mut c, b| {
        c ^= u32::from(*b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        c
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::metadata;

    fn picture(ext: &str) -> Vec<u8> {
        let img =
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, 9]));
        let mut out = std::io::Cursor::new(Vec::new());
        let kind = image::ImageFormat::from_extension(ext).unwrap();
        img.write_to(&mut out, kind).unwrap();
        out.into_inner()
    }

    fn read(b: &[u8], ext: &str) -> metadata::Metadata {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(format!("p.{ext}"));
        std::fs::write(&p, b).unwrap();
        metadata::from_path(&p).unwrap()
    }

    #[test]
    fn put_in_changed_and_taken_out_again_with_the_picture_untouched() {
        for ext in ["jpg", "png"] {
            let plain = picture(ext);
            let pixels = |b: &[u8]| image::load_from_memory(b).unwrap().into_rgb8();
            let mut now = plain.clone();
            for at in [
                (-16.918551, 145.778055),
                (51.5, -0.1275),
                (0.0, 0.0001),
                (89.99999, 180.0),
            ] {
                now = with_place(&now, Some(at)).unwrap();
                let m = read(&now, ext);
                assert!(
                    (m.latitude.unwrap() - at.0).abs() < 1e-6,
                    "{ext} {at:?} {m:?}"
                );
                assert!(
                    (m.longitude.unwrap() - at.1).abs() < 1e-6,
                    "{ext} {at:?} {m:?}"
                );
                assert_eq!(pixels(&now), pixels(&plain));
            }
            now = with_place(&now, None).unwrap();
            assert_eq!(read(&now, ext).latitude, None);
            assert_eq!(pixels(&now), pixels(&plain));
        }
        assert!(with_place(b"not a picture", Some((1.0, 2.0))).is_err());
        assert!(with_place(&[0xff, 0xd8, 0xff, 0xe1, 0xff], Some((1.0, 2.0))).is_err());
    }

    #[test]
    fn a_picture_that_changed_in_any_way_is_noticed() {
        for ext in ["jpg", "png"] {
            let plain = picture(ext);
            let good = with_place(&plain, Some((51.5, -0.1))).unwrap();
            assert!(same_picture(&plain, &good));
            for n in [good.len() - 30, good.len() - 1] {
                let mut bad = good.clone();
                bad[n] ^= 1;
                assert!(!same_picture(&plain, &bad), "{ext} {n}");
            }
            assert!(!same_picture(&plain, &good[..good.len() - 9]));
        }
    }

    /// Both byte orders, with a maker's note, a preview, and a GPS list that only has a date.
    #[test]
    fn what_the_camera_wrote_stays() {
        for big in [true, false] {
            let s = |v: u16| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let l = |v: u32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let e = |tag: u16, kind: u16, n: u32, v: u32| {
                [&s(tag)[..], &s(kind), &l(n), &l(v)].concat()
            };
            let mut raw = if big {
                b"MM\0\x2a".to_vec()
            } else {
                b"II\x2a\0".to_vec()
            };
            raw.extend(l(8));
            // 8: main (Make, Exif, GPS), next at 50; 50: preview (its size), 68: Exif, 98: GPS
            raw.extend(s(3));
            raw.extend(e(0x010f, 2, 8, 116));
            raw.extend(e(0x8769, 4, 1, 68));
            raw.extend(e(GPS, 4, 1, 98));
            raw.extend(l(50));
            raw.extend(s(1));
            raw.extend(e(0x0100, 4, 1, 160));
            raw.extend(l(0));
            raw.extend(s(2));
            raw.extend(e(0x9003, 2, 20, 124));
            raw.extend(e(0x927c, 7, 6, 144));
            raw.extend(l(0));
            raw.extend(s(1));
            raw.extend(e(29, 2, 11, 150));
            raw.extend(l(0));
            assert_eq!(raw.len(), 116);
            raw.extend(b"TestCam\0");
            raw.extend(b"2020:01:02 03:04:05\0");
            raw.extend(b"maker!");
            raw.extend(b"2020:01:02\0");
            let plain = picture("jpg");
            let part = [EXIF, &raw].concat();
            let mut file = vec![0xff, 0xd8, 0xff, 0xe1];
            file.extend((part.len() as u16 + 2).to_be_bytes());
            file.extend(&part);
            file.extend(&plain[2..]);
            let was = read(&file, "jpg");
            assert_eq!(was.make.as_deref(), Some("TestCam"));

            let new = with_place(&file, Some((-43.5, 172.6))).unwrap();
            let is = read(&new, "jpg");
            assert_eq!((is.make.clone(), is.taken), (was.make.clone(), was.taken));
            let at = new.windows(6).position(|w| w == b"maker!").unwrap();
            assert_eq!(at, file.windows(6).position(|w| w == b"maker!").unwrap());
            let exif = exif::Reader::new()
                .read_from_container(&mut std::io::Cursor::new(&new))
                .unwrap();
            let field = |t, i| exif.get_field(t, i).is_some();
            assert!(field(exif::Tag::GPSDateStamp, exif::In::PRIMARY));
            assert!(field(exif::Tag::ImageWidth, exif::In::THUMBNAIL));
            let out = with_place(&new, None).unwrap();
            assert_eq!(read(&out, "jpg").latitude, None);
            assert_eq!(read(&out, "jpg").taken, was.taken);
        }
    }
}
