// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! When and where a video was taken, how big it is and how long: from the notes phones and cameras
//! put in MP4 and MOV files. Only those notes are read, never the video itself, so thousands of
//! videos take seconds.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{DateTime, FixedOffset, NaiveDateTime, Utc};

use super::metadata::Metadata;

/// No note is longer than this; one that says so is damaged.
const MOST: u64 = 1 << 20;

/// Whether a video's light goes above white, from the same notes. None: they don't say.
pub fn hdr(path: &Path) -> Option<bool> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    let mut r = std::io::BufReader::with_capacity(4096, file);
    // (down to how its pictures are packed: moov, trak, mdia, minf, stbl, stsd)
    let mut kind = Vec::new();
    find(
        &mut r,
        (0, len),
        &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"],
        &mut kind,
    );
    kind.iter().find_map(|b| packed(b))
}

/// The insides of every box at the end of that way down.
fn find<R: Read + Seek>(
    r: &mut R,
    (mut at, end): (u64, u64),
    way: &[&[u8; 4]],
    out: &mut Vec<Vec<u8>>,
) {
    let Some((first, rest)) = way.split_first() else {
        return;
    };
    // (a damaged file doesn't keep it busy)
    for _ in 0..10_000 {
        let mut h = [0u8; 16];
        if at + 8 > end
            || r.seek(SeekFrom::Start(at)).is_err()
            || r.read_exact(&mut h[..8]).is_err()
        {
            return;
        }
        let mut head = 8;
        let mut size = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        if size == 1 {
            if r.read_exact(&mut h[8..16]).is_err() {
                return;
            }
            size = u64_at(&h, 8).unwrap_or(0);
            head = 16;
        } else if size == 0 {
            size = end - at;
        }
        let next = at.saturating_add(size);
        if size < head || next > end {
            return;
        }
        if h[4..8] == **first {
            if rest.is_empty() {
                let mut b = Vec::new();
                if r.take((size - head).min(1 << 16))
                    .read_to_end(&mut b)
                    .is_ok()
                {
                    out.push(b);
                }
            } else {
                find(r, (at + head, next), rest, out);
            }
        }
        at = next;
    }
}

/// From how a track is packed (an "stsd" box): None for one that isn't a video, or doesn't say.
fn packed(b: &[u8]) -> Option<bool> {
    let kind = b.get(12..16)?;
    match kind {
        // (these two only ever hold Dolby's HDR)
        b"dvh1" | b"dvhe" => return Some(true),
        b"avc1" | b"avc3" | b"mp4v" | b"hvc1" | b"hev1" | b"av01" | b"vp09" => {}
        _ => return None,
    }
    let end = 8 + u32_at(b, 8)? as usize;
    let mut at = 8 + 86;
    while at + 8 <= end.min(b.len()) {
        let size = u32_at(b, at)? as usize;
        let colours = b.get(at + 4..at + 12);
        if colours == Some(b"colrnclx") || colours == Some(b"colrnclc") {
            // (after the primaries; 16: PQ, 18: HLG, 2: not said)
            let light = u16::from_be_bytes([*b.get(at + 14)?, *b.get(at + 15)?]);
            return (light != 2).then_some(light == 16 || light == 18);
        }
        if size < 8 {
            break;
        }
        at += size;
    }
    // (H.264 without a word on it is always the ordinary kind)
    matches!(kind, b"avc1" | b"avc3" | b"mp4v").then_some(false)
}

/// From its file. A video of another kind, or one without notes, has none: that's fine.
pub fn from_path(path: &Path) -> std::io::Result<Metadata> {
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut file = std::io::BufReader::with_capacity(4096, file);
    Ok(read(&mut file, len, name))
}

/// The same from anywhere it can be read: `len` bytes, called `name`.
pub fn read<R: Read + Seek>(from: &mut R, len: u64, name: &str) -> Metadata {
    let mut n = Notes::default();
    // (a damaged file says what could be read of it)
    let _ = boxes(from, 0, len, 0, &mut n);
    n.finish(name)
}

