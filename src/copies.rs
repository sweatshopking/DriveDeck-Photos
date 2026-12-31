// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds the same photo kept twice. Two lists, never mixed: files that are the same byte for byte,
//! and pictures that only look alike (made smaller, sent through a messenger, saved again). In the
//! first, the extra ones are ticked; in the second nothing is. Nothing here deletes anything.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};

use image::{RgbImage, imageops};
use sha2::{Digest, Sha256};

use crate::engine::thumbnailify::Thumbnailer;
use crate::engine::thumbs;
use crate::glance::small;
use crate::storage::files::only_if_here;

/// A file to compare.
#[derive(Debug, Clone, PartialEq)]
pub struct One {
    pub id: i64,
    pub account: String,
    pub file: PathBuf,
    pub video: bool,
    pub size: u64,
    pub modified: i64,
    /// Its width and height, where known.
    pub across: (u32, u32),
    /// Only online: what its service says its content adds up to (`online::sum_of` a file here is the
    /// same for the same content), or "" where it says nothing.
    pub online: Option<String>,
}

pub type Sum = [u8; 32];

/// What was found out about files that are still as they were then (by their number in the library).
#[derive(Debug, Default)]
pub struct Known {
    pub sums: HashMap<i64, Sum>,
    /// None: nothing to tell it by.
    pub looks: HashMap<i64, Option<Look>>,
    /// The ones that aren't written down yet.
    pub new_sums: Vec<i64>,
    pub new_looks: Vec<i64>,
}

fn held<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Photos that are the same, or look it. `key` stays the same as long as they do.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub key: Sum,
    pub alike: bool,
    pub items: Vec<One>,
}

/// What a picture looks like, in few bits: where it gets lighter or darker, and its colours.
#[derive(Debug, Clone, PartialEq)]
pub struct Look {
    bits: [u64; 4],
    colours: [u8; 48],
    ratio: f32,
}

/// Of the 256 bits, as many may differ. Saving a photo again or making it smaller changes a few;
/// the next shot of a burst changes many more.
const DIFFER: u32 = 10;

/// Goes up when looks are taken differently: older ones are then taken again.
pub const LOOKS: u8 = 1;

impl Look {
    /// None for a picture with too little in it to tell by (a clear sky, a page of text).
    pub fn of(img: &RgbImage) -> Option<Look> {
        let (w, h) = img.dimensions();
        if w < 32 || h < 32 {
            return None;
        }
        let small = imageops::resize(img, 17, 16, imageops::FilterType::Triangle);
        let light = |x: u32, y: u32| {
            let [r, g, b] = small.get_pixel(x, y).0.map(i32::from);
            (r * 299 + g * 587 + b * 114) / 1000
        };
        let (mut bits, mut flat) = ([0u64; 4], 0);
        for y in 0..16 {
            for x in 0..16 {
                let d = light(x + 1, y) - light(x, y);
                if d.abs() <= 2 {
                    flat += 1;
                }
                if d > 2 {
                    let n = (y * 16 + x) as usize;
                    bits[n / 64] |= 1 << (n % 64);
                }
            }
        }
        if flat > 200 {
            return None;
        }
        let four = imageops::resize(img, 4, 4, imageops::FilterType::Triangle);
        Some(Look {
            bits,
            colours: four.into_raw().try_into().ok()?,
            ratio: w as f32 / h as f32,
        })
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b: Vec<u8> = self.bits.iter().flat_map(|n| n.to_le_bytes()).collect();
        b.extend(self.colours);
        b.extend(self.ratio.to_le_bytes());
        b
    }

    pub fn from_bytes(b: &[u8]) -> Option<Look> {
        if b.len() != 84 {
            return None;
        }
        let mut bits = [0; 4];
        for (n, b) in bits.iter_mut().zip(b.as_chunks::<8>().0) {
            *n = u64::from_le_bytes(*b);
        }
        Some(Look {
            bits,
            colours: b[32..80].try_into().ok()?,
            ratio: f32::from_le_bytes(b[80..].try_into().ok()?),
        })
    }

