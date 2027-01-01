// SPDX-FileCopyrightText: © 2024 David Bliss
// SPDX-FileCopyrightText: © 2026 sweatshopking
//
// SPDX-License-Identifier: GPL-3.0-or-later
//
// Based on Fotema (core/src/photo/metadata.rs). Changes: camera, lens, exposure, size and HDR kind
// are read too; the time taken keeps its own time zone (Fotema read the local time as UTC).

use std::fs;
use std::io::{BufReader, Read};
use std::path::Path;

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveTime, TimeZone};
use exif::{Exif, In, Tag};

use super::gps::GPSLocation;
use super::{iptc, motion};

/// Bump when what is read changes: items scanned with an older version are read again.
pub const VERSION: u32 = 5;

/// The kind of HDR a picture carries. Every kind is kept when editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hdr {
    /// A JPEG with a gain map (Ultra HDR / ISO 21496-1), as phones take them.
    GainMapJpeg,
    /// Apple's HEIC with an HDR gain map.
    GainMapHeic,
    /// HEIF, AVIF, or JPEG XL stored as PQ or HLG.
    PqHlg,
}

impl Hdr {
    pub fn as_str(self) -> &'static str {
        match self {
            Hdr::GainMapJpeg => "ultrahdr",
            Hdr::GainMapHeic => "apple-gainmap",
            Hdr::PqHlg => "pq-hlg",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ultrahdr" => Some(Hdr::GainMapJpeg),
            "apple-gainmap" => Some(Hdr::GainMapHeic),
            "pq-hlg" => Some(Hdr::PqHlg),
            _ => None,
        }
    }
}

/// What the library keeps about one picture. Every field may be missing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Metadata {
    /// When it was taken, in the time zone it was taken in (when the camera said; else none).
    pub taken: Option<DateTime<FixedOffset>>,
    /// Taken at this local time, time zone unknown (most cameras before 2016).
    pub taken_local: Option<chrono::NaiveDateTime>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub f_number: Option<f64>,
    /// Seconds, e.g. 0.004 for 1/250 s.
    pub exposure: Option<f64>,
    pub iso: Option<u32>,
    /// Millimetres.
    pub focal_length: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// EXIF orientation 1-8.
    pub orientation: Option<u32>,
    pub hdr: Option<Hdr>,
    /// How long a video is.
    pub seconds: Option<f64>,
    /// A photo with a few seconds of video inside.
    pub moves: bool,
    /// Which burst it's of.
    pub burst: Option<String>,
    /// The name an iPhone gave to both the photo and the video of a Live Photo.
    pub pair: Option<String>,
    /// How many stars it was given.
    pub stars: Option<u8>,
    /// The words it's sorted under.
    pub tags: Vec<String>,
}

/// How much of each file is read: the camera's data sits at the start, so a scan reads this much
/// and not whole pictures (on a spinning drive that is the difference between minutes and hours).
const HEAD: u64 = 256 * 1024;

/// Opens a file to read only its start: tells the kernel not to read ahead (on a spinning drive
/// its read-ahead fetched megabytes of picture data no one looks at, per file).
fn open_for_head(path: &Path) -> std::io::Result<fs::File> {
    let f = fs::File::open(path)?;
    // SAFETY: a valid open descriptor; advice only, failure is harmless
    #[cfg(target_os = "linux")]
    unsafe {
        use std::os::fd::AsRawFd;
        libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_RANDOM);
    }
    Ok(f)
}

/// What can be read of the camera's notes: one damaged entry doesn't lose the others.
pub(super) fn read_exif<R: std::io::BufRead + std::io::Seek>(from: &mut R) -> Option<Exif> {
    exif::Reader::new()
        .continue_on_error(true)
        .read_from_container(from)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()
}

/// The same when they're by themselves.
pub(super) fn loose_exif(notes: Vec<u8>) -> Option<Exif> {
    exif::Reader::new()
        .continue_on_error(true)
        .read_raw(notes)
        .or_else(|e| e.distill_partial_result(|_| {}))
        .ok()
}