#[derive(Default)]
struct Notes {
    made: Option<DateTime<Utc>>,
    seconds: Option<f64>,
    size: Option<(u32, u32)>,
    place: Option<(f64, f64)>,
    keys: Vec<String>,
    said: Vec<(String, String)>,
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// Goes through the boxes between two places of the file, and into the ones that hold others.
fn boxes<R: Read + Seek>(
    r: &mut R,
    mut at: u64,
    end: u64,
    depth: u32,
    n: &mut Notes,
) -> std::io::Result<()> {
    while at + 8 <= end {
        r.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        r.read_exact(&mut h[..8])?;
        let mut head = 8;
        let mut size = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        if size == 1 {
            r.read_exact(&mut h[8..16])?;
            size = u64::from_be_bytes([h[8], h[9], h[10], h[11], h[12], h[13], h[14], h[15]]);
            head = 16;
        } else if size == 0 {
            size = end - at;
        }
        let kind = [h[4], h[5], h[6], h[7]];
        let next = at.saturating_add(size);
        if size < head || next > end {
            return Ok(());
        }
        let inside = at + head;
        let body = |r: &mut R| -> std::io::Result<Vec<u8>> {
            let mut b = Vec::new();
            r.take((next - inside).min(MOST)).read_to_end(&mut b)?;
            Ok(b)
        };
        match &kind {
            b"moov" | b"trak" | b"udta" if depth < 4 => boxes(r, inside, next, depth + 1, n)?,
            b"meta" if depth < 4 => {
                // (MP4 has four more bytes here, MOV hasn't)
                let mut b = [0u8; 8];
                r.read_exact(&mut b)?;
                let more = if b[..4] == [0; 4] { 4 } else { 0 };
                boxes(r, inside + more, next, depth + 1, n)?;
            }
            b"mvhd" => n.movie(&body(r)?),
            b"tkhd" => n.track(&body(r)?),
            b"\xa9xyz" => {
                let b = body(r)?;
                let text = String::from_utf8_lossy(b.get(4..).unwrap_or_default()).into_owned();
                n.place = n.place.or(place(&text));
            }
            b"loci" => n.place = n.place.or(old_place(&body(r)?)),
            b"keys" => n.keys = keys(&body(r)?),
            b"ilst" => {
                let b = body(r)?;
                n.list(&b);
            }
            _ => {}
        }
        at = next;
    }
    Ok(())
}

/// The names of the notes in the list after them.
fn keys(b: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = 8;
    while let Some(size) = u32_at(b, at).map(|s| s as usize).filter(|s| *s >= 8) {
        let Some(name) = b.get(at + 8..at + size) else {
            break;
        };
        out.push(String::from_utf8_lossy(name).into_owned());
        at += size;
    }
    out
}

/// "+37.7749-122.4194+010/" -> the two first numbers.
fn place(text: &str) -> Option<(f64, f64)> {
    let t = text.trim_matches(|c: char| c == '\0' || c.is_whitespace());
    let second = 1 + t.get(1..)?.find(['+', '-'])?;
    let rest = &t[second..];
    let end = rest
        .char_indices()
        .skip(1)
        .find(|(_, c)| !(c.is_ascii_digit() || *c == '.'))
        .map_or(rest.len(), |(i, _)| i);
    let (lat, lon) = (t[..second].parse().ok()?, rest[..end].parse().ok()?);
    let ok = (-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon);
    // (0, 0 is what a phone without a fix writes)
    (ok && (lat, lon) != (0.0, 0.0)).then_some((lat, lon))
}

/// The place as older phones and some programs note it: after a name, in 65536ths of a degree.
fn old_place(b: &[u8]) -> Option<(f64, f64)> {
    let name = b.get(6..)?.iter().position(|c| *c == 0)?;
    let at = |i: usize| Some(f64::from(u32_at(b, 6 + name + 2 + i)? as i32) / 65536.0);
    let (lon, lat) = (at(0)?, at(4)?);
    let ok = lat.abs() <= 90.0 && lon.abs() <= 180.0 && (lat, lon) != (0.0, 0.0);
    ok.then_some((lat, lon))
}

impl Notes {
    fn movie(&mut self, b: &[u8]) {
        let long = b.first() == Some(&1);
        let (made, scale, length) = if long {
            (u64_at(b, 4), u32_at(b, 20), u64_at(b, 24))
        } else {
            let v = |i| u32_at(b, i).map(u64::from);
            (v(4), u32_at(b, 12), v(16))
        };
        // (seconds since 1904; cameras whose clock was never set say 1904, 1970 or 2036)
        self.made = made
            .and_then(|t| i64::try_from(t).ok())
            .and_then(|t| DateTime::from_timestamp(t.checked_sub(2_082_844_800)?, 0))
            .filter(|t| {
                t.timestamp() > 631_152_000 && *t < Utc::now() + chrono::TimeDelta::days(2)
            });
        if let (Some(s), Some(l)) = (scale.filter(|s| *s > 0), length) {
            self.seconds = Some(l as f64 / f64::from(s)).filter(|s| *s > 0.0 && *s < 1e7);
        }
    }