    /// A sixteenth of the bits.
    fn piece(&self, n: usize) -> u16 {
        (self.bits[n / 4] >> (n % 4 * 16)) as u16
    }

    pub fn like(&self, o: &Look) -> bool {
        let mut n = 0;
        for (a, b) in self.bits.iter().zip(&o.bits) {
            n += (a ^ b).count_ones();
            if n > DIFFER {
                return false;
            }
        }
        (self.ratio / o.ratio - 1.0).abs() < 0.02
            && self
                .colours
                .iter()
                .zip(&o.colours)
                .all(|(a, b)| a.abs_diff(*b) < 14)
    }
}

/// How far it is: looking at sizes and files, then at pictures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Going {
    pub pictures: bool,
    pub done: usize,
    pub of: usize,
}

/// Everything that's there twice. `None`: stopped. `fine`: groups you said are no copies.
pub fn find(
    all: Vec<One>,
    fine: &HashSet<Sum>,
    known: &Mutex<Known>,
    stop: &AtomicBool,
    tell: &(dyn Fn(Going) + Sync),
) -> Option<Vec<Group>> {
    let mut out = Vec::new();
    // the same size first: only those are read at all
    let mut sizes: HashMap<u64, Vec<&One>> = HashMap::new();
    for o in all.iter().filter(|o| o.size > 0) {
        sizes.entry(o.size).or_default().push(o);
    }
    let same: Vec<Vec<&One>> = sizes.into_values().filter(|v| v.len() > 1).collect();
    let of = same.iter().map(Vec::len).sum();
    let mut extra: HashSet<i64> = HashSet::new();
    let mut done = 0;
    for of_size in same {
        let (here, far): (Vec<&One>, Vec<&One>) = of_size.iter().partition(|o| o.online.is_none());
        let far = by(&far, stop, |o| Ok(o.online.clone().unwrap_or_default()), 1)?;
        if far.iter().any(|(sum, _)| !sum.is_empty()) {
            // (what's online can't be read here: only its service's own sum tells, never how it looks)
            let mut lots: Vec<(String, Vec<&One>)> = by(&here, stop, sum_of, 1)?;
            for (sum, v) in far.into_iter().filter(|f| !f.0.is_empty()) {
                match lots.iter_mut().find(|l| l.0 == sum) {
                    Some(l) => l.1.extend(v),
                    None => lots.push((sum, v)),
                }
            }
            for (sum, v) in lots {
                let v = once_each(v);
                if v.len() < 2 {
                    continue;
                }
                extra.extend(v[1..].iter().map(|o| o.id));
                let key = Sha256::digest(format!("online\0{sum}")).into();
                if !fine.contains(&key) {
                    out.push(Group {
                        key,
                        alike: false,
                        items: v.into_iter().cloned().collect(),
                    });
                }
            }
            done += of_size.len();
            continue;
        }
        let of_size = here;
        // (a small part of each, and only of those with the same all of it)
        for (_, alike) in by(&of_size, stop, |o| part(&o.file), 2)? {
            for (sum, v) in by(&alike, stop, |o| whole_known(o, known), 2)? {
                let v = once_each(v);
                if v.len() < 2 {
                    continue;
                }
                extra.extend(v[1..].iter().map(|o| o.id));
                if !fine.contains(&sum) {
                    out.push(Group {
                        key: sum,
                        alike: false,
                        items: v.into_iter().cloned().collect(),
                    });
                }
            }
        }
        done += of_size.len();
        tell(Going {
            pictures: false,
            done,
            of,
        });
    }
    // what they look like (one of each lot that's the same will do)
    let photos: Vec<&One> = all
        .iter()
        .filter(|o| !o.video && !extra.contains(&o.id))
        .collect();
    let looks = looks(&photos, known, stop, tell)?;
    for g in together(&looks, stop)? {
        let v = once_each(g.into_iter().map(|i| photos[i]).collect());
        if v.len() < 2 {
            continue;
        }
        let key = key_of(&v);
        if !fine.contains(&key) {
            out.push(Group {
                key,
                alike: true,
                items: v.into_iter().cloned().collect(),
            });
        }
    }
    // the most room to win first
    out.sort_by_key(|g| {
        let all: u64 = g.items.iter().map(|o| o.size).sum();
        let most = g.items.iter().map(|o| o.size).max().unwrap_or(0);
        (std::cmp::Reverse(all - most), g.items[0].id)
    });
    Some(out)
}

