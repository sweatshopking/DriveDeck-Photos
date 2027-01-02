// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the sensor saw, read through LibRaw: straight light in the camera's own three colours, 16 bits each,
//! with nothing cut off or made nicer. Small for the window (quick: no colours are guessed between the
//! sensor's dots, they're put together), or all of it for saving.
//!
//! LibRaw differs from system to system (0.19 to 0.22), and where its settings lie in its memory differs
//! too. So only its functions are used, and two things at the very start of its data that never moved.

use std::ffi::{c_char, c_int, c_uint, c_ushort, c_void};
use std::marker::PhantomData;
use std::sync::OnceLock;

use super::rows;
use crate::engine::raw;

/// Straight light, row by row: the camera's colours times its own white for this photo, so that what's
/// grey has three numbers alike. The right way up.
#[derive(Debug, Clone, PartialEq)]
pub struct Straight {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u16; 3]>,
    /// The most each colour can be: more light than that the sensor couldn't tell apart. The
    /// biggest is 1 (65535), or half of that once light was brought back (`highlights::bring_back`).
    pub full: [f32; 3],
}

type Any = *mut c_void;

/// The start of what LibRaw gives back: its pixels come right after.
#[repr(C)]
struct Made {
    kind: c_int,
    height: c_ushort,
    width: c_ushort,
    colors: c_ushort,
    bits: c_ushort,
    long: c_uint,
    data: [u8; 1],
}

/// The start of LibRaw's own data, the same since 0.14.
#[repr(C)]
struct Start {
    image: *const [u16; 4],
    raw_height: c_ushort,
    raw_width: c_ushort,
    height: c_ushort,
    width: c_ushort,
    top: c_ushort,
    left: c_ushort,
    iheight: c_ushort,
    iwidth: c_ushort,
    raw_pitch: c_uint,
    pixel_aspect: f64,
    flip: c_int,
}

macro_rules! calls {
    ($($name:ident: $c:literal, $t:ty;)*) => {
        struct Calls { $($name: $t,)* threshold: Option<unsafe extern "C" fn(Any, f32)> }

        /// Looked up once. None: there's no LibRaw, or one that lacks something.
        fn calls() -> Option<&'static Calls> {
            static CALLS: OnceLock<Calls> = OnceLock::new();
            if let Some(c) = CALLS.get() {
                return Some(c);
            }
            let l = raw::library()?;
            // SAFETY: the names and types are those of LibRaw's own C header (the same since 0.19)
            let c = unsafe {
                Calls {
                    $($name: *l.get::<$t>($c.to_bytes_with_nul()).ok()?,)*
                    // (only since 0.21)
                    threshold: l.get(c"libraw_set_adjust_maximum_thr".to_bytes_with_nul()).ok().map(|f| *f),
                }
            };
            Some(CALLS.get_or_init(|| c))
        }
    };
}

calls! {
    init: c"libraw_init", unsafe extern "C" fn(c_uint) -> Any;
    close: c"libraw_close", unsafe extern "C" fn(Any);
    open: c"libraw_open_buffer", unsafe extern "C" fn(Any, *const c_char, usize) -> c_int;
    unpack: c"libraw_unpack", unsafe extern "C" fn(Any) -> c_int;
    spread: c"libraw_raw2image", unsafe extern "C" fn(Any) -> c_int;
    subtract: c"libraw_subtract_black", unsafe extern "C" fn(Any);
    forget: c"libraw_free_image", unsafe extern "C" fn(Any);
    colour: c"libraw_COLOR", unsafe extern "C" fn(Any, c_int, c_int) -> c_int;
    white: c"libraw_get_cam_mul", unsafe extern "C" fn(Any, c_int) -> f32;
    daylight: c"libraw_get_pre_mul", unsafe extern "C" fn(Any, c_int) -> f32;
    matrix: c"libraw_get_rgb_cam", unsafe extern "C" fn(Any, c_int, c_int) -> f32;
    most: c"libraw_get_color_maximum", unsafe extern "C" fn(Any) -> c_int;
    set_white: c"libraw_set_user_mul", unsafe extern "C" fn(Any, c_int, f32);
    set_colours: c"libraw_set_output_color", unsafe extern "C" fn(Any, c_int);
    set_bits: c"libraw_set_output_bps", unsafe extern "C" fn(Any, c_int);
    set_gamma: c"libraw_set_gamma", unsafe extern "C" fn(Any, c_int, f32);
    set_as_it_is: c"libraw_set_no_auto_bright", unsafe extern "C" fn(Any, c_int);
    set_highlights: c"libraw_set_highlight", unsafe extern "C" fn(Any, c_int);
    set_way: c"libraw_set_demosaic", unsafe extern "C" fn(Any, c_int);
    process: c"libraw_dcraw_process", unsafe extern "C" fn(Any) -> c_int;
    make: c"libraw_dcraw_make_mem_image", unsafe extern "C" fn(Any, *mut c_int) -> *mut Made;
    clear: c"libraw_dcraw_clear_mem", unsafe extern "C" fn(*mut Made);
}