    fn track(&mut self, b: &[u8]) {
        let i = if b.first() == Some(&1) { 36 } else { 24 };
        let m = |k: usize| u32_at(b, i + 16 + k * 4).unwrap_or(0) as i32;
        let (Some(w), Some(h)) = (u32_at(b, i + 52), u32_at(b, i + 56)) else {
            return;
        };
        let (w, h) = (w >> 16, h >> 16);
        if w == 0 || h == 0 || self.size.is_some() {
            return;
        }
        // (on its side: shown turned)
        let turned = m(0) == 0 && m(4) == 0;
        self.size = Some(if turned { (h, w) } else { (w, h) });
    }

    fn list(&mut self, b: &[u8]) {
        let mut at = 0;
        while let Some(size) = u32_at(b, at).map(|s| s as usize).filter(|s| *s >= 8) {
            let Some(item) = b.get(at..at + size) else {
                break;
            };
            let key = u32_at(item, 4).unwrap_or(0) as usize;
            // (inside: its length, "data", its kind, its language, then the text)
            if let Some(name) = key.checked_sub(1).and_then(|k| self.keys.get(k))
                && item.get(12..16) == Some(b"data")
                && let Some(text) = item.get(24..)
            {
                self.said
                    .push((name.clone(), String::from_utf8_lossy(text).into_owned()));
            }
            at += size;
        }
    }

    fn finish(self, name: &str) -> Metadata {
        let said = |end: &[&str]| {
            self.said
                .iter()
                .find(|(k, v)| end.iter().any(|e| k.ends_with(e)) && !v.trim().is_empty())
                .map(|(_, v)| v.trim().to_string())
        };
        // (Apple says the time with its zone; for others it's UTC, unless the file's name has the
        // time on the clock where it was)
        let taken = said(&["quicktime.creationdate"]).and_then(|t| with_zone(&t));
        let taken_local = match taken {
            Some(_) => None,
            None => in_name(name, self.made).or_else(|| {
                self.made
                    .map(|t| t.with_timezone(&chrono::Local).naive_local())
            }),
        };
        let place = said(&["location.ISO6709"])
            .and_then(|t| place(&t))
            .or(self.place);
        Metadata {
            taken,
            taken_local,
            latitude: place.map(|p| p.0),
            longitude: place.map(|p| p.1),
            make: said(&["quicktime.make", "android.manufacturer"]),
            model: said(&["quicktime.model", "android.model"]),
            width: self.size.map(|s| s.0),
            height: self.size.map(|s| s.1),
            seconds: self.seconds,
            pair: said(&["quicktime.content.identifier"]),
            ..Metadata::default()
        }
    }
}

/// "2024-01-05T14:03:09+1300" or with "+13:00".
fn with_zone(t: &str) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_str(t, "%Y-%m-%dT%H:%M:%S%z")
        .or_else(|_| DateTime::parse_from_rfc3339(t))
        .ok()
}

