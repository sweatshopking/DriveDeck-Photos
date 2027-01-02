// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Printing. The desktop's own print window asks which printer, paper, and how many (through its
//! portal, as for picking a folder), the pages are made for that paper as a PDF, and the desktop
//! prints that. Where there's no such window, the PDF is opened in what the desktop opens those with.

use drivedeck_core::tr;
use std::io::{Seek, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, RgbImage};

/// More than anyone can see on paper from as near as a photo is looked at.
const DPI: f64 = 300.0;
const QUALITY: u8 = 93;
/// Between the photos of one page, in mm.
const GAP: f64 = 4.0;
#[cfg(target_os = "linux")]
const MOST_MM: f64 = 3000.0;

/// A sheet as it's held, in mm, and its edges a printer can't reach: top, right, bottom, left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Paper {
    pub wide: f64,
    pub high: f64,
    pub edges: [f64; 4],
}

impl Paper {
    /// What's in most printers here, for when the desktop doesn't say.
    pub fn usual() -> Self {
        let (wide, high) = if letter() {
            (215.9, 279.4)
        } else {
            (210.0, 297.0)
        };
        Paper {
            wide,
            high,
            edges: [6.0; 4],
        }
    }
}

#[cfg(windows)]
use crate::desktop::letter_paper as letter;

#[cfg(not(windows))]
fn letter() -> bool {
    let lang = ["LC_ALL", "LC_PAPER", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|v| !v.is_empty()))
        .unwrap_or_default();
    ["_US", "_CA", "_MX", "_PH", "_CO", "_CL", "_VE"]
        .iter()
        .any(|c| lang.contains(c))
}

/// How the photos are put on the pages.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    /// How many on each: 1, 2, 4, or 9.
    pub each: usize,
    /// The whole place is filled, and what sticks out is cut off. Else all of the photo is there.
    pub fill: bool,
}

/// A place on the page in mm, from its top left.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

fn spots(p: &Paper, each: usize) -> Vec<Spot> {
    let [top, right, bottom, left] = p.edges;
    let (w, h) = (p.wide - left - right, p.high - top - bottom);
    let (across, down) = match each {
        0 | 1 => (1, 1),
        2 if w > h => (2, 1),
        2 => (1, 2),
        3 | 4 => (2, 2),
        _ => (3, 3),
    };
    let one = |all: f64, n: usize| (all - GAP * (n - 1) as f64) / n as f64;
    let (w, h) = (one(w, across), one(h, down));
    (0..across * down)
        .map(|n| Spot {
            x: left + (n % across) as f64 * (w + GAP),
            y: top + (n / across) as f64 * (h + GAP),
            w,
            h,
        })
        .collect()
}

/// The photo as it goes in a place: turned when it's bigger like that, cut to fill it if asked, and
/// as fine as paper shows. And where it is then: in the middle.
fn fitted(img: DynamicImage, to: &Spot, fill: bool) -> Option<(RgbImage, Spot)> {
    let mut img = on_white(img);
    if (img.width() > img.height()) != (to.w > to.h) && img.width() != img.height() {
        img = image::imageops::rotate90(&img);
    }
    let (w, h) = (f64::from(img.width()), f64::from(img.height()));
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let by = match fill {
        true => (to.w / w).max(to.h / h),
        false => (to.w / w).min(to.h / h),
    };
    let size = |mm: f64, have: f64| (mm / 25.4 * DPI).round().clamp(1.0, have.max(1.0)) as u32;
    // (the part that's shown, in pixels of the photo)
    let (pw, ph) = ((to.w / by).min(w), (to.h / by).min(h));
    let (mw, mh) = (pw * by, ph * by);
    let (ow, oh) = (size(mw, pw), size(mh, ph));
    let how = fast_image_resize::ResizeOptions::new().crop((w - pw) / 2.0, (h - ph) / 2.0, pw, ph);
    let mut out = DynamicImage::new_rgb8(ow, oh);
    fast_image_resize::Resizer::new()
        .resize(&DynamicImage::ImageRgb8(img), &mut out, &how)
        .ok()?;
    let spot = Spot {
        x: to.x + (to.w - mw) / 2.0,
        y: to.y + (to.h - mh) / 2.0,
        w: mw,
        h: mh,
    };
    Some((out.into_rgb8(), spot))
}

