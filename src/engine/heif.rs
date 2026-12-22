// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! HEIC, HEIF and AVIF through the system's libheif, looked for when one is first opened: Photos
//! starts without it, and any version there will do. (What's used is in all of them since 1.0.)

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;

use image::RgbaImage;

const RGB: c_int = 1;
const RGBA: c_int = 11;
const TOGETHER: c_int = 10;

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
    read: unsafe extern "C" fn(Any, *const c_char, *const c_void) -> Said,
    first: unsafe extern "C" fn(Any, *mut Any) -> Said,
    free_handle: unsafe extern "C" fn(Any),
    decode: unsafe extern "C" fn(Any, *mut Any, c_int, c_int, *const c_void) -> Said,
    free_image: unsafe extern "C" fn(Any),
    width: unsafe extern "C" fn(Any, c_int) -> c_int,
    height: unsafe extern "C" fn(Any, c_int) -> c_int,
    plane: unsafe extern "C" fn(Any, c_int, *mut c_int) -> *const u8,
    colours_size: unsafe extern "C" fn(Any) -> usize,
    colours: unsafe extern "C" fn(Any, *mut c_void) -> Said,
    _lib: libloading::Library,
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
            let l = libloading::Library::new("libheif.so.1").ok()?;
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
                read: get!(c"heif_context_read_from_file"),
                first: get!(c"heif_context_get_primary_image_handle"),
                free_handle: get!(c"heif_image_handle_release"),
                decode: get!(c"heif_decode_image"),
                free_image: get!(c"heif_image_release"),
                width: get!(c"heif_image_get_width"),
                height: get!(c"heif_image_get_height"),
                plane: get!(c"heif_image_get_plane_readonly"),
                colours_size: get!(c"heif_image_handle_get_raw_color_profile_size"),
                colours: get!(c"heif_image_handle_get_raw_color_profile"),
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
        eprintln!("libheif couldn't {what}: {text}");
    }
    None
}

/// The picture, the right way up (libheif turns it), and its colour profile.
pub fn decode(path: &Path) -> Option<(RgbaImage, Option<Vec<u8>>)> {
    let l = lib()?;
    let name = CString::new(path.as_os_str().as_bytes()).ok()?;
    let nothing = std::ptr::null();
    // SAFETY: every pointer is the library's own and is checked before it's used; the picture is
    // copied, row by row as long as it says each is, before it's given back
    unsafe {
        let ctx = Held((l.new)(), l.free);
        if ctx.0.is_null() {
            return None;
        }
        went("open a photo", (l.read)(ctx.0, name.as_ptr(), nothing))?;
        let mut handle = std::ptr::null_mut();
        went("find the photo", (l.first)(ctx.0, &mut handle))?;
        let handle = Held(handle, l.free_handle);
        let mut img = std::ptr::null_mut();
        let done = (l.decode)(handle.0, &mut img, RGB, RGBA, nothing);
        went("read a photo", done)?;
        let img = Held(img, l.free_image);
        let (w, h) = ((l.width)(img.0, TOGETHER), (l.height)(img.0, TOGETHER));
        let mut stride = 0;
        let data = (l.plane)(img.0, TOGETHER, &mut stride);
        let (w, h) = (u32::try_from(w).ok()?, u32::try_from(h).ok()?);
        let (row, stride) = (w as usize * 4, usize::try_from(stride).ok()?);
        if data.is_null() || row == 0 || h == 0 || stride < row {
            return None;
        }
        let mut out = Vec::with_capacity(row * h as usize);
        for y in 0..h as usize {
            out.extend_from_slice(std::slice::from_raw_parts(data.add(y * stride), row));
        }
        let mut colours = vec![0u8; (l.colours_size)(handle.0)];
        let has = !colours.is_empty()
            && (l.colours)(handle.0, colours.as_mut_ptr().cast::<c_void>()).code == 0;
        Some((RgbaImage::from_raw(w, h, out)?, has.then_some(colours)))
    }
}
