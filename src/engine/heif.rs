// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HEIC, HEIF and AVIF through the system's libheif (on Windows, the one that came with Photos), looked for
//! when one is first opened: Photos starts without it, and any version there will do. (What's used is in all
//! of them since 1.0.)

use std::ffi::{CStr, c_char, c_int, c_void};
use std::path::Path;
use std::sync::Mutex;

use image::RgbaImage;

const RGB: c_int = 1;
const RGBA: c_int = 11;
/// 16 bits each, the small end first.
const DEEP: c_int = 14;
const TOGETHER: c_int = 10;
/// More pixels than this aren't opened: each takes 8 bytes and more, and a tiny file can say it has any number of them. (The
/// biggest phone photos have 200 million.)
const MOST: u64 = 250_000_000;

#[repr(C)]
#[derive(Clone, Copy)]
struct Said {
    code: c_int,
    more: c_int,
    text: *const c_char,
}

type Any = *mut c_void;

struct Lib {
    new: unsafe extern "C" fn() -> Any,
    free: unsafe extern "C" fn(Any),
    #[cfg(not(windows))]
    read: unsafe extern "C" fn(Any, *const c_char, *const c_void) -> Said,
    /// (On Windows it would have its own idea of what a path is: letters of other languages, and long ones.)
    #[cfg(windows)]
    read: unsafe extern "C" fn(Any, *const c_void, usize, *const c_void) -> Said,
    first: unsafe extern "C" fn(Any, *mut Any) -> Said,
    free_handle: unsafe extern "C" fn(Any),
    wide: unsafe extern "C" fn(Any) -> c_int,
    high: unsafe extern "C" fn(Any) -> c_int,
    decode: unsafe extern "C" fn(Any, *mut Any, c_int, c_int, *const c_void) -> Said,
    free_image: unsafe extern "C" fn(Any),
    width: unsafe extern "C" fn(Any, c_int) -> c_int,
    height: unsafe extern "C" fn(Any, c_int) -> c_int,
    plane: unsafe extern "C" fn(Any, c_int, *mut c_int) -> *const u8,
    colours_size: unsafe extern "C" fn(Any) -> usize,
    colours: unsafe extern "C" fn(Any, *mut c_void) -> Said,
    more: Option<More>,
    _lib: libloading::Library,
}

/// What HDR photos need besides; an old libheif may lack one of them.
struct More {
    extras: unsafe extern "C" fn(Any, c_int, *mut u32, c_int) -> c_int,
    extra: unsafe extern "C" fn(Any, u32, *mut Any) -> Said,
    kind: unsafe extern "C" fn(Any, *mut *const c_char) -> Said,
    free_kind: unsafe extern "C" fn(Any, *mut *const c_char),
    meant: unsafe extern "C" fn(Any, *mut *mut Meant) -> Said,
    free_meant: unsafe extern "C" fn(*mut Meant),
    bits: unsafe extern "C" fn(Any, c_int) -> c_int,
}

/// How its numbers are meant (the start of what the library gives).
#[repr(C)]
struct Meant {
    version: u8,
    primaries: c_int,
    transfer: c_int,
}

fn lib() -> Option<&'static Lib> {
    static LIB: Mutex<Option<&'static Lib>> = Mutex::new(None);
    let mut l = LIB.lock().unwrap_or_else(|e| e.into_inner());
    // (not there: looked for again next time, it may have been installed since)
    if l.is_none() {
        *l = find().map(|l| &*Box::leak(Box::new(l)));
    }
    *l
}

fn find() -> Option<Lib> {
    {
        // SAFETY: the names and types are those of libheif's own header, and the library stays open
        unsafe {
            let l = super::lib_file::open(&["libheif.so.1".into()], "libheif.dll")?;
            macro_rules! get {
                ($n:literal) => {
                    *l.get($n.to_bytes_with_nul()).ok()?
                };
            }
            // (newer ones find their decoders with this; older ones have them built in)
            if let Ok(init) = l.get::<unsafe extern "C" fn(*const c_void) -> Said>(b"heif_init\0") {
                init(std::ptr::null());
            }
            Some(Lib {
                new: get!(c"heif_context_alloc"),
                free: get!(c"heif_context_free"),
                #[cfg(not(windows))]
                read: get!(c"heif_context_read_from_file"),
                #[cfg(windows)]
                read: get!(c"heif_context_read_from_memory_without_copy"),
                first: get!(c"heif_context_get_primary_image_handle"),
                free_handle: get!(c"heif_image_handle_release"),
                wide: get!(c"heif_image_handle_get_width"),
                high: get!(c"heif_image_handle_get_height"),
                decode: get!(c"heif_decode_image"),
                free_image: get!(c"heif_image_release"),
                width: get!(c"heif_image_get_width"),
                height: get!(c"heif_image_get_height"),
                plane: get!(c"heif_image_get_plane_readonly"),
                colours_size: get!(c"heif_image_handle_get_raw_color_profile_size"),
                colours: get!(c"heif_image_handle_get_raw_color_profile"),
                more: (|| {
                    Some(More {
                        extras: get!(c"heif_image_handle_get_list_of_auxiliary_image_IDs"),
                        extra: get!(c"heif_image_handle_get_auxiliary_image_handle"),
                        kind: get!(c"heif_image_handle_get_auxiliary_type"),
                        free_kind: get!(c"heif_image_handle_release_auxiliary_type"),
                        meant: get!(c"heif_image_handle_get_nclx_color_profile"),
                        free_meant: get!(c"heif_nclx_color_profile_free"),
                        bits: get!(c"heif_image_get_bits_per_pixel_range"),
                    })
                })(),
                _lib: l,
            })
        }
    }
}