/// A JPEG XL keeps its notes in parts of their own.
fn from_jxl(path: &Path) -> Metadata {
    let (exif, words) = super::jxl::notes(path);
    let exif = exif.and_then(loose_exif);
    let mut m = exif.as_ref().map(from_exif).unwrap_or_default();
    let basics = super::jxl::basics(path);
    (m.width, m.height) = basics.map(|b| (b.w, b.h)).unzip();
    m.hdr = basics.filter(|b| b.bright).map(|_| Hdr::PqHlg);
    // (it says itself which way up it is, whatever its notes say, and it's turned as it's read)
    m.orientation = None;
    let said = motion::said(&words);
    m.burst = m.burst.or(said.burst);
    m.stars = m.stars.or(said.stars);
    m.tags = said.tags;
    when_by_name(&mut m, path);
    m
}

/// Without a date of its own: the one in its name, if there is one.
fn when_by_name(m: &mut Metadata, path: &Path) {
    if m.taken.is_none() && m.taken_local.is_none() {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        m.taken_local = super::movie::in_name(name, None);
    }
}

/// Reads a picture's metadata. A file with no EXIF at all still gives its size and HDR kind.
pub fn from_path(path: &Path) -> std::io::Result<Metadata> {
    let mut head = Vec::with_capacity(HEAD as usize);
    open_for_head(path)?.take(HEAD).read_to_end(&mut head)?;
    if super::jxl::is(path) {
        return Ok(from_jxl(path));
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    let heif = matches!(ext.as_deref(), Some("heic" | "heif" | "hif" | "avif"));
    // (these may keep their EXIF further in, or at the end: then, and only then, the whole file)
    let anywhere = heif || matches!(ext.as_deref(), Some("webp" | "png" | "tif" | "tiff"));
    let raw = super::file_types::is_raw(path);
    let exif = match read_exif(&mut std::io::Cursor::new(&head)) {
        // (most RAWs say it all in their first part, others need the whole file)
        _ if raw => super::raw::notes(&head)
            .filter(|e| when(e).1.is_some() || when(e).0.is_some())
            .or_else(|| super::raw::notes(&fs::read(path).ok()?)),
        None if anywhere && head.len() as u64 == HEAD => fs::File::open(path)
            .ok()
            .and_then(|f| read_exif(&mut BufReader::new(f))),
        e => e,
    };
    let mut m = exif.as_ref().map(from_exif).unwrap_or_default();
    // (what the picture is, not what its notes say: those stay as they were when it's cut or shrunk)
    if raw {
        // (the size of the photo, not of the small picture the file starts with)
        let known = m.width.zip(m.height).filter(|(w, _)| *w > 1000);
        (m.width, m.height) = known.or_else(|| super::raw::size(path)).unzip();
    } else if let Ok((w, h)) = image::ImageReader::new(std::io::Cursor::new(&head))
        .with_guessed_format()
        .map_err(image::ImageError::IoError)
        .and_then(|r| r.into_dimensions())
    {
        (m.width, m.height) = (Some(w), Some(h));
    }
    m.hdr = hdr_in(&head).filter(|_| !raw);
    let said = motion::said(&head);
    // (Samsung's phones have written the notes since 2021)
    let year = m.taken.map(|t| t.year());
    let year = year.or(m.taken_local.map(|t| t.year()));
    let samsung = m
        .make
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("samsung"));
    let old = samsung && year.is_some_and(|y| (2016..2022).contains(&y));
    m.moves = motion::has(path, &said, old);
    m.burst = m.burst.or(said.burst);
    m.stars = m.stars.or(said.stars);
    m.tags = said.tags;
    // (many write both: then the newer way counts, where words aren't cut short)
    if m.tags.is_empty() {
        m.tags = iptc::tags(&head, exif.as_ref());
    }
    when_by_name(&mut m, path);
    // libheif turns HEIF pictures upright itself: turning them again would show them sideways
    if heif {
        if m.orientation.is_some_and(|o| o >= 5) {
            (m.width, m.height) = (m.height, m.width);
        }
        m.orientation = None;
    }
    Ok(m)
}

/// What a JPEG or PNG that's only in memory says of how it lies and where it was taken.
pub fn lies(bytes: &[u8]) -> (Option<u32>, Option<(f64, f64)>) {
    let m = read_exif(&mut std::io::Cursor::new(bytes))
        .as_ref()
        .map(from_exif)
        .unwrap_or_default();
    (m.orientation, m.latitude.zip(m.longitude))
}