/// (Paper shows through what's see-through.)
fn on_white(img: DynamicImage) -> RgbImage {
    if !img.color().has_alpha() {
        return img.into_rgb8();
    }
    let img = img.into_rgba8();
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y);
        let a = u32::from(p[3]);
        let c = |n: usize| ((u32::from(p[n]) * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([c(0), c(1), c(2)])
    })
}

/// A PDF while it's written: each thing in it has a number, and the end says where each is.
struct Pdf<W: Write> {
    to: W,
    at: u64,
    places: Vec<u64>,
}

impl<W: Write> Pdf<W> {
    fn begin(to: W) -> std::io::Result<Self> {
        let mut pdf = Pdf {
            to,
            at: 0,
            // (1 and 2: what's in it, which is only known at the end)
            places: vec![0; 2],
        };
        // (the second line says that it isn't plain text)
        pdf.put(b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\n")?;
        Ok(pdf)
    }

    fn put(&mut self, b: &[u8]) -> std::io::Result<()> {
        self.at += b.len() as u64;
        self.to.write_all(b)
    }

    /// One thing, with these bytes in it if there are any. Its number.
    fn add(&mut self, says: &str, inside: Option<&[u8]>) -> std::io::Result<usize> {
        self.places.push(0);
        let n = self.places.len();
        self.add_as(n, says, inside)
    }

    fn add_as(&mut self, n: usize, says: &str, inside: Option<&[u8]>) -> std::io::Result<usize> {
        self.places[n - 1] = self.at;
        match inside {
            None => self.put(format!("{n} 0 obj\n<<{says}>>\nendobj\n").as_bytes())?,
            Some(b) => {
                let long = b.len();
                self.put(format!("{n} 0 obj\n<<{says}/Length {long}>>\nstream\n").as_bytes())?;
                self.put(b)?;
                self.put(b"\nendstream\nendobj\n")?;
            }
        }
        Ok(n)
    }

    fn end(mut self, pages: &[usize]) -> std::io::Result<W> {
        let list: String = pages.iter().map(|p| format!("{p} 0 R ")).collect();
        self.add_as(1, "/Type/Catalog/Pages 2 0 R", None)?;
        let all = format!("/Type/Pages/Count {}/Kids[{list}]", pages.len());
        self.add_as(2, &all, None)?;
        let from = self.at;
        let count = self.places.len() + 1;
        let mut end = format!("xref\n0 {count}\n0000000000 65535 f \n");
        for p in &self.places {
            end.push_str(&format!("{p:010} 00000 n \n"));
        }
        end.push_str(&format!(
            "trailer\n<</Size {count}/Root 1 0 R>>\nstartxref\n{from}\n%%EOF\n"
        ));
        self.put(end.as_bytes())?;
        self.to.flush()?;
        Ok(self.to)
    }
}

/// What came of it: how many photos are on the pages, and why the first that isn't couldn't be.
#[derive(Debug, Default, PartialEq)]
pub struct Made {
    pub photos: usize,
    pub problem: Option<String>,
}

/// Makes the pages. `next` gives each photo in turn (None: no more), and why one can't be read.
pub fn pages<W: Write>(
    to: W,
    paper: &Paper,
    look: &Look,
    mut next: impl FnMut() -> Option<Result<DynamicImage, String>>,
) -> std::io::Result<(W, Made)> {
    let places = spots(paper, look.each);
    let mm = |v: f64| v * 72.0 / 25.4;
    let mut pdf = Pdf::begin(to)?;
    let (mut done, mut all) = (Made::default(), Vec::new());
    let mut more = true;
    while more {
        let (mut names, mut draw) = (String::new(), String::new());
        let mut n = 0;
        // (one that can't be read leaves no gap)
        while n < places.len() {
            let img = match next() {
                None => {
                    more = false;
                    break;
                }
                Some(i) => i,
            };
            let img = img.and_then(|i| {
                fitted(i, &places[n], look.fill).ok_or_else(|| tr!("This photo can't be read."))
            });
            let (img, at) = match img {
                Ok(i) => i,
                Err(e) => {
                    done.problem.get_or_insert(e);
                    continue;
                }
            };
            let (w, h) = img.dimensions();
            let mut jpeg = Vec::new();
            JpegEncoder::new_with_quality(&mut jpeg, QUALITY)
                .write_image(&img, w, h, ExtendedColorType::Rgb8)
                .map_err(std::io::Error::other)?;
            let says = format!(
                "/Type/XObject/Subtype/Image/Width {w}/Height {h}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/DCTDecode"
            );
            let id = pdf.add(&says, Some(&jpeg))?;
            names.push_str(&format!("/P{n} {id} 0 R"));
            // (a PDF counts from the bottom)
            draw.push_str(&format!(
                "q {:.3} 0 0 {:.3} {:.3} {:.3} cm /P{n} Do Q\n",
                mm(at.w),
                mm(at.h),
                mm(at.x),
                mm(paper.high - at.y - at.h)
            ));
            n += 1;
        }
        if n == 0 {
            break;
        }
        done.photos += n;
        let inside = pdf.add("", Some(draw.as_bytes()))?;
        let says = format!(
            "/Type/Page/Parent 2 0 R/MediaBox[0 0 {:.3} {:.3}]/Resources<</XObject<<{names}>>>>/Contents {inside} 0 R",
            mm(paper.wide),
            mm(paper.high)
        );
        all.push(pdf.add(&says, None)?);
    }
    Ok((pdf.end(&all)?, done))
}

// ---------------- the desktop's print window ----------------

/// What was chosen there, to print with.
pub struct Chosen {
    #[cfg(target_os = "linux")]
    token: u32,
    pub paper: Paper,
    /// Only these pages, the first and last of each part, counted from 0. None: all of them.
    only: Option<Vec<(usize, usize)>>,
}

impl Chosen {
    /// Whether this page is wanted, counted from 0. (The desktop leaves that to the app.)
    pub fn wants(&self, page: usize) -> bool {
        let only = self.only.as_ref();
        only.is_none_or(|o| o.iter().any(|(a, b)| (*a..=*b).contains(&page)))
    }
}

pub enum Asked {
    Print(Chosen),
    /// Closed without printing.
    No,
    /// This desktop has none for other apps.
    NoWindow,
}

#[cfg(target_os = "linux")]
mod portal {
    use super::*;
    use crate::desktop::{Answer, answered};
    use std::collections::HashMap;
    use std::os::fd::AsFd;
    use zbus::zvariant::{Fd, OwnedValue, Value};