/// "20240105_140309.mp4", "VID_20240105_140309.mp4", "2024-01-05 14.03.09.mov": the time on the
/// phone. (Not Google's "PXL_…", which is UTC.) Only when it's within a zone of `made`.
pub(super) fn in_name(name: &str, made: Option<DateTime<Utc>>) -> Option<NaiveDateTime> {
    if name.starts_with("PXL_") {
        return None;
    }
    let digits: String = name
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || "_-. ".contains(*c))
        .filter(char::is_ascii_digit)
        .take(14)
        .collect();
    let t = NaiveDateTime::parse_from_str(&digits, "%Y%m%d%H%M%S")
        .ok()
        .filter(|_| digits.len() == 14)?;
    let near = made.is_none_or(|m| (t - m.naive_utc()).num_minutes().abs() <= 15 * 60);
    let sane = t.and_utc().timestamp() > 631_152_000
        && t < Utc::now().naive_utc() + chrono::TimeDelta::days(2);
    (near && sane).then_some(t)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn boxed(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
        b.extend(kind);
        b.extend(body);
        b
    }

    /// A track packed that way, with these notes after it.
    fn track(kind: &[u8; 4], notes: &[u8]) -> Vec<u8> {
        let mut entry = vec![0u8; 78];
        entry.extend(notes);
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend(boxed(kind, &entry));
        let mut b = boxed(b"stsd", &stsd);
        for k in [b"stbl", b"minf", b"mdia", b"trak"] {
            b = boxed(k, &b);
        }
        b
    }

    fn colours(curve: u16) -> Vec<u8> {
        let mut b = b"nclx".to_vec();
        for v in [9, curve, 9] {
            b.extend(v.to_be_bytes());
        }
        b.push(0);
        boxed(b"colr", &b)
    }

    #[test]
    fn a_video_says_whether_it_is_hdr() {
        let at = std::env::temp_dir().join(format!("ddp-hdr-{}", std::process::id()));
        let of = |tracks: &[Vec<u8>]| {
            let mut file = boxed(b"ftyp", b"isom");
            file.extend(boxed(b"moov", &tracks.concat()));
            std::fs::write(&at, file).unwrap();
            hdr(&at)
        };
        let sound = track(b"mp4a", &[]);
        let after = |curve| [boxed(b"hvcC", &[0; 30]), colours(curve)].concat();
        let hevc = |curve| of(&[sound.clone(), track(b"hvc1", &after(curve))]);
        assert_eq!(hevc(16), Some(true), "PQ");
        assert_eq!(hevc(18), Some(true), "HLG");
        assert_eq!(hevc(1), Some(false));
        assert_eq!(hevc(2), None, "not said");
        assert_eq!(of(&[track(b"hvc1", &[])]), None);
        assert_eq!(of(&[track(b"avc1", &[]), sound.clone()]), Some(false));
        assert_eq!(of(&[track(b"dvh1", &[])]), Some(true), "Dolby");
        assert_eq!(of(&[sound]), None);
        // (cut short, or with a size that can't be)
        let mut odd = boxed(b"colr", b"nclx");
        assert_eq!(of(&[track(b"hvc1", &odd)]), None);
        odd[3] = 0;
        assert_eq!(of(&[track(b"hvc1", &odd)]), None);
        std::fs::write(&at, b"not a video").unwrap();
        assert_eq!(hdr(&at), None);
        std::fs::remove_file(&at).unwrap();
        assert_eq!(hdr(&at), None);
    }

    /// A video's notes, without a video.
    pub(crate) fn sample(apple: bool, turned: bool) -> Vec<u8> {
        let utc = 1_704_416_589u32; // 2024-01-05 01:03:09 UTC
        let mut mvhd = vec![0u8; 100];
        mvhd[4..8].copy_from_slice(&(utc + 2_082_844_800).to_be_bytes());
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&42_500u32.to_be_bytes());
        let mut tkhd = vec![0u8; 84];
        let one = 65536u32.to_be_bytes();
        // (the matrix: as it is, or a quarter turn)
        for k in if turned { [1, 3] } else { [0, 4] } {
            tkhd[40 + k * 4..44 + k * 4].copy_from_slice(&one);
        }
        tkhd[76..80].copy_from_slice(&(1920u32 << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(1080u32 << 16).to_be_bytes());
        let mut sound = tkhd.clone();
        sound[76..84].fill(0);
        let mut moov = boxed(b"mvhd", &mvhd);
        moov.extend(boxed(b"trak", &boxed(b"tkhd", &sound)));
        moov.extend(boxed(b"trak", &boxed(b"tkhd", &tkhd)));
        if apple {
            let names = [
                "com.apple.quicktime.location.ISO6709",
                "com.apple.quicktime.creationdate",
                "com.apple.quicktime.model",
            ];
            let mut k = vec![0, 0, 0, 0, 0, 0, 0, 3];
            for n in names {
                k.extend(boxed(b"mdta", n.as_bytes()));
            }
            let mut list = Vec::new();
            for (i, t) in [
                "-45.0312+168.6626+310.000/",
                "2024-01-05T14:03:09+1300",
                "iPhone 15",
            ]
            .iter()
            .enumerate()
            {
                let mut d = vec![0, 0, 0, 1, 0, 0, 0, 0];
                d.extend(t.as_bytes());
                list.extend(boxed(&(i as u32 + 1).to_be_bytes(), &boxed(b"data", &d)));
            }
            let mut meta = boxed(b"keys", &k);
            meta.extend(boxed(b"ilst", &list));
            moov.extend(boxed(b"meta", &meta));
        } else {
            let mut xyz = vec![0, 18, 0x15, 0xc7];
            xyz.extend(b"+27.5916+086.5640/");
            moov.extend(boxed(b"udta", &boxed(b"\xa9xyz", &xyz)));
        }
        let mut f = boxed(b"ftyp", b"isom0000");
        f.extend(boxed(b"mdat", &[7; 5000]));
        f.extend(boxed(b"moov", &moov));
        f
    }

    fn read(name: &str, bytes: &[u8]) -> Metadata {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join(name);
        std::fs::write(&f, bytes).unwrap();
        from_path(&f).unwrap()
    }

    #[test]
    fn reads_what_phones_write() {
        let a = read("IMG_0042.MOV", &sample(true, true));
        assert_eq!(a.taken.unwrap().to_rfc3339(), "2024-01-05T14:03:09+13:00");
        assert_eq!((a.latitude, a.longitude), (Some(-45.0312), Some(168.6626)));
        assert_eq!((a.width, a.height), (Some(1080), Some(1920)), "turned");
        assert_eq!(a.model.as_deref(), Some("iPhone 15"));
        assert_eq!(a.seconds, Some(42.5));

        let b = read("20240105_064809.mp4", &sample(false, false));
        assert_eq!(
            b.taken_local.unwrap().to_string(),
            "2024-01-05 06:48:09",
            "the clock where it was, from its name"
        );
        assert_eq!((b.latitude, b.longitude), (Some(27.5916), Some(86.564)));
        assert_eq!((b.width, b.height), (Some(1920), Some(1080)));

        let utc = DateTime::from_timestamp(1_704_416_589, 0).unwrap();
        let here = utc.with_timezone(&chrono::Local).naive_local();
        for name in [
            "PXL_20240105_010309123.mp4",
            "holiday.mp4",
            "20190101_000000.mp4",
        ] {
            assert_eq!(
                read(name, &sample(false, false)).taken_local,
                Some(here),
                "{name}"
            );
        }
    }

    #[test]
    fn a_damaged_file_is_no_trouble() {
        let whole = sample(true, false);
        for cut in (0..whole.len()).step_by(7) {
            read("a.mp4", &whole[..cut]);
        }
        for i in (5000..whole.len()).step_by(3) {
            let mut b = whole.clone();
            b[i] = 0xff;
            read("a.mp4", &b);
        }
        assert_eq!(read("a.mkv", b"not that kind at all").seconds, None);
        let mut old = b"\0\0\0\0\x15\xc7Home\0\0".to_vec();
        for v in [168.5f64, -45.25, 0.0] {
            old.extend(((v * 65536.0) as i32).to_be_bytes());
        }
        assert_eq!(old_place(&old), Some((-45.25, 168.5)));
        assert_eq!(old_place(&old[..14]), None);
        assert_eq!(place("+00.0000+000.0000/"), None);
        assert_eq!(place("+91.0+10.0/"), None);
    }
}