/// How the sensor's dots are coloured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dots {
    /// Two by two: nearly every camera.
    Bayer,
    /// Six by six: Fujifilm's X-Trans.
    Six,
    /// Every dot has all colours already.
    None,
    /// Something else: only LibRaw itself knows what to do with it.
    Other,
}

/// An opened RAW photo.
pub struct Sensor<'a> {
    raw: Any,
    calls: &'static Calls,
    /// The camera's white for this photo, and for daylight: what each colour is multiplied by.
    pub white: [f32; 3],
    pub daylight: [f32; 3],
    /// From the camera's colours, made white, to sRGB's.
    pub matrix: [[f32; 3]; 3],
    /// What of the most there can be each colour really gets to, once that's been looked at.
    real: [f32; 3],
    /// (LibRaw reads on in the file)
    file: PhantomData<&'a [u8]>,
}

impl Drop for Sensor<'_> {
    fn drop(&mut self) {
        // SAFETY: made by `init`, and given back once
        unsafe { (self.calls.close)(self.raw) }
    }
}

pub fn there() -> bool {
    calls().is_some()
}

/// A sensor that lies at an angle: turned by LibRaw only at the end, so its dots aren't where a size says.
fn angled(s: &Start, dots: Dots) -> bool {
    (s.iwidth, s.iheight) != (s.width, s.height)
        || s.iwidth > s.raw_width && dots != Dots::None
        || s.iheight > s.raw_height && dots != Dots::None
}

impl<'a> Sensor<'a> {
    pub fn open(file: &'a [u8]) -> Option<Self> {
        let calls = calls()?;
        // SAFETY: `file` outlives it; it's closed when it's dropped, whatever happens
        unsafe {
            let raw = (calls.init)(0);
            if raw.is_null() {
                return None;
            }
            let mut s = Sensor {
                raw,
                calls,
                white: [1.0; 3],
                daylight: [1.0; 3],
                matrix: [[0.0; 3]; 3],
                real: [1.0; 3],
                file: PhantomData,
            };
            if (calls.open)(raw, file.as_ptr().cast(), file.len()) != 0 || (calls.unpack)(raw) != 0
            {
                return None;
            }
            // (four different colours: cameras of about 2000. The way from there isn't this one)
            let fourth = (0..3).any(|i| (calls.matrix)(raw, i, 3) != 0.0);
            s.matrix = std::array::from_fn(|i| {
                std::array::from_fn(|j| (calls.matrix)(raw, i as c_int, j as c_int))
            });
            if fourth || !s.matrix.iter().flatten().all(|v| v.is_finite()) {
                return None;
            }
            let three = |f: unsafe extern "C" fn(Any, c_int) -> f32| -> Option<[f32; 3]> {
                let w: [f32; 3] = std::array::from_fn(|i| f(raw, i as c_int));
                let fine = w.iter().all(|v| v.is_finite() && *v > 0.0);
                // (a hundred times one another: not a white, whatever it is)
                let most = w.iter().fold(0.0f32, |a, b| a.max(*b));
                (fine && w.iter().all(|v| most / v < 100.0)).then(|| w.map(|v| v / w[1]))
            };
            s.daylight = three(calls.daylight).unwrap_or([1.0; 3]);
            s.white = three(calls.white).unwrap_or(s.daylight);
            Some(s)
        }
    }