    const PRINT: &str = "org.freedesktop.portal.Print";

    /// Asks which printer and paper. It waits for the answer: never on the window's thread.
    pub fn ask(title: &str) -> Result<Asked, String> {
        let none: HashMap<&str, Value> = HashMap::new();
        let answer = answered(PRINT, "PreparePrint", |options| {
            ("", title, none.clone(), none.clone(), options)
        });
        let mut r = match answer {
            Ok(Answer::Yes(r)) => r,
            Ok(Answer::No) => return Ok(Asked::No),
            Ok(Answer::Failed) => return Err(failed()),
            Err(zbus::Error::MethodError(name, ..)) if no_window(name.as_str()) => {
                return Ok(Asked::NoWindow);
            }
            Err(e) => return Err(e.to_string()),
        };
        let token = r.remove("token").and_then(|t| u32::try_from(t).ok());
        let mut all = |name| {
            let v = r.remove(name);
            v.and_then(|v| HashMap::<String, OwnedValue>::try_from(v).ok())
                .unwrap_or_default()
        };
        Ok(Asked::Print(Chosen {
            token: token.unwrap_or(0),
            paper: paper(&all("page-setup")),
            only: only(&all("settings")),
        }))
    }

    /// (No portal, or none of its parts on this desktop prints.)
    fn no_window(error: &str) -> bool {
        [
            "UnknownMethod",
            "UnknownInterface",
            "ServiceUnknown",
            "UnknownObject",
            "NameHasNoOwner",
        ]
        .iter()
        .any(|e| error.ends_with(e))
    }