fn key_of(v: &[&One]) -> Sum {
    let mut names: Vec<String> = v
        .iter()
        .map(|o| format!("{}\0{}\0{}\0", o.account, o.file.display(), o.size))
        .collect();
    names.sort();
    Sha256::digest(names.concat()).into()
}

/// One file seen in two places (a link, a folder inside another one) isn't two.
fn once_each(v: Vec<&One>) -> Vec<&One> {
    use crate::storage::files::which;
    let mut seen = HashSet::new();
    v.into_iter()
        .filter(|o| o.online.is_some() || which(&o.file).is_some_and(|w| seen.insert(w)))
        .collect()
}

/// Those with the same sum together, when there are at least so many.
fn by<'a, S: Eq + std::hash::Hash>(
    v: &[&'a One],
    stop: &AtomicBool,
    sum: impl Fn(&One) -> std::io::Result<S>,
    least: usize,
) -> Option<Vec<(S, Vec<&'a One>)>> {
    let mut m: HashMap<S, Vec<&One>> = HashMap::new();
    for o in v {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        // (one that can't be read is no copy of anything)
        if let Ok(s) = sum(o) {
            m.entry(s).or_default().push(o);
        }
    }
    Some(m.into_iter().filter(|(_, v)| v.len() >= least).collect())
}

fn sum_of(o: &One) -> std::io::Result<String> {
    only_if_here(&o.file)?;
    crate::online::sum_of(&mut File::open(&o.file)?)
}

/// The start, the middle and the end of a file.
fn part(file: &Path) -> std::io::Result<Sum> {
    const EACH: u64 = 32 * 1024;
    only_if_here(file)?;
    let mut f = File::open(file)?;
    let long = f.metadata()?.len();
    let mut h = Sha256::new();
    for at in [0, long / 2, long.saturating_sub(EACH)] {
        f.seek(SeekFrom::Start(at))?;
        let mut b = Vec::with_capacity(EACH as usize);
        (&mut f).take(EACH).read_to_end(&mut b)?;
        h.update(&b);
    }
    Ok(h.finalize().into())
}

fn whole(file: &Path) -> std::io::Result<Sum> {
    only_if_here(file)?;
    let mut f = File::open(file)?;
    let mut h = Sha256::new();
    let mut b = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut b)?;
        if n == 0 {
            return Ok(h.finalize().into());
        }
        h.update(&b[..n]);
    }
}

fn whole_known(o: &One, known: &Mutex<Known>) -> std::io::Result<Sum> {
    if let Some(s) = held(known).sums.get(&o.id) {
        return Ok(*s);
    }
    let s = whole(&o.file)?;
    let mut k = held(known);
    k.sums.insert(o.id, s);
    k.new_sums.push(o.id);
    Ok(s)
}