    fn start(&self) -> &Start {
        // SAFETY: see `Start`
        unsafe { &*self.raw.cast::<Start>() }
    }

    fn colour(&self, row: usize, col: usize) -> usize {
        // SAFETY: it only calculates
        unsafe { (self.calls.colour)(self.raw, row as c_int, col as c_int) as usize }
    }

    fn dots(&self) -> Dots {
        let c: [usize; 36] = std::array::from_fn(|i| self.colour(i / 6, i % 6));
        if c[0] > 3 {
            return Dots::None;
        }
        if c.iter().any(|c| *c > 3) {
            return Dots::Other;
        }
        let at = |r: usize, k: usize| match c[r * 6 + k] {
            3 => 1,
            c => c,
        };
        let two = (0..36).all(|i| at(i / 6, i % 6) == at(i / 6 % 2, i % 6 % 2));
        let all = |n: usize| {
            let found = |c| (0..n * n).any(|i| at(i / n, i % n) == c);
            (0..3).all(found)
        };
        // (a greens' diagonal: else LibRaw has a way of its own)
        let green = at(0, 0) == 1 && at(1, 1) == 1 || at(0, 1) == 1 && at(1, 0) == 1;
        if two && all(2) && green {
            Dots::Bayer
        } else if !two && all(3) {
            Dots::Six
        } else {
            Dots::Other
        }
    }

    /// The whites and the full of a photo whose numbers were multiplied by `self.white`.
    fn full(&self) -> [f32; 3] {
        let most = self.white.iter().fold(0.0f32, |a, b| a.max(*b));
        std::array::from_fn(|c| self.white[c] / most * self.real[c])
    }

    /// What the numbers have to be multiplied by, when `most` is the most there can be.
    fn by(&self, most: f32) -> [f32; 3] {
        let top = self.white.iter().fold(0.0f32, |a, b| a.max(*b));
        self.white.map(|v| v / top * 65535.0 / most)
    }

    fn pattern(&self) -> Vec<u8> {
        (0..36).map(|i| self.colour(i / 6, i % 6) as u8).collect()
    }

    /// Made small, with no side longer than `side` (but never bigger than it is), and how big the
    /// photo is at its full size.
    pub fn small(&mut self, side: usize) -> Option<(Straight, (usize, usize))> {
        let dots = self.dots();
        // SAFETY: the functions are called in the order LibRaw wants them; what it has made is only
        // looked at until it's told to forget it
        unsafe {
            let c = self.calls;
            let plain = (self.start().pixel_aspect - 1.0).abs() < 0.001;
            if dots == Dots::Other || !plain {
                let all = self.all()?;
                let size = (all.w, all.h);
                return Some((all.smaller(side), size));
            }
            if (c.spread)(self.raw) != 0 {
                return None;
            }
            (c.subtract)(self.raw);
            // (a copy of it: what's in it is looked at while this is changed)
            let s = self.start();
            let (image, flip) = (s.image, s.flip);
            let (w, h) = (usize::from(s.iwidth), usize::from(s.iheight));
            let angled = angled(s, dots);
            let most = (c.most)(self.raw) as f32;
            if image.is_null() || w < 8 || h < 8 || angled || most < 1.0 {
                (c.forget)(self.raw);
                let all = self.all()?;
                let size = (all.w, all.h);
                return Some((all.smaller(side), size));
            }
            let px = std::slice::from_raw_parts(image, w * h);
            if dots == Dots::None {
                self.white = baked(px, most, self.white);
            }
            if dots != Dots::None {
                self.real = gets_to(px, w, &self.pattern(), most);
            }
            let (full, by) = (self.full(), self.by(most));
            let out = if dots == Dots::None {
                let one = grey(px);
                let px = rows::made(w, h, |y, row: &mut [[u16; 3]]| {
                    for (to, p) in row.iter_mut().zip(&px[y * w..]) {
                        *to = [0, 1, 2].map(|c| {
                            (f32::from(p[if one { 0 } else { c }]) * by[c] + 0.5).min(65535.0)
                                as u16
                        });
                    }
                });
                Straight { w, h, px, full }.turned(flip).smaller(side)
            } else {
                let pattern = self.pattern();
                let least = if dots == Dots::Bayer { 2.0 } else { 3.0 };
                let px = gathered(px, (w, h), &pattern, by, side, least, flip);
                Straight {
                    w: px.0,
                    h: px.1,
                    px: px.2,
                    full,
                }
            };
            let size = if flip & 4 != 0 { (h, w) } else { (w, h) };
            (c.forget)(self.raw);
            Some((out, size))
        }
    }