    /// Prints a PDF with what was chosen. False: it was stopped there.
    pub fn send(title: &str, pdf: &std::fs::File, with: &Chosen) -> Result<bool, String> {
        let answer = answered(PRINT, "Print", |mut options| {
            options.insert("token", Value::from(with.token));
            ("", title, Fd::from(pdf.as_fd()), options)
        });
        match answer.map_err(|e| e.to_string())? {
            Answer::Yes(_) => Ok(true),
            Answer::No => Ok(false),
            Answer::Failed => Err(failed()),
        }
    }

    fn failed() -> String {
        tr!("the desktop couldn't print it")
    }

    /// The pages as the window says them: "0-2,5".
    pub(super) fn only(said: &HashMap<String, OwnedValue>) -> Option<Vec<(usize, usize)>> {
        let is = |name: &str| said.get(name).and_then(|v| <&str>::try_from(v).ok());
        let parts = is("page-ranges").filter(|_| is("print-pages") == Some("ranges"))?;
        let parts = parts.split(',').filter_map(|p| {
            let (a, b) = p.split_once('-').unwrap_or((p, p));
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        });
        Some(parts.collect()).filter(|p: &Vec<_>| !p.is_empty())
    }

    /// The paper as the window says it: how big, and how it's held.
    pub(super) fn paper(said: &HashMap<String, OwnedValue>) -> Paper {
        let usual = Paper::usual();
        let mm = |name: &str| {
            let v = said.get(name)?;
            let v = f64::try_from(v).or_else(|_| i32::try_from(v).map(f64::from));
            v.ok().filter(|v| v.is_finite())
        };
        let size = |name| mm(name).filter(|v| (20.0..MOST_MM).contains(v));
        let (mut wide, mut high) = size("Width")
            .zip(size("Height"))
            .unwrap_or((usual.wide, usual.high));
        let held = said
            .get("Orientation")
            .and_then(|v| <&str>::try_from(v).ok());
        if held.is_some_and(|o| o.contains("landscape")) {
            (wide, high) = (high, wide);
        }
        // (never so wide that nothing's left)
        let edge = |name: &str, of: f64| mm(name).unwrap_or(6.0).clamp(0.0, of / 4.0);
        Paper {
            wide,
            high,
            edges: [
                edge("MarginTop", high),
                edge("MarginRight", wide),
                edge("MarginBottom", high),
                edge("MarginLeft", wide),
            ],
        }
    }
}

#[cfg(target_os = "linux")]
pub use portal::{ask, send};

/// (Elsewhere the pages open in the PDF viewer.)
#[cfg(not(target_os = "linux"))]
pub fn ask(_title: &str) -> Result<Asked, String> {
    Ok(Asked::NoWindow)
}

#[cfg(not(target_os = "linux"))]
pub fn send(_title: &str, _pdf: &std::fs::File, _with: &Chosen) -> Result<bool, String> {
    Ok(false)
}

/// Where the pages are while they're needed. (Not with the things in memory: a few hundred photos take
/// some GB.)
fn place() -> std::io::Result<PathBuf> {
    let dir = drivedeck_core::core::cache_home().join("drivedeck-photos/print");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// For making the pages: it has no name, and it's gone from the drive as soon as it's closed.
pub fn file() -> std::io::Result<std::fs::File> {
    tempfile::tempfile_in(place()?)
}

/// Those that were opened earlier go, if they're this old.
pub fn clear(old: Duration) {
    let mut left = place().and_then(|d| clear_in(&d, old)).unwrap_or_default();
    // (Windows keeps those the viewer has open: for ten minutes it's tried again, then when Photos starts)
    for _ in 0..120 {
        if left.is_empty() || !cfg!(windows) {
            return;
        }
        std::thread::sleep(Duration::from_secs(5));
        left.retain(|f| std::fs::remove_file(f).is_err() && f.exists());
    }
}

/// (The viewer may still be reading those of just now.)
pub const READ: Duration = Duration::from_secs(60);

/// Those that couldn't go.
fn clear_in(dir: &Path, old: Duration) -> std::io::Result<Vec<PathBuf>> {
    let mut left = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let made = e.metadata().and_then(|m| m.modified());
        let is = made.map_or(Duration::MAX, |m| m.elapsed().unwrap_or(Duration::MAX));
        let ours = e.file_name().to_string_lossy().starts_with(NAME) && is >= old;
        if ours && std::fs::remove_file(e.path()).is_err() {
            left.push(e.path());
        }
    }
    Ok(left)
}

const NAME: &str = "drivedeck-photos-print-";

/// Opens the pages in what the desktop opens a PDF with. Nobody else can read them, and the last ones
/// go when there are new ones or Photos starts again.
pub fn open(pdf: &mut std::fs::File) -> Result<(), String> {
    let why = |e: std::io::Error| crate::changes::why(&e);
    let file = place().and_then(|d| open_in(pdf, &d)).map_err(why)?;
    match crate::desktop::open_file(&file) {
        true => Ok(()),
        false => {
            let _ = std::fs::remove_file(&file);
            Err(tr!("no app on this computer opens a PDF"))
        }
    }
}

fn open_in(pdf: &mut std::fs::File, dir: &Path) -> std::io::Result<PathBuf> {
    clear_in(dir, READ)?;
    let mut to = tempfile::Builder::new()
        .prefix(NAME)
        .suffix(".pdf")
        .tempfile_in(dir)?;
    pdf.rewind()?;
    std::io::copy(pdf, &mut to)?;
    let (_, path) = to.keep().map_err(|e| e.error)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: Paper = Paper {
        wide: 210.0,
        high: 297.0,
        edges: [5.0; 4],
    };

    fn near(a: f64, b: f64) -> bool {
        (a - b).abs() < 0.3
    }

    fn photo(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_fn(w, h, |x, _| {
            // (the left tenth is red)
            image::Rgb(if x < w / 10 { [250, 0, 0] } else { [0, 0, 250] })
        }))
    }