fn looks(
    photos: &[&One],
    known: &Mutex<Known>,
    stop: &AtomicBool,
    tell: &(dyn Fn(Going) + Sync),
) -> Option<Vec<Option<Look>>> {
    let out = Mutex::new(vec![None; photos.len()]);
    let next = AtomicUsize::new(0);
    // (half the computer at most: it's a long job in the background)
    let n = std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(1, 5));
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| {
                let th = Thumbnailer::build(&thumbs::cache_dir());
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= photos.len() || stop.load(Ordering::Relaxed) {
                        break;
                    }
                    let id = photos[i].id;
                    let before = held(known).looks.get(&id).cloned();
                    let look = before.unwrap_or_else(|| {
                        // (one that can't be shown just now is asked again the next time)
                        let far = photos[i].online.is_some();
                        if far && crate::glance::metered() {
                            return None;
                        }
                        let crate::glance::Glance::Is(img) = small(&th, &photos[i].file) else {
                            return None;
                        };
                        let look = Look::of(&img.into_rgb8());
                        let mut k = held(known);
                        k.looks.insert(id, look.clone());
                        k.new_looks.push(id);
                        look
                    });
                    held(&out)[i] = look;
                    if i.is_multiple_of(50) || i + 1 == photos.len() {
                        tell(Going {
                            pictures: true,
                            done: i + 1,
                            of: photos.len(),
                        });
                    }
                }
            });
        }
    });
    (!stop.load(Ordering::Relaxed)).then(|| out.into_inner().unwrap_or_else(|e| e.into_inner()))
}

/// Which look alike, by their place in the list. Each is like the first of its lot (so a row of
/// slowly changing pictures doesn't become one).
fn together(looks: &[Option<Look>], stop: &AtomicBool) -> Option<Vec<Vec<usize>>> {
    let mut taken = vec![false; looks.len()];
    // (ten bits may differ: of eleven pieces, one at least is the same. So only those with a piece
    // in common are compared, and a big library takes no longer than a small one, photo for photo)
    const PIECES: usize = DIFFER as usize + 1;
    let mut with: HashMap<(usize, u16), Vec<usize>> = HashMap::new();
    for (i, l) in looks.iter().enumerate() {
        for n in 0..PIECES {
            if let Some(l) = l {
                with.entry((n, l.piece(n))).or_default().push(i);
            }
        }
    }
    let mut out = Vec::new();
    for i in 0..looks.len() {
        if stop.load(Ordering::Relaxed) {
            return None;
        }
        let (Some(a), false) = (&looks[i], taken[i]) else {
            continue;
        };
        let mut g = vec![i];
        let mut near: Vec<usize> = (0..PIECES)
            .filter_map(|n| with.get(&(n, a.piece(n))))
            .flatten()
            .copied()
            .filter(|j| *j > i)
            .collect();
        near.sort_unstable();
        near.dedup();
        for j in near {
            if !taken[j] && looks[j].as_ref().is_some_and(|b| a.like(b)) {
                taken[j] = true;
                g.push(j);
            }
        }
        if g.len() > 1 {
            out.push(g);
        }
    }
    Some(out)
}

/// The ones to tick at first in a lot that's the same byte for byte: all but the best of each
/// account (one in another account may well be a backup), and never one that's a favourite, in an
/// album, with stars or a tag, or a Live Photo, where the one that stays isn't. `marks`: a number for
/// each of those.
pub fn extra(g: &Group, marks: &dyn Fn(i64) -> HashSet<i64>) -> HashSet<i64> {
    if g.alike {
        return HashSet::new();
    }
    let mut out = HashSet::new();
    let accounts: HashSet<&str> = g.items.iter().map(|o| o.account.as_str()).collect();
    for a in accounts {
        let mut here: Vec<(&One, HashSet<i64>)> = g
            .items
            .iter()
            .filter(|o| o.account == a)
            .map(|o| (o, marks(o.id)))
            .collect();
        here.sort_by_key(|(o, m)| {
            let name = o.file.file_stem().unwrap_or_default().to_string_lossy();
            (
                // (the one that's here stays: nothing has to be fetched, and it can be looked into)
                o.online.is_some(),
                std::cmp::Reverse(m.len()),
                named_as_copy(&name),
                in_passing(&o.file),
                o.modified,
                o.file.as_os_str().len(),
                o.file.clone(),
            )
        });
        if let Some(((_, best), rest)) = here.split_first() {
            out.extend(
                rest.iter()
                    .filter(|(_, m)| m.is_subset(best))
                    .map(|(o, _)| o.id),
            );
        }
    }
    out
}