pub fn there() -> bool {
    lib().is_some()
}

/// Something of the library's, given back when it's done with.
struct Held(Any, unsafe extern "C" fn(Any));

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: it came from the library and is given back once
        unsafe { (self.1)(self.0) }
    }
}

fn went(what: &str, s: Said) -> Option<()> {
    if s.code == 0 {
        return Some(());
    }
    if !s.text.is_null() {
        // SAFETY: a text of the library's own, there as long as it is
        let text = unsafe { CStr::from_ptr(s.text) }.to_string_lossy();
        crate::note!("libheif couldn't {what}: {text}");
        super::hevc::note(super::hevc::of(&text));
    }
    None
}

/// An opened file and its photo. (In this order: the photo is given back first, then what the library reads it
/// from, and the note of it goes last.)
struct Opened {
    handle: Held,
    _ctx: Held,
    #[cfg(windows)]
    _file: Vec<u8>,
    _trying: super::tried::Trying<'static>,
}

fn open(l: &Lib, path: &Path) -> Option<Opened> {
    #[cfg(not(windows))]
    let name = super::c_path(path)?;
    let trying = super::tried::notes().begin(path)?;
    #[cfg(windows)]
    let file = std::fs::read(path).ok()?;
    // SAFETY: every pointer is the library's own and is checked before it's used; `file` stays where it is, and
    // as it is, until the library is done with it
    unsafe {
        let ctx = Held((l.new)(), l.free);
        if ctx.0.is_null() {
            return None;
        }
        #[cfg(not(windows))]
        let read = (l.read)(ctx.0, name.as_ptr(), std::ptr::null());
        #[cfg(windows)]
        let read = (l.read)(ctx.0, file.as_ptr().cast(), file.len(), std::ptr::null());
        went("open a photo", read)?;
        let mut handle = std::ptr::null_mut();
        went("find the photo", (l.first)(ctx.0, &mut handle))?;
        Some(Opened {
            handle: Held(handle, l.free_handle),
            _ctx: ctx,
            #[cfg(windows)]
            _file: file,
            _trying: trying,
        })
    }
}

/// How big the file says it is.
fn size_of(l: &Lib, handle: &Held) -> Option<(u32, u32)> {
    // SAFETY: as in `open`
    let (w, h) = unsafe { ((l.wide)(handle.0), (l.high)(handle.0)) };
    Some((u32::try_from(w).ok()?, u32::try_from(h).ok()?))
}

/// The same without decoding anything.
pub fn size(path: &Path) -> Option<(u32, u32)> {
    let l = lib()?;
    size_of(l, &open(l, path)?.handle)
}

/// Its pixels, one after the other, and the decoded picture they came from.
fn pixels(l: &Lib, handle: &Held, kind: c_int, each: usize) -> Option<(u32, u32, Vec<u8>, Held)> {
    let (w, h) = size_of(l, handle)?;
    if u64::from(w) * u64::from(h) > MOST {
        crate::note!("A photo is too big to open: {w} x {h}");
        return None;
    }
    // SAFETY: as in `open`; the picture is copied, row by row as long as it says each is, before
    // it's given back
    unsafe {
        let mut img = std::ptr::null_mut();
        let done = (l.decode)(handle.0, &mut img, RGB, kind, std::ptr::null());
        went("read a photo", done)?;
        let img = Held(img, l.free_image);
        let (w, h) = ((l.width)(img.0, TOGETHER), (l.height)(img.0, TOGETHER));
        let mut stride = 0;
        let data = (l.plane)(img.0, TOGETHER, &mut stride);
        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        let (row, stride) = (w as usize * each, usize::try_from(stride).ok()?);
        if data.is_null() || row == 0 || h == 0 || stride < row {
            return None;
        }
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            out.extend_from_slice(std::slice::from_raw_parts(data.add(y * stride), row));
        }
        Some((w, h, out, img))
    }
}

fn profile(l: &Lib, handle: &Held) -> Option<Vec<u8>> {
    // SAFETY: as long as the library says it is
    unsafe {
        let mut colours = vec![0u8; (l.colours_size)(handle.0)];
        (!colours.is_empty()
            && (l.colours)(handle.0, colours.as_mut_ptr().cast::<c_void>()).code == 0)
            .then_some(colours)
    }
}