/// The stars and tags a JPEG or PNG that's only in memory has: what `from_path` would read there.
pub(super) fn marks(file: &[u8]) -> (Option<u8>, Vec<String>) {
    let head = &file[..file.len().min(HEAD as usize)];
    let mut exif = read_exif(&mut std::io::Cursor::new(head));
    if exif.is_none() && file.starts_with(b"\x89PNG") {
        exif = read_exif(&mut std::io::Cursor::new(file));
    }
    let said = motion::said(head);
    let stars = exif.as_ref().and_then(|e| from_exif(e).stars);
    let mut tags = said.tags;
    if tags.is_empty() {
        tags = iptc::tags(head, exif.as_ref());
    }
    (stars.or(said.stars), tags)
}

fn text(e: &Exif, tag: Tag) -> Option<String> {
    let f = e.get_field(tag, In::PRIMARY)?;
    let s = match &f.value {
        exif::Value::Ascii(v) => v
            .iter()
            .map(|b| {
                String::from_utf8_lossy(b)
                    .trim_matches(char::from(0))
                    .trim()
                    .to_string()
            })
            .find(|s| !s.is_empty())?,
        _ => f.display_value().to_string(),
    };
    (!s.is_empty()).then_some(s)
}

fn rational(e: &Exif, tag: Tag) -> Option<f64> {
    let f = e.get_field(tag, In::PRIMARY)?;
    let v = match &f.value {
        exif::Value::Rational(v) => v.first().map(|r| r.to_f64()),
        exif::Value::SRational(v) => v.first().map(|r| r.to_f64()),
        _ => f.value.get_uint(0).map(f64::from),
    }?;
    v.is_finite().then_some(v)
}

/// Where it was taken, if it says so.
pub(super) fn place_of(e: &Exif) -> Option<(f64, f64)> {
    let l = gps(e)?;
    let at = (l.latitude.to_f64_safe()?, l.longitude.to_f64_safe()?);
    // (0, 0 is what a phone without a fix writes)
    (at != (0.0, 0.0)).then_some(at)
}

fn from_exif(e: &Exif) -> Metadata {
    let (taken, taken_local) = when(e);
    let location = place_of(e);
    let (burst, pair) = match e.get_field(Tag::MakerNote, In::PRIMARY).map(|f| &f.value) {
        Some(exif::Value::Undefined(n, _)) => motion::apple(n),
        _ => (None, None),
    };
    let uint = |tag| {
        e.get_field(tag, In::PRIMARY)
            .and_then(|f| f.value.get_uint(0))
    };
    Metadata {
        taken,
        taken_local,
        latitude: location.map(|l| l.0),
        longitude: location.map(|l| l.1),
        make: text(e, Tag::Make),
        model: text(e, Tag::Model),
        lens: text(e, Tag::LensModel),
        f_number: rational(e, Tag::FNumber),
        exposure: rational(e, Tag::ExposureTime),
        iso: uint(Tag::PhotographicSensitivity),
        focal_length: rational(e, Tag::FocalLength),
        width: uint(Tag::PixelXDimension),
        height: uint(Tag::PixelYDimension),
        orientation: uint(Tag::Orientation).filter(|o| (1..=8).contains(o)),
        hdr: None,
        seconds: None,
        moves: false,
        burst,
        pair,
        tags: Vec::new(),
        stars: uint(Tag(exif::Context::Tiff, 0x4746))
            .and_then(|n| u8::try_from(n).ok())
            .filter(|n| (1..=5).contains(n)),
    }
}