    /// Every pixel of it.
    pub fn all(&mut self) -> Option<Straight> {
        let dots = self.dots();
        // SAFETY: as above; what's made is given back below, whatever is in it
        unsafe {
            let c = self.calls;
            if dots == Dots::None {
                // (is its white in it already?)
                if (c.spread)(self.raw) != 0 {
                    return None;
                }
                (c.subtract)(self.raw);
                let s = self.start();
                let (w, h) = (usize::from(s.iwidth), usize::from(s.iheight));
                if !s.image.is_null() && w * h > 0 && !angled(s, dots) {
                    let px = std::slice::from_raw_parts(s.image, w * h);
                    self.white = baked(px, (c.most)(self.raw) as f32, self.white);
                }
                (c.forget)(self.raw);
            }
            let w = self.white;
            for (i, v) in [w[0], w[1], w[2], w[1]].into_iter().enumerate() {
                (c.set_white)(self.raw, i as c_int, v);
            }
            (c.set_colours)(self.raw, 0);
            (c.set_bits)(self.raw, 16);
            (c.set_gamma)(self.raw, 0, 1.0);
            (c.set_gamma)(self.raw, 1, 1.0);
            (c.set_as_it_is)(self.raw, 1);
            // (nothing cut off where one colour is full)
            (c.set_highlights)(self.raw, 1);
            // (3: what LibRaw takes by itself. With X-Trans that's three rounds, 2 is one, in half the time)
            (c.set_way)(self.raw, if dots == Dots::Six { 2 } else { 3 });
            if let Some(f) = c.threshold {
                f(self.raw, 0.0);
            }
            // (older ones take the brightest dot there is for the most there can be: put right below)
            (c.spread)(self.raw);
            (c.subtract)(self.raw);
            let most = (c.most)(self.raw) as f32;
            let s = self.start();
            let (w, h) = (usize::from(s.iwidth), usize::from(s.iheight));
            if !s.image.is_null()
                && matches!(dots, Dots::Bayer | Dots::Six)
                && most > 1.0
                && !angled(s, dots)
            {
                let px = std::slice::from_raw_parts(s.image, w * h);
                self.real = gets_to(px, w, &self.pattern(), most);
            }
            (c.forget)(self.raw);
            if (c.process)(self.raw) != 0 {
                return None;
            }
            let taken = (c.most)(self.raw) as f32;
            let right = if most > 0.0 && taken > 0.0 && dots != Dots::None {
                (taken / most).clamp(0.5, 1.0)
            } else {
                1.0
            };
            let mut wrong = 0;
            let made = (c.make)(self.raw, &mut wrong);
            if made.is_null() {
                return None;
            }
            let m = &*made;
            let (w, h) = (usize::from(m.width), usize::from(m.height));
            let n = usize::from(m.colors);
            // (2: plain pixels)
            let fine = m.kind == 2 && m.bits == 16 && (n == 1 || n == 3) && w > 0 && h > 0;
            let px = (fine && m.long as usize == w * h * n * 2).then(|| {
                let from = std::ptr::addr_of!((*made).data).cast::<u8>();
                let from = std::slice::from_raw_parts(from, w * h * n * 2);
                rows::made(w, h, |y, row: &mut [[u16; 3]]| {
                    let from = &from[y * w * n * 2..];
                    for (to, p) in row.iter_mut().zip(from.chunks_exact(n * 2)) {
                        *to = std::array::from_fn(|c| {
                            let at = c.min(n - 1) * 2;
                            let v = u16::from_ne_bytes([p[at], p[at + 1]]);
                            (f32::from(v) * right + 0.5) as u16
                        });
                    }
                })
            });
            (c.clear)(made);
            (c.forget)(self.raw);
            Some(Straight {
                w,
                h,
                px: px?,
                full: self.full(),
            })
        }
    }
}