/// The best of photos that look the same: the most pixels, then the biggest file.
pub fn best(g: &Group) -> Option<&One> {
    let raw = |o: &One| crate::engine::file_types::is_raw(&o.file);
    g.items
        .iter()
        .max_by_key(|o| (pixels(o), raw(o), o.size, std::cmp::Reverse(o.id)))
}

fn pixels(o: &One) -> u64 {
    u64::from(o.across.0) * u64::from(o.across.1)
}

/// Every one of a lot that may go when all of them are asked for: of the same files all but one, in
/// other accounts too; of those that look the same the ones of lower quality than the best. What's
/// marked in a way that the one that stays isn't is still left, and so is what can't be told apart:
/// a JPEG and a HEIC of one size say nothing by how big the file is.
pub fn lesser(g: &Group, marks: &dyn Fn(i64) -> HashSet<i64>) -> HashSet<i64> {
    if !g.alike {
        let mut one = g.clone();
        // (as if in one account: one stays in all, not one in each)
        one.items.iter_mut().for_each(|o| o.account.clear());
        return extra(&one, marks);
    }
    let Some(best) = best(g).filter(|b| pixels(b) > 0) else {
        return HashSet::new();
    };
    let kind = |o: &One| {
        let e = o.file.extension().unwrap_or_default().to_string_lossy();
        match e.to_lowercase().as_str() {
            "jpeg" => "jpg".to_string(),
            e => e.to_string(),
        }
    };
    let has = marks(best.id);
    g.items
        .iter()
        .filter(|o| pixels(o) > 0)
        .filter(|o| {
            pixels(o) < pixels(best)
                || (pixels(o) == pixels(best) && o.size < best.size && kind(o) == kind(best))
        })
        .filter(|o| marks(o.id).is_subset(&has))
        .map(|o| o.id)
        .collect()
}

/// Folders things land in by themselves: the one put somewhere on purpose is the one to keep.
fn in_passing(file: &Path) -> bool {
    file.parent()
        .into_iter()
        .flat_map(Path::components)
        .any(|c| {
            let c = c.as_os_str().to_string_lossy().to_lowercase();
            [
                "download",
                "saved",
                "whatsapp",
                "messenger",
                "telegram",
                "backup",
                "temp",
            ]
            .iter()
            .any(|w| c.contains(w))
        })
}

/// "IMG_1 (2)", "IMG_1 - Copy", "copy of IMG_1".
fn named_as_copy(name: &str) -> bool {
    let n = name.trim().to_lowercase();
    let number = n
        .strip_suffix(')')
        .and_then(|n| n.rsplit_once('('))
        .is_some_and(|(_, d)| {
            !d.is_empty() && d.len() < 4 && d.bytes().all(|b| b.is_ascii_digit())
        });
    number || n.ends_with("copy") || n.starts_with("copy of ") || n.contains("-copy")
}