/// When it was taken: with its time zone when the camera wrote one (OffsetTimeOriginal), else as
/// a local time.
fn when(e: &Exif) -> (Option<DateTime<FixedOffset>>, Option<chrono::NaiveDateTime>) {
    // (a scan of an old photo says only when it was scanned)
    let taken = e.get_field(Tag::DateTimeOriginal, In::PRIMARY);
    let Some(f) = taken.or_else(|| e.get_field(Tag::DateTimeDigitized, In::PRIMARY)) else {
        return (None, None);
    };
    let exif::Value::Ascii(ref v) = f.value else {
        return (None, None);
    };
    let Some(mut dt) = v.first().and_then(|a| exif::DateTime::from_ascii(a).ok()) else {
        return (None, None);
    };
    if let Some(off) = e.get_field(Tag::OffsetTimeOriginal, In::PRIMARY)
        && let exif::Value::Ascii(ref v) = off.value
        && let Some(a) = v.first()
    {
        let _ = dt.parse_offset(a);
    }
    let naive =
        NaiveDate::from_ymd_opt(dt.year.into(), dt.month.into(), dt.day.into()).and_then(|d| {
            NaiveTime::from_hms_opt(dt.hour.into(), dt.minute.into(), dt.second.into())
                .map(|t| d.and_time(t))
        });
    let Some(naive) = naive else {
        return (None, None);
    };
    match dt
        .offset
        .and_then(|m| FixedOffset::east_opt(i32::from(m) * 60))
    {
        // (the time written is local to the place: read it as that zone's local time)
        Some(zone) => (zone.from_local_datetime(&naive).single(), None),
        None => (None, Some(naive)),
    }
}

/// GPS latitude and longitude (Fotema's, after Loupe's).
fn gps(e: &Exif) -> Option<GPSLocation> {
    let (lat, lat_ref, lon, lon_ref) = (
        e.get_field(Tag::GPSLatitude, In::PRIMARY)?,
        e.get_field(Tag::GPSLatitudeRef, In::PRIMARY)?,
        e.get_field(Tag::GPSLongitude, In::PRIMARY)?,
        e.get_field(Tag::GPSLongitudeRef, In::PRIMARY)?,
    );
    match (&lat.value, &lat_ref.value, &lon.value, &lon_ref.value) {
        (
            exif::Value::Rational(lat),
            exif::Value::Ascii(lat_ref),
            exif::Value::Rational(lon),
            exif::Value::Ascii(lon_ref),
        ) => GPSLocation::for_exif(lat, lat_ref, lon, lon_ref),
        _ => None,
    }
}