/// Many sensors are full a little before the most their file could hold: then dots pile up at some
/// number below it. What part of the most that is, for each colour.
fn gets_to(px: &[[u16; 4]], w: usize, pattern: &[u8], most: f32) -> [f32; 3] {
    const BINS: usize = 200;
    // (the upper half of what there can be, in half percents of it)
    let mut counts = [[0u32; BINS + 2]; 3];
    for (y, row) in px.chunks_exact(w).enumerate() {
        let kinds = &pattern[y % 6 * 6..][..6];
        for (x, p) in row.iter().enumerate() {
            let kind = usize::from(kinds[x % 6]);
            let v = (f32::from(p[kind]) / most - 0.5) * 2.0 * BINS as f32;
            if v >= 0.0 {
                counts[if kind == 3 { 1 } else { kind }][(v as usize).min(BINS + 1)] += 1;
            }
        }
    }
    counts.map(|n| {
        let Some(top) = n.iter().rposition(|c| *c > 20) else {
            return 1.0;
        };
        if !(4..BINS - 1).contains(&top) {
            return 1.0;
        }
        // (the last ones, against as many before: a heap is sharp, only a big one may be spread a little)
        let heap = |wide: usize, least: u32, times: u32| {
            let from = (top + 1).checked_sub(2 * wide)?;
            let (before, last) = n[from..=top].split_at(wide);
            let (before, much) = (before.iter().sum::<u32>(), last.iter().sum::<u32>());
            let first = last.iter().position(|c| *c > much / 10)?;
            // (something evenly lit is a heap as well, but thins out upwards: a full one ends at once, but for a few
            // dots. So many dots in so narrow a heap would be no noise either)
            let most = *last.iter().max()?;
            let ends = much > 15_000
                || n[from + wide..top + 2]
                    .windows(2)
                    .any(|two| two[0] * 2 >= most && two[1] * 8 <= two[0]);
            (much > least && much > before * times && ends).then_some(from + wide + first)
        };
        match heap(2, 40, 10)
            .or_else(|| heap(2, 200, 3))
            .or_else(|| heap(4, 200, 3))
        {
            Some(at) => 0.5 + (at as f32 - 0.5) / BINS as f32 / 2.0,
            None => 1.0,
        }
    })
}

/// Only one colour in it: a camera for black and white.
fn grey(px: &[[u16; 4]]) -> bool {
    px.iter().step_by(97).all(|p| p[1] == 0 && p[2] == 0)
}

/// Some cameras' small RAW files have the white in them already, and say what it was all the same.
/// Multiplied by it once more, they'd be purple: what comes nearer to grey is right.
fn baked(px: &[[u16; 4]], most: f32, white: [f32; 3]) -> [f32; 3] {
    let mut sum = [0.0f64; 3];
    for p in px.iter().step_by(31) {
        // (neither dark nor full)
        if p[..3]
            .iter()
            .all(|v| (most * 0.01..most * 0.9).contains(&f32::from(*v)))
        {
            let l = f64::from(p[0]) + f64::from(p[1]) + f64::from(p[2]);
            for c in 0..3 {
                sum[c] += f64::from(p[c]) / l;
            }
        }
    }
    if sum.contains(&0.0) {
        return white;
    }
    let off = |by: [f32; 3]| {
        let v: [f64; 3] = std::array::from_fn(|c| sum[c] * f64::from(by[c]));
        (v[0] / v[1]).ln().abs() + (v[2] / v[1]).ln().abs()
    };
    if off([1.0; 3]) < off(white) {
        [1.0; 3]
    } else {
        white
    }
}