/// Its colours and its brightness, as the video standards number them. None: it doesn't say.
fn meant(l: &Lib, handle: &Held) -> Option<(c_int, c_int)> {
    let m = l.more.as_ref()?;
    // SAFETY: as in `open`; what's asked is copied before it's given back
    unsafe {
        let mut meant = std::ptr::null_mut();
        // (most have none, which isn't worth a word)
        if (m.meant)(handle.0, &mut meant).code != 0 || meant.is_null() {
            return None;
        }
        let it = ((*meant).primaries, (*meant).transfer);
        (m.free_meant)(meant);
        Some(it)
    }
}

/// The picture, the right way up (libheif turns it), and its colour profile.
pub fn decode(path: &Path) -> Option<(RgbaImage, Option<Vec<u8>>)> {
    let l = lib()?;
    let o = open(l, path)?;
    let (w, h, out, _img) = pixels(l, &o.handle, RGBA, 4)?;
    let colours = profile(l, &o.handle).or_else(|| {
        // (12: P3, given as a number only; 16 and 18: HDR, which is another matter)
        let (primaries, transfer) = meant(l, &o.handle)?;
        (primaries == 12 && !matches!(transfer, 16 | 18))
            .then(super::colours::p3)
            .flatten()
    });
    Some((RgbaImage::from_raw(w, h, out)?, colours))
}

/// The same with Apple's picture of how much brighter each part goes, turned alike.
pub fn with_gain_map(path: &Path) -> Option<(RgbaImage, RgbaImage, Option<Vec<u8>>)> {
    let l = lib()?;
    let m = l.more.as_ref()?;
    let o = open(l, path)?;
    let mut ids = [0u32; 16];
    // SAFETY: as many as there's room for are written, and it says how many
    let n = unsafe { (m.extras)(o.handle.0, 0, ids.as_mut_ptr(), ids.len() as c_int) };
    let map = ids.iter().take(usize::try_from(n).ok()?).find_map(|id| {
        let mut extra = std::ptr::null_mut();
        // SAFETY: as in `open`; its name is a text of the library's, given back after
        unsafe {
            went(
                "find a photo's light",
                (m.extra)(o.handle.0, *id, &mut extra),
            )?;
            let extra = Held(extra, l.free_handle);
            let mut kind = std::ptr::null();
            went("ask what it is", (m.kind)(extra.0, &mut kind))?;
            if kind.is_null() {
                return None;
            }
            let it = CStr::from_ptr(kind).to_bytes().ends_with(b":hdrgainmap");
            (m.free_kind)(extra.0, &mut kind);
            it.then_some(extra)
        }
    })?;
    let (mw, mh, map, _m) = pixels(l, &map, RGBA, 4)?;
    let (w, h, out, _img) = pixels(l, &o.handle, RGBA, 4)?;
    Some((
        RgbaImage::from_raw(w, h, out)?,
        RgbaImage::from_raw(mw, mh, map)?,
        profile(l, &o.handle),
    ))
}

/// A photo with more than 8 bits a colour: red, green, blue, and how they're meant.
pub struct Deep {
    pub w: u32,
    pub h: u32,
    pub pixels: Vec<u16>,
    pub bits: u32,
    /// As the video standards number them (9: BT.2020, 12: P3).
    pub primaries: i32,
    /// 16: PQ, 18: HLG.
    pub transfer: i32,
}

pub fn deep(path: &Path) -> Option<Deep> {
    let l = lib()?;
    let m = l.more.as_ref()?;
    let o = open(l, path)?;
    let (primaries, transfer) = meant(l, &o.handle)?;
    if !matches!(transfer, 16 | 18) {
        return None;
    }
    let (w, h, out, img) = pixels(l, &o.handle, DEEP, 6)?;
    // SAFETY: the picture is still held
    let bits = u32::try_from(unsafe { (m.bits)(img.0, TOGETHER) }).ok()?;
    (9..=16).contains(&bits).then(|| Deep {
        w,
        h,
        pixels: out
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| u16::from_le_bytes(*b))
            .collect(),
        bits,
        primaries,
        transfer,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_that_says_it_is_huge_is_not_opened() {
        if lib().is_none() {
            return;
        }
        let mut file = include_bytes!("samples/t.avif").to_vec();
        let at = file.windows(4).position(|w| w == b"ispe").unwrap() + 8;
        file[at..at + 4].copy_from_slice(&20_000u32.to_be_bytes());
        file[at + 4..at + 8].copy_from_slice(&20_000u32.to_be_bytes());
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("huge.avif");
        std::fs::write(&f, file).unwrap();
        assert_eq!(size(&f), Some((20_000, 20_000)));
        assert!(decode(&f).is_none());
        std::fs::write(&f, include_bytes!("samples/t.avif")).unwrap();
        assert_eq!(size(&f).map(|s| s.0), Some(64));
    }
}