/// The HDR kind, from the markers each format leaves in the file's first part.
pub fn hdr_kind(path: &Path) -> Option<Hdr> {
    if super::jxl::is(path) {
        return super::jxl::basics(path)
            .filter(|b| b.bright)
            .map(|_| Hdr::PqHlg);
    }
    let mut head = Vec::with_capacity(HEAD as usize);
    open_for_head(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut head)
        .ok()?;
    hdr_in(&head)
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn hdr_in(head: &[u8]) -> Option<Hdr> {
    if head.starts_with(&[0xFF, 0xD8]) {
        // Ultra HDR: the XMP names the gain map (hdrgm:) or the ISO 21496-1 box is there
        return (find(head, b"hdrgm:Version").is_some()
            || find(head, b"urn:iso:std:iso:ts:21496:-1").is_some())
        .then_some(Hdr::GainMapJpeg);
    }
    if head.get(4..8) == Some(b"ftyp") {
        if find(head, b"urn:com:apple:photo:2020:aux:hdrgainmap").is_some() {
            return Some(Hdr::GainMapHeic);
        }
        // a colour box 'colr' of type 'nclx': primaries(2) transfer(2) ... ; 16 = PQ, 18 = HLG
        let mut from = 0;
        while let Some(i) = find(&head[from..], b"nclx") {
            let at = from + i + 4;
            if let Some(t) = head.get(at + 2..at + 4) {
                let transfer = u16::from_be_bytes([t[0], t[1]]);
                if transfer == 16 || transfer == 18 {
                    return Some(Hdr::PqHlg);
                }
            }
            from = at;
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn hdr_markers() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(b"...<x hdrgm:Version=\"1.0\"/>...");
        assert_eq!(hdr_in(&jpeg), Some(Hdr::GainMapJpeg));
        assert_eq!(hdr_in(&[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]), None);

        let mut heic = b"\0\0\0\x18ftypheic".to_vec();
        heic.extend_from_slice(b"....urn:com:apple:photo:2020:aux:hdrgainmap");
        assert_eq!(hdr_in(&heic), Some(Hdr::GainMapHeic));

        let mut avif = b"\0\0\0\x18ftypavif....colr".to_vec();
        avif.extend_from_slice(b"nclx\x00\x09\x00\x10\x00\x09\x80"); // BT.2020 + PQ
        assert_eq!(hdr_in(&avif), Some(Hdr::PqHlg));
        let mut sdr = b"\0\0\0\x18ftypavif....colr".to_vec();
        sdr.extend_from_slice(b"nclx\x00\x01\x00\x0d\x00\x01\x80"); // sRGB
        assert_eq!(hdr_in(&sdr), None);
        for k in [Hdr::GainMapJpeg, Hdr::GainMapHeic, Hdr::PqHlg] {
            assert_eq!(Hdr::parse(k.as_str()), Some(k));
        }
    }

    /// A JPEG whose EXIF says: taken 14 Dec 2026 06:42 at +13:00, a camera, f/1.8, 1/250 s,
    /// ISO 50, 26 mm, at 36.8277 S 175.7905 E.
    pub(crate) fn sample_jpeg(with_offset: bool) -> Vec<u8> {
        use exif::experimental::Writer;
        use exif::{Field, Rational, Value};
        let f = |tag, value| Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        };
        let ascii = |s: &str| Value::Ascii(vec![s.as_bytes().to_vec()]);
        let r = |n, d| Rational { num: n, denom: d };
        let mut fields = vec![
            f(Tag::Make, ascii("Phone maker")),
            f(Tag::Model, ascii("Phone")),
            f(Tag::DateTimeOriginal, ascii("2026:12:14 06:42:10")),
            f(Tag::FNumber, Value::Rational(vec![r(18, 10)])),
            f(Tag::ExposureTime, Value::Rational(vec![r(1, 250)])),
            f(Tag::PhotographicSensitivity, Value::Short(vec![50])),
            f(Tag::FocalLength, Value::Rational(vec![r(26, 1)])),
            f(Tag::PixelXDimension, Value::Long(vec![4000])),
            f(Tag::PixelYDimension, Value::Long(vec![3000])),
            f(Tag::Orientation, Value::Short(vec![6])),
            f(Tag::GPSLatitudeRef, ascii("S")),
            f(
                Tag::GPSLatitude,
                Value::Rational(vec![r(36, 1), r(49, 1), r(3972, 100)]),
            ),
            f(Tag::GPSLongitudeRef, ascii("E")),
            f(
                Tag::GPSLongitude,
                Value::Rational(vec![r(175, 1), r(47, 1), r(2580, 100)]),
            ),
        ];
        if with_offset {
            fields.push(f(Tag::OffsetTimeOriginal, ascii("+13:00")));
        }
        let mut w = Writer::new();
        for x in &fields {
            w.push_field(x);
        }
        let mut tiff = std::io::Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        let tiff = tiff.into_inner();
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xD9]);
        jpeg
    }

    #[test]
    fn reads_what_the_camera_wrote() {
        let dir = std::env::temp_dir().join(format!("ddp-meta-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        fs::write(&p, sample_jpeg(true)).unwrap();
        let m = from_path(&p).unwrap();
        let taken = m.taken.unwrap();
        assert_eq!(
            taken.to_rfc3339(),
            "2026-12-14T06:42:10+13:00",
            "the local time, in its own zone"
        );
        assert_eq!(
            taken.timestamp(),
            1_797_183_730,
            "06:42 at +13:00 is 17:42 UTC the day before"
        );
        assert_eq!(m.taken_local, None);
        assert_eq!(
            (m.make.as_deref(), m.model.as_deref()),
            (Some("Phone maker"), Some("Phone"))
        );
        assert_eq!(
            (m.f_number, m.exposure, m.iso, m.focal_length),
            (Some(1.8), Some(0.004), Some(50), Some(26.0))
        );
        assert_eq!(
            (m.width, m.height, m.orientation),
            (Some(4000), Some(3000), Some(6))
        );
        assert!(
            (m.latitude.unwrap() + 36.8277).abs() < 1e-3,
            "{:?}",
            m.latitude
        );
        assert!(
            (m.longitude.unwrap() - 175.7905).abs() < 1e-3,
            "{:?}",
            m.longitude
        );

        fs::write(&p, sample_jpeg(false)).unwrap();
        let m = from_path(&p).unwrap();
        assert_eq!(m.taken, None, "no time zone written: none guessed");
        assert_eq!(m.taken_local.unwrap().to_string(), "2026-12-14 06:42:10");

        fs::write(&p, b"not a picture").unwrap();
        assert_eq!(
            from_path(&p).unwrap(),
            Metadata::default(),
            "junk: nothing, and no error"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}