/// Puts the sensor's dots together to a smaller picture: each pixel is what the dots of each colour
/// around it say, the nearer the more.
fn gathered(
    px: &[[u16; 4]],
    (w, h): (usize, usize),
    pattern: &[u8],
    by: [f32; 3],
    side: usize,
    least: f32,
    flip: c_int,
) -> (usize, usize, Vec<[u16; 3]>) {
    let (uw, uh) = if flip & 4 != 0 { (h, w) } else { (w, h) };
    let (ow, oh) = fitting((uw, uh), side);
    let by = [by[0], by[1], by[2], by[1]];
    // for every column (or row) of the small one: the dots that count, and how much each does
    let along = |out: usize, of: usize, back: bool| -> Vec<(usize, Vec<f32>)> {
        let step = of as f32 / out as f32;
        let r = step.max(least);
        (0..out)
            .map(|i| {
                let i = if back { out - 1 - i } else { i };
                let mid = (i as f32 + 0.5) * step - 0.5;
                let from = (mid - r).ceil().max(0.0) as usize;
                let to = ((mid + r).floor() as usize).min(of - 1);
                let much = (from..=to).map(|p| (1.0 - (p as f32 - mid).abs() / r).max(0.0));
                (from, much.collect())
            })
            .collect()
    };
    // (LibRaw's way to say it: 4 rows and columns change places, 2 upside down, 1 mirrored)
    let (cols, lines) = if flip & 4 != 0 {
        (along(oh, w, flip & 1 != 0), along(ow, h, flip & 2 != 0))
    } else {
        (along(ow, w, flip & 1 != 0), along(oh, h, flip & 2 != 0))
    };
    let out = rows::made(ow, oh, |y, row: &mut [[u16; 3]]| {
        for (x, to) in row.iter_mut().enumerate() {
            let (c, l) = if flip & 4 != 0 { (y, x) } else { (x, y) };
            let ((x0, xs), (y0, ys)) = (&cols[c], &lines[l]);
            let (mut sum, mut n) = ([0.0f32; 3], [0.0f32; 3]);
            for (r, wy) in (*y0..).zip(ys) {
                let from = &px[r * w + x0..][..xs.len()];
                let kinds = &pattern[r % 6 * 6..][..6];
                for ((k, p), wx) in (*x0..).zip(from).zip(xs) {
                    let kind = usize::from(kinds[k % 6]);
                    let (c, much) = (if kind == 3 { 1 } else { kind }, wx * wy);
                    sum[c] += f32::from(p[kind]) * much;
                    n[c] += much;
                }
            }
            for c in 0..3 {
                let v = if n[c] > 0.0 { sum[c] / n[c] } else { 0.0 };
                to[c] = (v * by[c] + 0.5).min(65535.0) as u16;
            }
        }
    });
    (ow, oh, out)
}

/// The size with no side longer than `side`; never bigger than it is.
pub fn fitting((w, h): (usize, usize), side: usize) -> (usize, usize) {
    let long = w.max(h);
    if long <= side {
        return (w, h);
    }
    let s = |v: usize| ((v * side + long / 2) / long).max(1);
    (s(w), s(h))
}