    #[test]
    fn every_place_is_on_the_part_of_the_paper_that_prints() {
        for p in [
            A4,
            Paper {
                wide: 152.4,
                high: 101.6,
                edges: [0.0, 12.0, 3.0, 0.0],
            },
        ] {
            for each in [1, 2, 4, 9] {
                let all = spots(&p, each);
                assert_eq!(all.len(), each);
                for (n, s) in all.iter().enumerate() {
                    assert!(s.w > 0.0 && s.h > 0.0);
                    assert!(s.x >= p.edges[3] - 1e-9 && s.y >= p.edges[0] - 1e-9);
                    assert!(s.x + s.w <= p.wide - p.edges[1] + 1e-9);
                    assert!(s.y + s.h <= p.high - p.edges[2] + 1e-9);
                    for o in &all[..n] {
                        let apart = o.x + o.w < s.x || s.x + s.w < o.x || o.y + o.h < s.y;
                        assert!(apart, "{each}: {o:?} {s:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn all_of_it_or_the_whole_place() {
        let to = Spot {
            x: 10.0,
            y: 10.0,
            w: 100.0,
            h: 200.0,
        };
        // lying down: turned, and all of it there, in the middle
        let (img, at) = fitted(photo(3000, 1000), &to, false).unwrap();
        assert!(near(at.h, 200.0) && near(at.w, 66.7) && near(at.x, 26.7) && near(at.y, 10.0));
        assert!(img.height() == 2362 && near(f64::from(img.width()), 787.0 + 0.2));
        assert!(img.get_pixel(5, 5)[0] > 200, "its left side is up");
        // filled: as big as the place, with the sides cut off evenly
        let (img, at) = fitted(photo(3000, 1000), &to, true).unwrap();
        assert!(near(at.w, 100.0) && near(at.h, 200.0) && near(at.x, 10.0));
        assert!(img.get_pixel(5, 5)[2] > 200, "the red edge is cut off");
        let has = f64::from(img.height()) / f64::from(img.width());
        assert!((has - 2.0).abs() < 0.01);
        // a small one isn't blown up in the file, and a square one isn't turned
        let (img, at) = fitted(photo(40, 40), &to, false).unwrap();
        assert!(img.dimensions() == (40, 40) && near(at.w, 100.0) && near(at.y, 60.0));
        assert!(img.get_pixel(1, 1)[0] > 200);
        // see-through: paper
        let clear = DynamicImage::new_rgba8(10, 20);
        let (img, _) = fitted(clear, &to, false).unwrap();
        assert_eq!(img.get_pixel(5, 5).0, [255; 3]);
        // one pixel, and a strip
        for (w, h) in [(1, 1), (5000, 1), (1, 5000)] {
            for fill in [true, false] {
                assert!(fitted(photo(w, h), &to, fill).is_some(), "{w} {h}");
            }
        }
    }

    /// Where each thing is, as the end of the file says: and it's really there.
    fn sound(pdf: &[u8]) -> usize {
        let find = |from: usize, w: &[u8]| {
            let at = pdf[from..].windows(w.len()).position(|x| x == w);
            at.map(|a| a + from)
        };
        let text = |from: usize, long: usize| String::from_utf8_lossy(&pdf[from..from + long]);
        let end = find(pdf.len() - 60, b"startxref\n").unwrap() + 10;
        let table: usize = text(end, pdf.len() - end)
            .lines()
            .next()
            .unwrap()
            .parse()
            .unwrap();
        assert!(pdf[table..].starts_with(b"xref\n0 ") && pdf.ends_with(b"%%EOF\n"));
        let t = text(table, pdf.len() - table).into_owned();
        let count: usize = t.lines().nth(1).unwrap()[2..].parse().unwrap();
        for n in 1..count {
            let line = t.lines().nth(2 + n).unwrap();
            assert_eq!(line.len(), 19);
            let at: usize = line[..10].parse().unwrap();
            assert!(pdf[at..].starts_with(format!("{n} 0 obj\n").as_bytes()));
        }
        pdf.windows(11).filter(|w| w == b"/Type/Page/").count()
    }

    #[test]
    fn pages_as_many_as_it_takes() {
        let make = |n: usize, look: Look| {
            let mut left = n;
            pages(Vec::new(), &A4, &look, || {
                left = left.checked_sub(1)?;
                Some(match left {
                    1 => Err("no such photo".into()),
                    _ => Ok(photo(300, 200)),
                })
            })
            .unwrap()
        };
        let look = |each| Look { each, fill: false };
        for (n, each, sheets) in [(1, 1, 1), (5, 1, 4), (5, 4, 1), (6, 4, 2), (9, 9, 1)] {
            let (pdf, made) = make(n, look(each));
            assert_eq!(sound(&pdf), sheets, "{n} on {each}");
            assert_eq!(made.photos, if n > 1 { n - 1 } else { 1 });
            assert_eq!(made.problem.is_some(), n > 1);
        }
        let (pdf, made) = pages(Vec::new(), &A4, &look(1), || None).unwrap();
        assert!(sound(&pdf) == 0 && made == Made::default());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_paper_as_the_window_says_it() {
        use std::collections::HashMap;
        use zbus::zvariant::{OwnedValue, Value};
        let said = |all: &[(&str, Value)]| -> HashMap<String, OwnedValue> {
            let own = |v: &Value| v.try_to_owned().unwrap();
            all.iter().map(|(k, v)| (k.to_string(), own(v))).collect()
        };
        let a6 = [
            ("Width", Value::from(105.0)),
            ("Height", Value::from(148.0)),
            ("MarginTop", Value::from(3.0)),
            ("MarginBottom", Value::from(900.0)),
            ("MarginLeft", Value::from(-4.0)),
            ("MarginRight", Value::from(f64::NAN)),
        ];
        let p = portal::paper(&said(&a6));
        assert_eq!(
            (p.wide, p.high, p.edges),
            (105.0, 148.0, [3.0, 6.0, 37.0, 0.0])
        );
        let mut lying = a6.to_vec();
        lying.push(("Orientation", Value::from("reverse_landscape")));
        let p = portal::paper(&said(&lying));
        assert_eq!((p.wide, p.high), (148.0, 105.0));
        // nothing, or nonsense: what's usual
        for odd in [
            vec![],
            vec![("Width", Value::from(0.0)), ("Height", Value::from("x"))],
        ] {
            let p = portal::paper(&said(&odd));
            assert!(p.wide > 200.0 && p.high > 270.0);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_the_pages_that_were_asked_for() {
        use std::collections::HashMap;
        use zbus::zvariant::{OwnedValue, Value};
        let wanted = |pages: &str, which: &str| -> Vec<usize> {
            let said: HashMap<String, OwnedValue> =
                [("print-pages", pages), ("page-ranges", which)]
                    .map(|(k, v)| (k.into(), Value::from(v).try_to_owned().unwrap()))
                    .into();
            let c = Chosen {
                token: 1,
                paper: A4,
                only: portal::only(&said),
            };
            (0..7).filter(|p| c.wants(*p)).collect()
        };
        assert_eq!(wanted("ranges", "0-2,5"), [0, 1, 2, 5]);
        assert_eq!(wanted("ranges", "4"), [4]);
        assert!(wanted("ranges", "20-30").is_empty());
        // all of them, or nothing that can be read
        for (p, w) in [("all", "0-1"), ("ranges", ""), ("ranges", "x-y")] {
            assert_eq!(wanted(p, w).len(), 7);
        }
    }

    /// With a pretend print window, on a bus of its own:
    /// `DDP_OWN_BUS=1 dbus-run-session -- cargo test prints_with -- --ignored`
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a session bus of its own"]
    fn prints_with_what_was_chosen() {
        use std::collections::HashMap;
        use std::io::Read;
        use zbus::zvariant::{OwnedFd, OwnedObjectPath, OwnedValue, Value};
        assert!(
            std::env::var_os("DDP_OWN_BUS").is_some(),
            "never on the real desktop"
        );
        async fn answer(
            h: zbus::message::Header<'_>,
            c: &zbus::Connection,
            options: &HashMap<String, OwnedValue>,
            code: u32,
            says: HashMap<&str, Value<'_>>,
        ) -> OwnedObjectPath {
            let token = <&str>::try_from(&options["handle_token"]).unwrap();
            let who = h.sender().unwrap().trim_start_matches(':');
            let who = who.replace('.', "_");
            let path = format!("/org/freedesktop/portal/desktop/request/{who}/{token}");
            let path = OwnedObjectPath::try_from(path).unwrap();
            let of = "org.freedesktop.portal.Request";
            c.emit_signal(None::<&str>, &path, of, "Response", &(code, says))
                .await
                .unwrap();
            path
        }
        fn code(title: &str) -> u32 {
            match title {
                "closed" => 1,
                "broken" => 2,
                _ => 0,
            }
        }
        type Said = HashMap<String, OwnedValue>;
        struct Portal;
        #[zbus::interface(name = "org.freedesktop.portal.Print")]
        #[allow(clippy::too_many_arguments)]
        impl Portal {
            async fn prepare_print(
                &self,
                #[zbus(header)] h: zbus::message::Header<'_>,
                #[zbus(connection)] c: &zbus::Connection,
                _parent: &str,
                title: &str,
                _settings: Said,
                _setup: Said,
                options: Said,
            ) -> OwnedObjectPath {
                let setup = HashMap::from([
                    ("Width", Value::from(100.0)),
                    ("Height", Value::from(150.0)),
                    ("Orientation", Value::from("landscape")),
                ]);
                let settings = HashMap::from([
                    ("print-pages", Value::from("ranges")),
                    ("page-ranges", Value::from("1-2")),
                ]);
                let says = HashMap::from([
                    ("token", Value::from(77u32)),
                    ("page-setup", Value::from(setup)),
                    ("settings", Value::from(settings)),
                ]);
                answer(h, c, &options, code(title), says).await
            }
            async fn print(
                &self,
                #[zbus(header)] h: zbus::message::Header<'_>,
                #[zbus(connection)] c: &zbus::Connection,
                _parent: &str,
                title: &str,
                fd: OwnedFd,
                options: Said,
            ) -> OwnedObjectPath {
                assert_eq!(u32::try_from(&options["token"]).unwrap(), 77);
                let mut all = String::new();
                let mut f = std::fs::File::from(std::os::fd::OwnedFd::from(fd));
                f.read_to_string(&mut all).unwrap();
                assert_eq!(all, "%PDF");
                answer(h, c, &options, code(title), HashMap::new()).await
            }
        }
        assert!(matches!(ask("yes"), Ok(Asked::NoWindow)));
        let _bus = zbus::blocking::connection::Builder::session()
            .unwrap()
            .name("org.freedesktop.portal.Desktop")
            .unwrap()
            .serve_at("/org/freedesktop/portal/desktop", Portal)
            .unwrap()
            .build()
            .unwrap();
        let Ok(Asked::Print(c)) = ask("yes") else {
            panic!()
        };
        assert_eq!((c.paper.wide, c.paper.high), (150.0, 100.0));
        assert!(!c.wants(0) && c.wants(1) && c.wants(2));
        assert!(matches!(ask("closed"), Ok(Asked::No)));
        assert!(ask("broken").is_err());
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"%PDF").unwrap();
        for (title, went) in [("yes", Ok(true)), ("closed", Ok(false))] {
            f.rewind().unwrap();
            assert_eq!(send(title, &f, &c), went);
        }
        f.rewind().unwrap();
        assert!(send("broken", &f, &c).is_err(), "it isn't kept quiet");
    }

    #[test]
    fn only_the_last_pages_are_kept() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("else.pdf"), "x").unwrap();
        let mut f = tempfile::tempfile().unwrap();
        f.write_all(b"%PDF one").unwrap();
        let one = open_in(&mut f, d.path()).unwrap();
        // (read by a viewer that's slow to start)
        let two = open_in(&mut f, d.path()).unwrap();
        assert!(one.exists() && std::fs::read(&two).unwrap() == b"%PDF one");
        let then = std::time::SystemTime::now() - 2 * READ;
        let old = std::fs::File::options().write(true).open(&one).unwrap();
        old.set_modified(then).unwrap();
        drop(old);
        let three = open_in(&mut f, d.path()).unwrap();
        assert!(!one.exists() && two.exists() && three.exists());
        // the private place closes: all of them
        clear_in(d.path(), Duration::ZERO).unwrap();
        assert!(!two.exists() && !three.exists());
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }
}