/// Right before deleting: each lot still has one that stays, and it and the ticked ones are as they
/// were when they were compared. Gives the files that may go. `far`: is one that's only online still
/// there, as it was? `stays`: it's the one that stays, so that has to be certain.
pub fn may_go(
    groups: &[Group],
    ticked: &HashSet<i64>,
    far: &dyn Fn(&One, bool) -> bool,
) -> HashSet<PathBuf> {
    let here = |o: &One| {
        std::fs::metadata(&o.file).is_ok_and(|m| {
            let at = m.modified().ok();
            let at = at.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            m.len() == o.size && at.map_or(0, |d| d.as_secs() as i64) == o.modified
        })
    };
    let as_it_was = |o: &One, stays: bool| match o.online {
        Some(_) => far(o, stays),
        None => here(o),
    };
    let mut out = HashSet::new();
    for g in groups {
        let (go, mut stay): (Vec<&One>, Vec<&One>) =
            g.items.iter().partition(|o| ticked.contains(&o.id));
        // (one that's here is quicker to look at than one that has to be asked for)
        stay.sort_by_key(|o| o.online.is_some());
        // (only the lots something goes from: looking at all of them takes minutes on a hard drive)
        if go.is_empty() || !stay.into_iter().any(|o| as_it_was(o, true)) {
            continue;
        }
        out.extend(
            go.into_iter()
                .filter(|o| as_it_was(o, false))
                .map(|o| o.file.clone()),
        );
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Which of the two sums of a file can be made.
    #[cfg(windows)]
    pub(crate) fn sums(f: &Path) -> [bool; 2] {
        [part(f).is_ok(), whole(f).is_ok()]
    }
    use image::Rgb;

    /// A picture with something in it, different for each number.
    fn drawn(n: u32, w: u32, h: u32) -> RgbImage {
        RgbImage::from_fn(w, h, |x, y| {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let k = n as f32;
            let c = |f: f32| {
                let s = ((u * (5.0 + k * 1.7) + f).sin() * (v * (7.0 + k) - f * 2.0).cos()) * 0.5;
                ((s + 0.5) * 255.0) as u8
            };
            Rgb([c(0.3), c(1.1 + k), c(2.2)])
        })
    }

    fn one(id: i64, account: &str, file: PathBuf) -> One {
        let m = std::fs::metadata(&file).unwrap();
        let at = m.modified().unwrap();
        One {
            id,
            account: account.into(),
            video: false,
            size: m.len(),
            modified: at.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64,
            across: (0, 0),
            online: None,
            file,
        }
    }

    #[test]
    fn smaller_or_saved_again_is_alike_and_another_shot_is_not() {
        let img = drawn(1, 600, 400);
        let a = Look::of(&img).unwrap();
        let small = imageops::resize(&img, 240, 160, imageops::FilterType::Triangle);
        assert!(a.like(&Look::of(&small).unwrap()));
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 40)
            .encode_image(&img)
            .unwrap();
        let again = image::load_from_memory(jpeg.get_ref()).unwrap().into_rgb8();
        assert!(a.like(&Look::of(&again).unwrap()));
        // the camera moved a little, another picture, another shape, other colours
        let moved = imageops::crop_imm(&img, 30, 0, 570, 380).to_image();
        assert!(!a.like(&Look::of(&moved).unwrap()));
        assert!(!a.like(&Look::of(&drawn(2, 600, 400)).unwrap()));
        let wide = imageops::resize(&img, 600, 300, imageops::FilterType::Triangle);
        assert!(!a.like(&Look::of(&wide).unwrap()));
        let grey = RgbImage::from_fn(600, 400, |x, y| {
            let [r, g, b] = img.get_pixel(x, y).0.map(u32::from);
            Rgb([((r * 299 + g * 587 + b * 114) / 1000) as u8; 3])
        });
        assert!(!a.like(&Look::of(&grey).unwrap()));
        assert_eq!(Look::from_bytes(&a.to_bytes()), Some(a.clone()));
        let looks = [
            Some(a.clone()),
            None,
            Look::of(&moved),
            Look::of(&again),
            Look::of(&small),
        ];
        let g = together(&looks, &AtomicBool::new(false)).unwrap();
        assert_eq!(g, [vec![0, 3, 4]]);
        // nothing to tell by
        assert!(Look::of(&RgbImage::from_pixel(300, 200, Rgb([90, 120, 200]))).is_none());
    }

    #[test]
    fn finds_the_same_files_and_only_those() {
        let d = tempfile::tempdir().unwrap();
        let put = |name: &str, bytes: &[u8]| {
            let f = d.path().join(name);
            std::fs::write(&f, bytes).unwrap();
            f
        };
        let big: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        // (the same size, start, middle and end; one byte differs in between)
        let mut nearly = big.clone();
        nearly[60_000] ^= 1;
        let a = one(1, "a", put("a.mp4", &big));
        let b = one(2, "a", put("b (1).mp4", &big));
        let c = one(3, "a", put("c.mp4", &nearly));
        let link = d.path().join("d.mp4");
        std::fs::hard_link(d.path().join("a.mp4"), &link).unwrap();
        let l = one(4, "a", link);
        let e = one(5, "a", put("e.mp4", b""));
        let e2 = one(6, "a", put("e2.mp4", b""));
        let all: Vec<One> = [a, b, c, l, e, e2]
            .into_iter()
            .map(|o| One { video: true, ..o })
            .collect();
        let run = |fine: &HashSet<Sum>| {
            let known = Mutex::new(Known::default());
            find(all.clone(), fine, &known, &AtomicBool::new(false), &|_| {})
        };
        let g = run(&HashSet::new()).unwrap();
        assert_eq!(g.len(), 1);
        assert!(!g[0].alike);
        assert_eq!(g[0].items.iter().map(|o| o.id).collect::<Vec<_>>(), [1, 2]);
        assert!(run(&HashSet::from([g[0].key])).unwrap().is_empty());
        let known = Mutex::new(Known::default());
        assert!(
            find(
                all.clone(),
                &HashSet::new(),
                &known,
                &AtomicBool::new(true),
                &|_| {}
            )
            .is_none()
        );

        let ticked = extra(&g[0], &|_| HashSet::new());
        assert_eq!(ticked, HashSet::from([2]));
        assert_eq!(
            may_go(&g, &ticked, &|_, _| false),
            HashSet::from([d.path().join("b (1).mp4")])
        );
        // never all of them, and never when the one that stays has changed or gone
        assert!(may_go(&g, &HashSet::from([1, 2]), &|_, _| false).is_empty());
        std::fs::write(d.path().join("a.mp4"), b"something else").unwrap();
        assert!(may_go(&g, &ticked, &|_, _| false).is_empty());
        std::fs::remove_file(d.path().join("a.mp4")).unwrap();
        assert!(may_go(&g, &ticked, &|_, _| false).is_empty());
    }

    #[test]
    fn all_of_lower_quality_but_never_the_best() {
        let one = |id: i64, file: &str, account: &str, across, size| One {
            id,
            file: file.into(),
            account: account.into(),
            video: false,
            size,
            modified: id,
            across,
            online: None,
        };
        let lot = |alike, items| Group {
            key: Default::default(),
            alike,
            items,
        };
        let none = |_: i64| HashSet::new();
        let g = lot(
            true,
            vec![
                one(1, "/a/small.jpg", "x", (800, 600), 90),
                one(2, "/a/big.jpg", "x", (4000, 3000), 50),
                one(3, "/a/saved-again.JPEG", "x", (3000, 4000), 40),
                one(4, "/a/other-kind.heic", "x", (4000, 3000), 20),
                one(5, "/a/just-as-good.jpg", "x", (4000, 3000), 50),
                one(6, "/a/not-known.jpg", "x", (0, 0), 1),
                one(7, "/b/elsewhere.jpg", "y", (400, 300), 5),
            ],
        );
        assert_eq!(best(&g).unwrap().id, 2);
        assert_eq!(lesser(&g, &none), HashSet::from([1, 3, 7]));
        // a small one that's a favourite is left, unless the best is one too
        let small = |id| HashSet::from_iter((id == 1).then_some(0));
        assert_eq!(lesser(&g, &small), HashSet::from([3, 7]));
        let both = |id| HashSet::from_iter((id < 3).then_some(0));
        assert_eq!(lesser(&g, &both), HashSet::from([1, 3, 7]));
        // the same file in two accounts: one stays in all
        let same = || {
            vec![
                one(1, "/a/p.jpg", "x", (1, 1), 9),
                one(2, "/b/p.jpg", "y", (1, 1), 9),
            ]
        };
        assert!(extra(&lot(false, same()), &none).is_empty());
        assert_eq!(lesser(&lot(false, same()), &none).len(), 1);
    }

    #[test]
    fn what_you_care_about_is_never_ticked() {
        let o = |id: i64, account: &str, name: &str, modified: i64| One {
            id,
            account: account.into(),
            file: PathBuf::from(format!("/x/{name}")),
            video: false,
            size: 10,
            modified,
            across: (0, 0),
            online: None,
        };
        let g = |items: Vec<One>| Group {
            key: [0; 32],
            alike: false,
            items,
        };
        let none = |_: i64| HashSet::new();
        let two = g(vec![o(1, "a", "p (1).jpg", 5), o(2, "a", "p.jpg", 9)]);
        assert_eq!(extra(&two, &none), HashSet::from([1]));
        let sent = g(vec![
            o(1, "a", "Downloads/p.jpg", 5),
            o(2, "a", "Camera Roll/p.jpg", 5),
        ]);
        assert_eq!(extra(&sent, &none), HashSet::from([1]));
        // the copy is the favourite: it stays, the other goes
        let heart = |i: i64| HashSet::from_iter((i == 1).then_some(0));
        assert_eq!(extra(&two, &heart), HashSet::from([2]));
        // each in an album of its own: neither
        assert!(extra(&two, &|i| HashSet::from([i])).is_empty());
        // one in each account: neither
        // the same one online: the one here stays, unless that would lose what's yours
        let far = One {
            online: Some("sum".into()),
            ..o(1, "a", "a.jpg", 1)
        };
        let lot = g(vec![far, o(2, "a", "copy of a.jpg", 9)]);
        assert_eq!(extra(&lot, &none), [1].into());
        let heart = |id| if id == 1 { [0].into() } else { HashSet::new() };
        assert!(extra(&lot, &heart).is_empty());
        let across = g(vec![o(1, "a", "p.jpg", 5), o(2, "b", "p.jpg", 9)]);
        assert!(extra(&across, &none).is_empty());
        let mut alike = two.clone();
        alike.alike = true;
        assert!(extra(&alike, &none).is_empty());
        assert!(named_as_copy("a - Copy") && named_as_copy("Copy of a") && !named_as_copy("a (b)"));
        assert!(!named_as_copy("Beach (2019)"));
    }

    #[test]
    fn online_ones_are_the_same_only_by_their_sum() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, text: &str| {
            let p = d.path().join(name);
            std::fs::write(&p, text).unwrap();
            p
        };
        let sum = crate::online::sum_of(&mut "same".as_bytes()).unwrap();
        let far = |id: i64, sum: &str| One {
            id,
            account: "a".into(),
            file: d.path().join(format!("{id}.jpg")),
            video: true,
            size: 4,
            modified: 1,
            across: (0, 0),
            online: Some(sum.into()),
        };
        let here = |id, name: &str, text: &str| One {
            size: 4,
            video: true,
            ..one(id, "a", file(name, text))
        };
        let all = vec![
            here(1, "x.jpg", "same"),
            here(2, "y.jpg", "else"),
            far(3, &sum),
            far(4, ""),
            far(5, ""),
            far(6, "other"),
        ];
        let known = Mutex::default();
        let go = |fine: &HashSet<Sum>| {
            find(all.clone(), fine, &known, &AtomicBool::new(false), &|_| ()).unwrap()
        };
        let found = go(&HashSet::new());
        assert_eq!(found.len(), 1);
        let ids: Vec<i64> = found[0].items.iter().map(|o| o.id).collect();
        assert_eq!(ids, [1, 3]);
        assert!(!found[0].alike);
        assert!(
            go(&[found[0].key].into()).is_empty(),
            "you said it's no copy"
        );
        // the one online may go, as long as both are what they were
        let mut one = found[0].clone();
        one.items[0].modified = std::fs::metadata(&one.items[0].file)
            .and_then(|m| m.modified())
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let there = [one.items[1].file.clone()].into();
        let may = |g: &Group, ticked: i64, far: bool| {
            may_go(std::slice::from_ref(g), &[ticked].into(), &|_, _| far)
        };
        assert_eq!(may(&one, 3, true), there);
        assert!(may(&one, 3, false).is_empty());
        assert_eq!(may(&one, 1, true), [one.items[0].file.clone()].into());
        assert!(
            may(&one, 1, false).is_empty(),
            "the one that stays isn't there"
        );
    }
}