impl Straight {
    /// As LibRaw says it lies: 4 rows and columns change places, 2 upside down, 1 mirrored.
    fn turned(self, flip: c_int) -> Self {
        if flip & 7 == 0 {
            return self;
        }
        let (w, h) = (self.w, self.h);
        let (ow, oh) = if flip & 4 != 0 { (h, w) } else { (w, h) };
        let px = rows::made(ow, oh, |y, row: &mut [[u16; 3]]| {
            for (x, to) in row.iter_mut().enumerate() {
                let (mut r, mut c) = if flip & 4 != 0 { (x, y) } else { (y, x) };
                if flip & 2 != 0 {
                    r = h - 1 - r;
                }
                if flip & 1 != 0 {
                    c = w - 1 - c;
                }
                *to = self.px[r * w + c];
            }
        });
        Straight {
            w: ow,
            h: oh,
            px,
            full: self.full,
        }
    }

    /// With no side longer than `side`: every pixel counts.
    pub fn smaller(self, side: usize) -> Self {
        let (ow, oh) = fitting((self.w, self.h), side);
        if (ow, oh) == (self.w, self.h) {
            return self;
        }
        let parts = |out: usize, of: usize| -> Vec<(usize, Vec<f32>)> {
            let step = of as f32 / out as f32;
            (0..out)
                .map(|i| {
                    let (a, b) = (i as f32 * step, (i + 1) as f32 * step);
                    let (from, to) = (a as usize, (b.ceil() as usize).min(of));
                    let much = (from..to).map(|p| (b.min(p as f32 + 1.0) - a.max(p as f32)) / step);
                    (from, much.collect())
                })
                .collect()
        };
        let (cols, lines) = (parts(ow, self.w), parts(oh, self.h));
        let px = rows::made(ow, oh, |y, row: &mut [[u16; 3]]| {
            let (y0, ys) = &lines[y];
            for (to, (x0, xs)) in row.iter_mut().zip(&cols) {
                let mut sum = [0.0f32; 3];
                for (r, wy) in (*y0..).zip(ys) {
                    for (p, wx) in self.px[r * self.w + x0..].iter().zip(xs) {
                        for c in 0..3 {
                            sum[c] += f32::from(p[c]) * wx * wy;
                        }
                    }
                }
                *to = sum.map(|v| (v + 0.5).min(65535.0) as u16);
            }
        });
        Straight {
            w: ow,
            h: oh,
            px,
            full: self.full,
        }
    }

    /// The middle of it, this big.
    pub fn middle(self, (w, h): (usize, usize)) -> Self {
        let (w, h) = (w.clamp(1, self.w), h.clamp(1, self.h));
        if (w, h) == (self.w, self.h) {
            return self;
        }
        let (x0, y0) = ((self.w - w) / 2, (self.h - h) / 2);
        let px = rows::made(w, h, |y, row: &mut [[u16; 3]]| {
            let from = (y + y0) * self.w + x0;
            row.copy_from_slice(&self.px[from..from + w]);
        });
        Straight {
            w,
            h,
            px,
            full: self.full,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn four(w: usize, h: usize) -> Straight {
        let px = (0..w * h).map(|i| [i as u16; 3]).collect();
        Straight {
            w,
            h,
            px,
            full: [1.0; 3],
        }
    }

    /// As LibRaw's `flip_index` has it: what's made small lies the same way as what's turned whole.
    #[test]
    fn small_and_whole_lie_the_same_way() {
        let (w, h) = (40, 24);
        // (a plain colour each: dark at the left and the top, by different steps)
        let light = |x: usize, y: usize| (x * 900 + y * 200) as u16;
        let pattern: Vec<u8> = (0..36)
            .map(|i| [0, 1, 3, 2][i / 6 % 2 * 2 + i % 2])
            .collect();
        let mut px = vec![[0u16; 4]; w * h];
        for (i, p) in px.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            p[usize::from(pattern[y % 6 * 6 + x % 6])] = light(x, y);
        }
        let plain = (0..w * h).map(|i| [light(i % w, i / w); 3]).collect();
        for flip in 0..8 {
            let whole = Straight {
                w,
                h,
                px: Vec::clone(&plain),
                full: [1.0; 3],
            }
            .turned(flip)
            .smaller(10);
            let (sw, sh, small) = gathered(&px, (w, h), &pattern, [1.0; 3], 10, 2.0, flip);
            assert_eq!((sw, sh), (whole.w, whole.h), "{flip}");
            for (y, (a, b)) in small.chunks(sw).zip(whole.px.chunks(sw)).enumerate() {
                for (x, (a, b)) in a.iter().zip(b).enumerate() {
                    // (at the edges the dots of one side are missing)
                    if x == 0 || y == 0 || x == sw - 1 || y == sh - 1 {
                        continue;
                    }
                    for c in 0..3 {
                        assert!(a[c].abs_diff(b[c]) < 500, "{flip} {x} {y}: {a:?} {b:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_middle_and_the_size_that_fits() {
        assert_eq!(fitting((6000, 4000), 1920), (1920, 1280));
        assert_eq!(fitting((30, 20), 1920), (30, 20));
        let m = four(6, 4).middle((2, 2));
        assert_eq!(m.px, [[8; 3], [9; 3], [14; 3], [15; 3]]);
        assert!(there() || Sensor::open(b"not one").is_none());
        assert!(Sensor::open(b"not one").is_none());
    }

    #[test]
    fn a_sensor_that_is_full_early_is_noticed() {
        let pattern = [1u8; 36];
        // (rising evenly, and then a heap of dots at nine tenths)
        let dots = |heap: usize| -> Vec<[u16; 4]> {
            let even = (0..20_000).map(|i| (i * 9000 / 20_000) as u16);
            even.chain(std::iter::repeat_n(9000, heap))
                .map(|v| [0, v, 0, 0])
                .collect()
        };
        let got = gets_to(&dots(5000), 100, &pattern, 10_000.0)[1];
        assert!((got - 0.9).abs() < 0.01, "{got}");
        assert_eq!(gets_to(&dots(0), 100, &pattern, 10_000.0)[1], 1.0);
        // (a small lamp's, and one that isn't the same everywhere)
        let few = |heap: &dyn Fn(usize) -> u16, n: usize| -> f32 {
            let even = (0..1000).map(|i| (i * 8 % 8000) as u16);
            let px: Vec<_> = even.chain((0..n).map(heap)).map(|v| [0, v, 0, 0]).collect();
            gets_to(&px, 20, &pattern, 10_000.0)[1]
        };
        let got = few(&|_| 9000, 100);
        assert!((got - 0.9).abs() < 0.01, "a lamp: {got}");
        let got = few(&|i| 9005 + (i % 4 * 30) as u16, 2000);
        assert!((got - 0.9).abs() < 0.01, "spread: {got}");
        // (a few dots come out a little above the rest)
        for (n, above) in [(300, 30), (3000, 30), (10_000, 100)] {
            let got = few(&|i| if i < above { 9030 } else { 9000 }, n);
            assert!((got - 0.9).abs() < 0.01, "{above} of {n} above: {got}");
        }
        // (one evenly lit lamp at seven tenths, with a little noise, isn't full)
        let bell = |i: usize| -> u16 {
            let sum = (1..13)
                .map(|k| (i * 7919 * k + k * 104_729) % 1009)
                .sum::<usize>();
            (7000.0 + (sum as f32 / 1009.0 - 6.0) * 25.0) as u16
        };
        for n in [300, 1000, 5000, 20_000, 100_000] {
            assert_eq!(few(&bell, n), 1.0, "{n}");
        }
        // (something plain that isn't full has a heap too, but not such a sharp one)
        let got = few(&|i| 8000 + (i * 7 % 13 * i % 400) as u16, 100);
        assert_eq!(got, 1.0);
    }

    #[test]
    fn a_white_that_is_in_it_already_is_not_used_again() {
        let grey = vec![[3000u16, 3000, 3000, 0]; 5000];
        assert_eq!(baked(&grey, 16_000.0, [2.3, 1.0, 1.5]), [1.0; 3]);
        let plain = vec![[1300u16, 3000, 2000, 0]; 5000];
        assert_eq!(baked(&plain, 16_000.0, [2.3, 1.0, 1.5]), [2.3, 1.0, 1.5]);
    }
}
