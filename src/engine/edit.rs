// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Editing: what's to be done to a photo, kept as plain numbers, and doing it. The photo itself is
//! never touched here; the same code draws the preview and the full-size result.
//!
//! The order is always: what's taken out, a new sky, light and
//! colour, then drawing, then turning, straightening and cropping,
//! and last the darker corners (they belong to the picture as it's cropped).

use drivedeck_core::tr;
use image::{ImageBuffer, Pixel, Rgba, RgbaImage};
use std::sync::Arc;

use super::backdrop::Blur;
use super::develop::Develop;
use super::eraser::Patch;
use super::sky::NewSky;

/// A picture with 16 bits a colour.
pub type Rgba16Image = ImageBuffer<Rgba<u16>, Vec<u16>>;

/// With 8 bits a colour.
pub fn to_rgba8(img: &Rgba16Image) -> RgbaImage {
    RgbaImage::from_fn(img.width(), img.height(), |x, y| {
        Rgba(
            img.get_pixel(x, y)
                .0
                .map(|v| ((u32::from(v) + 128) / 257) as u8),
        )
    })
}

/// Something that's done to a picture with 8 bits a colour, done to one with 16: how much it moved each pixel is added, so
/// that what it leaves alone keeps every bit.
fn in_eight(img: &mut Rgba16Image, f: impl FnOnce(&mut RgbaImage)) {
    let before = to_rgba8(img);
    let mut after = before.clone();
    f(&mut after);
    for ((to, b), a) in img.iter_mut().zip(before.iter()).zip(after.iter()) {
        if a != b {
            let by = (i32::from(*a) - i32::from(*b)) * 257;
            *to = (i32::from(*to) + by).clamp(0, 65535) as u16;
        }
    }
}

/// A colour's number in a picture: 8 or 16 bits.
pub(super) trait Channel: image::Primitive + Copy + Send + Sync + 'static {
    type Pixel: image::Pixel<Subpixel = Self>
        + Copy
        + Send
        + Sync
        + std::ops::Index<usize, Output = Self>
        + std::ops::IndexMut<usize>;
    const MAX: f32;
    const MAX_INT: u32;

    fn value(self) -> f32;
    fn from_value(value: f32) -> Self;
    fn integer(self) -> u32;
    fn from_integer(value: u32) -> Self;
}

impl Channel for u8 {
    type Pixel = Rgba<u8>;
    const MAX: f32 = 255.0;
    const MAX_INT: u32 = 255;

    fn value(self) -> f32 {
        f32::from(self)
    }

    fn from_value(value: f32) -> Self {
        (value.clamp(0.0, 1.0) * <Self as Channel>::MAX + 0.5) as u8
    }

    fn integer(self) -> u32 {
        u32::from(self)
    }

    fn from_integer(value: u32) -> Self {
        value as u8
    }
}

impl Channel for u16 {
    type Pixel = Rgba<u16>;
    const MAX: f32 = 65535.0;
    const MAX_INT: u32 = 65535;

    fn value(self) -> f32 {
        f32::from(self)
    }

    fn from_value(value: f32) -> Self {
        (value.clamp(0.0, 1.0) * <Self as Channel>::MAX + 0.5) as u16
    }

    fn integer(self) -> u32 {
        u32::from(self)
    }

    fn from_integer(value: u32) -> Self {
        value as u16
    }
}

/// How far light and colour are moved, each from -1 to 1, 0 being as it was.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Light {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub warmth: f32,
    pub tint: f32,
    pub saturation: f32,
    /// 0 to 1.
    pub sharpness: f32,
    /// Darker corners, or lighter below 0.
    pub vignette: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Filter {
    #[default]
    None,
    Vivid,
    Warm,
    Cool,
    Fade,
    Film,
    Mono,
    Noir,
    Sepia,
}

impl Filter {
    pub const ALL: [Filter; 9] = [
        Filter::None,
        Filter::Vivid,
        Filter::Warm,
        Filter::Cool,
        Filter::Fade,
        Filter::Film,
        Filter::Mono,
        Filter::Noir,
        Filter::Sepia,
    ];

    pub fn name(self) -> String {
        match self {
            Filter::None => tr!("Original"),
            Filter::Vivid => tr!("Vivid"),
            Filter::Warm => tr!("Warm"),
            Filter::Cool => tr!("Cool"),
            Filter::Fade => tr!("Fade"),
            Filter::Film => tr!("Film"),
            Filter::Mono => tr!("Mono"),
            Filter::Noir => tr!("Noir"),
            Filter::Sepia => tr!("Sepia"),
        }
    }

    /// A colour (0 to 1 each, not linear) through the filter.
    fn apply(self, [r, g, b]: [f32; 3]) -> [f32; 3] {
        let l = luma([r, g, b]);
        let sat = |k: f32| [l + (r - l) * k, l + (g - l) * k, l + (b - l) * k];
        let curve = |c: [f32; 3], k: f32| c.map(|v| lerp(v, smooth(v), k));
        match self {
            Filter::None => [r, g, b],
            Filter::Vivid => curve(sat(1.35), 0.35),
            Filter::Warm => {
                let [r, g, b] = sat(1.08);
                [r * 1.06 + 0.015, g * 1.01, b * 0.88]
            }
            Filter::Cool => {
                let [r, g, b] = sat(0.95);
                [r * 0.9, g, b * 1.06 + 0.015]
            }
            Filter::Fade => sat(0.75).map(|v| 0.09 + v * 0.84),
            Filter::Film => {
                let [r, g, b] = curve(sat(0.88), 0.3);
                // (shadows towards teal, light towards amber)
                let s = (1.0 - l) * 0.035;
                [r + l * 0.03 - s, g + s * 0.4, b + s - l * 0.03]
            }
            Filter::Mono => [l; 3],
            Filter::Noir => curve([l; 3], 1.0).map(|v| (v * 1.04 - 0.03).max(0.0)),
            Filter::Sepia => [l * 1.07 + 0.02, l * 0.95, l * 0.78],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pen {
    Pen,
    Marker,
    Arrow,
    Box,
}

/// Something drawn on the photo. Points are parts of the photo's own width and height, before
/// it's turned or cropped, so a drawing stays on what it points at.
#[derive(Debug, Clone, PartialEq)]
pub struct Mark {
    pub pen: Pen,
    pub colour: [u8; 3],
    /// Part of the photo's shorter side.
    pub width: f32,
    pub points: Vec<(f32, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Crop {
    pub const ALL: Crop = Crop {
        x: 0.0,
        y: 0.0,
        w: 1.0,
        h: 1.0,
    };
}

impl Default for Crop {
    fn default() -> Self {
        Crop::ALL
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Edit {
    /// The RAW is developed, rather than the camera's own picture of it taken. Light and white then act on what the
    /// sensor saw (`develop`), before everything else here.
    pub raw: Option<Develop>,
    /// What was taken out, and what's there instead, one over the other.
    pub gone: Vec<Arc<Patch>>,
    pub sky: Option<NewSky>,
    pub blur: Option<Blur>,
    pub light: Light,
    pub filter: Filter,
    /// 0 to 1: how much of the filter is held back.
    pub filter_less: f32,
    pub marks: Vec<Mark>,
    /// Quarter turns to the right, 0 to 3, after the mirroring.
    pub turns: u8,
    pub mirrored: bool,
    /// Degrees to the right, -45 to 45. The photo is enlarged just enough to leave no empty corner.
    pub straighten: f32,
    /// Part of the turned and straightened photo.
    pub crop: Crop,
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn smooth(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    v * v * (3.0 - 2.0 * v)
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

impl Edit {
    pub fn is_nothing(&self) -> bool {
        self.steps().is_empty()
    }

    /// What's been done, in words.
    pub fn steps(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.raw.is_some() {
            out.push(tr!("RAW developed"));
        }
        match self.gone.len() {
            0 => {}
            n => out.push(tr!("{n} thing removed" | "{n} things removed" % n)),
        }
        if self.sky.is_some() {
            out.push(tr!("New sky"));
        }
        if let Some(b) = &self.blur {
            out.push(tr!("Background blur {}", (b.much * 100.0).round()));
        }
        let l = &self.light;
        for (name, v) in [
            (tr!("Exposure"), l.exposure),
            (tr!("Contrast"), l.contrast),
            (tr!("Highlights"), l.highlights),
            (tr!("Shadows"), l.shadows),
            (tr!("Warmth"), l.warmth),
            (tr!("Tint"), l.tint),
            (tr!("Saturation"), l.saturation),
            (tr!("Sharpness"), l.sharpness),
            (tr!("Vignette"), l.vignette),
        ] {
            let v = (v * 100.0).round();
            if v != 0.0 {
                out.push(format!("{name} {v:+}"));
            }
        }
        if self.filter != Filter::None && self.filter_less < 0.995 {
            out.push(match ((1.0 - self.filter_less) * 100.0).round() {
                100.0 => tr!("{} filter", self.filter.name()),
                p => tr!("{} filter {}%", self.filter.name(), p),
            });
        }
        match self.marks.len() {
            0 => {}
            n => out.push(tr!("{n} drawing" | "{n} drawings" % n)),
        }
        if self.mirrored {
            out.push(tr!("Mirrored"));
        }
        if !self.turns.is_multiple_of(4) {
            out.push(tr!("Turned {}°", u32::from(self.turns % 4) * 90));
        }
        if self.straighten.abs() >= 0.05 {
            out.push(tr!("Straightened {}°", format!("{:+.1}", self.straighten)));
        }
        if self.crop != Crop::ALL {
            out.push(tr!("Cropped"));
        }
        out
    }

    /// Is any of it about the shape rather than the colours?
    pub fn shapes(&self) -> bool {
        self.mirrored
            || !self.turns.is_multiple_of(4)
            || self.straighten.abs() >= 0.05
            || self.crop != Crop::ALL
    }

    /// The photo's size once turned, before straightening and cropping.
    pub fn turned(&self, (w, h): (u32, u32)) -> (u32, u32) {
        if self.turns % 2 == 1 { (h, w) } else { (w, h) }
    }

    /// How much straightening enlarges it, so that no corner is empty.
    fn enlarged(&self, (w, h): (f32, f32)) -> f32 {
        let a = self.straighten.to_radians().abs();
        let (s, c) = a.sin_cos();
        (c + s * h / w).max(c + s * w / h)
    }

    /// The size of the result, for a photo of this size.
    pub fn size(&self, photo: (u32, u32)) -> (u32, u32) {
        let (w, h) = self.turned(photo);
        let z = self.enlarged((w as f32, h as f32));
        let px = |side: u32, part: f32| ((side as f32 / z * part).round() as u32).clamp(1, side);
        (px(w, self.crop.w), px(h, self.crop.h))
    }

    /// A point of the straightened frame (0 to 1 each way, before cropping) in the photo itself.
    pub fn to_photo(&self, (x, y): (f32, f32), photo: (u32, u32)) -> (f32, f32) {
        let (w, h) = self.turned(photo);
        let (w, h) = (w as f32, h as f32);
        let z = self.enlarged((w, h));
        let (s, c) = self.straighten.to_radians().sin_cos();
        let (dx, dy) = ((x - 0.5) * w / z, (y - 0.5) * h / z);
        let (u, v) = ((dx * c + dy * s) / w + 0.5, (-dx * s + dy * c) / h + 0.5);
        let (u, v) = match self.turns % 4 {
            0 => (u, v),
            1 => (v, 1.0 - u),
            2 => (1.0 - u, 1.0 - v),
            _ => (1.0 - v, u),
        };
        (if self.mirrored { 1.0 - u } else { u }, v)
    }

    /// A quarter turn of the picture as it's seen, to the right or the left. The crop goes along.
    pub fn turn(&mut self, right: bool) {
        self.turns = (self.turns + if right { 1 } else { 3 }) % 4;
        let c = self.crop;
        self.crop = if right {
            Crop {
                x: 1.0 - c.y - c.h,
                y: c.x,
                w: c.h,
                h: c.w,
            }
        } else {
            Crop {
                x: c.y,
                y: 1.0 - c.x - c.w,
                w: c.h,
                h: c.w,
            }
        };
    }

    /// Left and right change places in the picture as it's seen.
    pub fn mirror(&mut self) {
        self.mirrored = !self.mirrored;
        self.turns = (4 - self.turns % 4) % 4;
        self.straighten = -self.straighten;
        self.crop.x = 1.0 - self.crop.x - self.crop.w;
    }

    /// Takes one of `steps` away again, by its place among them.
    pub fn without(&self, step: usize) -> Edit {
        let plain = Edit::default();
        let ways: [fn(&mut Edit, &Edit); 19] = [
            |e, _| e.raw = None,
            |e, _| e.gone.clear(),
            |e, _| e.sky = None,
            |e, _| e.blur = None,
            |e, p| e.light.exposure = p.light.exposure,
            |e, p| e.light.contrast = p.light.contrast,
            |e, p| e.light.highlights = p.light.highlights,
            |e, p| e.light.shadows = p.light.shadows,
            |e, p| e.light.warmth = p.light.warmth,
            |e, p| e.light.tint = p.light.tint,
            |e, p| e.light.saturation = p.light.saturation,
            |e, p| e.light.sharpness = p.light.sharpness,
            |e, p| e.light.vignette = p.light.vignette,
            |e, p| (e.filter, e.filter_less) = (p.filter, p.filter_less),
            |e, _| e.marks.clear(),
            |e, _| e.mirror(),
            |e, _| {
                while !e.turns.is_multiple_of(4) {
                    e.turn(false);
                }
            },
            |e, p| e.straighten = p.straighten,
            |e, p| e.crop = p.crop,
        ];
        let now = self.steps();
        let Some(gone) = now.get(step) else {
            return self.clone();
        };
        // (the one way that makes exactly this step go)
        ways.iter()
            .map(|w| {
                let mut e = self.clone();
                w(&mut e, &plain);
                e
            })
            .find(|e| {
                let left = e.steps();
                left.len() + 1 == now.len() && !left.contains(gone)
            })
            .unwrap_or_else(|| self.clone())
    }

    /// Is something in it that isn't the photo's own?
    pub fn replaces(&self) -> bool {
        !self.gone.is_empty() || self.sky.is_some() || self.blur.is_some()
    }

    /// What's left to do once the RAW is developed.
    pub fn after_raw(&self) -> Edit {
        Edit {
            raw: None,
            gone: Vec::new(),
            sky: None,
            blur: None,
            light: Light {
                saturation: self.light.saturation,
                sharpness: self.light.sharpness,
                vignette: self.light.vignette,
                ..Light::default()
            },
            ..self.clone()
        }
    }

    /// Does all of it to a photo that's the right way up.
    pub fn apply(&self, mut img: RgbaImage) -> RgbaImage {
        self.replace(&mut img, false);
        self.colours(&mut img);
        self.finish(img)
    }

    /// The same with 16 bits a colour.
    pub fn apply_deep(&self, mut img: Rgba16Image) -> Rgba16Image {
        if self.replaces() {
            in_eight(&mut img, |img| self.replace(img, false));
        }
        self.colours_with(&mut img, true);
        if !self.marks.is_empty() {
            in_eight(&mut img, |img| self.draw(img));
        }
        let mut img = shape_with(self, img);
        self.corners_with(&mut img);
        img
    }

    /// What isn't the photo's own: something else where things were taken out, another sky, and a
    /// blurred background.
    /// `for_screen`: in sRGB, whatever the photo's own colours are.
    pub fn replace(&self, img: &mut RgbaImage, for_screen: bool) {
        for p in &self.gone {
            p.put(img, for_screen);
        }
        if let Some(s) = &self.sky {
            s.sky.lay(img, for_screen, s);
        }
        if let Some(b) = &self.blur {
            b.front.lay(img, b.much, false);
        }
    }

    /// The rest, when light and colour were done before.
    pub fn finish(&self, mut img: RgbaImage) -> RgbaImage {
        self.draw(&mut img);
        let mut img = self.shape(img);
        self.corners(&mut img);
        img
    }

    pub fn colours(&self, img: &mut RgbaImage) {
        self.colours_with(img, false);
    }

    fn colours_with<T: Channel>(&self, img: &mut ImageBuffer<T::Pixel, Vec<T>>, deep: bool) {
        let l = self.light;
        let filter = self.filter != Filter::None && self.filter_less < 0.995;
        let plain = Light {
            sharpness: 0.0,
            vignette: 0.0,
            ..l
        } == Light::default();
        if !plain || filter {
            let tone = if deep { Tone::deep(l) } else { Tone::new(l) };
            let (f, keep) = (self.filter, 1.0 - self.filter_less);
            in_rows(img, |_, row| {
                for px in row.as_chunks_mut::<4>().0 {
                    let mut c = tone.apply([px[0], px[1], px[2]]);
                    if filter {
                        let to = f.apply(c);
                        c = [0, 1, 2].map(|i| lerp(c[i], to[i], keep));
                    }
                    for i in 0..3 {
                        px[i] = T::from_value(c[i]);
                    }
                }
            });
        }
        if l.sharpness > 0.0 {
            sharpen(img, l.sharpness);
        }
    }

    fn draw(&self, img: &mut RgbaImage) {
        self.draw_as(img, None);
    }

    /// Paints everything drawn in one colour on a photo's HDR layer, a little wider: else what's
    /// under it could still be made out there.
    pub fn cover(&self, layer: &mut RgbaImage, colour: [u8; 3]) {
        self.draw_as(layer, Some(colour));
    }

    fn draw_as(&self, img: &mut RgbaImage, all: Option<[u8; 3]>) {
        use tiny_skia::*;
        if self.marks.is_empty() {
            return;
        }
        let (w, h) = img.dimensions();
        let short = w.min(h) as f32;
        // (see-through photos: the drawing library wants the colours scaled by the see-through)
        let clear = img.as_raw().as_chunks::<4>().0.iter().any(|p| p[3] != 255);
        if clear {
            scale_by_alpha(img, true);
        }
        if let Some(mut to) = PixmapMut::from_bytes(img, w, h) {
            for m in &self.marks {
                let Some(path) = m.path(w as f32, h as f32) else {
                    continue;
                };
                let [r, g, b] = all.unwrap_or(m.colour);
                let through = m.pen == Pen::Marker && all.is_none();
                let mut paint = Paint {
                    anti_alias: true,
                    ..Paint::default()
                };
                paint.set_color_rgba8(r, g, b, if through { 110 } else { 255 });
                let stroke = Stroke {
                    width: (m.width * short).max(1.0) + if all.is_some() { 4.0 } else { 0.0 },
                    line_cap: LineCap::Round,
                    line_join: LineJoin::Round,
                    ..Stroke::default()
                };
                to.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        if clear {
            scale_by_alpha(img, false);
        }
    }

    /// Mirrors, turns, straightens and crops. Also for a photo's HDR layer, which has to match.
    pub fn shape(&self, img: RgbaImage) -> RgbaImage {
        shape_with(self, img)
    }

    fn corners_with<T: Channel>(&self, img: &mut ImageBuffer<T::Pixel, Vec<T>>) {
        let v = self.light.vignette;
        if v == 0.0 {
            return;
        }
        let (w, h) = (img.width() as f32, img.height() as f32);
        in_rows(img, |y, row| {
            let dy = (y as f32 + 0.5) / h * 2.0 - 1.0;
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let dx = (x as f32 + 0.5) / w * 2.0 - 1.0;
                let far = smooth(((dx * dx + dy * dy) / 2.0 - 0.15) / 0.85);
                for c in &mut px[..3] {
                    let was = c.value() / T::MAX;
                    let is = if v > 0.0 {
                        was * (1.0 - far * v * 0.8)
                    } else {
                        was + (1.0 - was) * far * -v * 0.6
                    };
                    *c = T::from_value(is);
                }
            }
        });
    }

    fn corners(&self, img: &mut RgbaImage) {
        self.corners_with(img);
    }
}

fn shape_with<T: Channel>(
    edit: &Edit,
    img: ImageBuffer<T::Pixel, Vec<T>>,
) -> ImageBuffer<T::Pixel, Vec<T>> {
    use image::imageops;
    if !edit.shapes() {
        return img;
    }
    let size = img.dimensions();
    let (w, h) = edit.size(size);
    if edit.straighten.abs() >= 0.05 {
        let mut out = ImageBuffer::<T::Pixel, Vec<T>>::new(w, h);
        let c = edit.crop;
        let (pw, ph) = (size.0 as f32, size.1 as f32);
        in_rows(&mut out, |y, row| {
            let v = c.y + (y as f32 + 0.5) / h as f32 * c.h;
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let u = c.x + (x as f32 + 0.5) / w as f32 * c.w;
                let (u, v) = edit.to_photo((u, v), size);
                px.copy_from_slice(&between(&img, u * pw - 0.5, v * ph - 0.5));
            }
        });
        return out;
    }
    // (no pixel needs changing, only its place)
    let mut img = img;
    if edit.mirrored {
        imageops::flip_horizontal_in_place(&mut img);
    }
    let img = match edit.turns % 4 {
        1 => imageops::rotate90(&img),
        2 => imageops::rotate180(&img),
        3 => imageops::rotate270(&img),
        _ => img,
    };
    if edit.crop == Crop::ALL {
        return img;
    }
    let (iw, ih) = img.dimensions();
    let x = ((edit.crop.x * iw as f32).round() as u32).min(iw - w);
    let y = ((edit.crop.y * ih as f32).round() as u32).min(ih - h);
    imageops::crop_imm(&img, x, y, w, h).to_image()
}

impl Mark {
    pub(super) fn path(&self, w: f32, h: f32) -> Option<tiny_skia::Path> {
        let at = |&(x, y): &(f32, f32)| (x * w, y * h);
        let (first, last) = (at(self.points.first()?), at(self.points.last()?));
        let mut p = tiny_skia::PathBuilder::new();
        match self.pen {
            Pen::Box => p.push_rect(tiny_skia::Rect::from_ltrb(
                first.0.min(last.0),
                first.1.min(last.1),
                first.0.max(last.0),
                first.1.max(last.1),
            )?),
            Pen::Arrow => {
                let (dx, dy) = (last.0 - first.0, last.1 - first.1);
                let long = dx.hypot(dy);
                if long < 1.0 {
                    return None;
                }
                let head = (self.width * w.min(h) * 4.5).min(long * 0.6);
                p.move_to(first.0, first.1);
                p.line_to(last.0, last.1);
                for side in [2.6f32, -2.6] {
                    let (s, c) = side.sin_cos();
                    let (ux, uy) = (dx / long * head, dy / long * head);
                    p.move_to(last.0, last.1);
                    p.line_to(last.0 + ux * c - uy * s, last.1 + ux * s + uy * c);
                }
            }
            Pen::Pen | Pen::Marker => {
                p.move_to(first.0, first.1);
                // (through the middles between the points, so that no corner shows)
                for two in self.points.windows(2) {
                    let (a, b) = (at(&two[0]), at(&two[1]));
                    p.quad_to(a.0, a.1, (a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                }
                // (a single tap is a dot)
                p.line_to(last.0 + 0.01, last.1);
            }
        }
        p.finish()
    }
}

/// Drags a corner, an edge (`sides`: 1 left, 2 right, 4 top, 8 bottom) or, with 0, the whole
/// crop. `ratio`: width by height it has to keep, in parts of the frame.
pub fn drag_crop(from: Crop, sides: u8, dx: f32, dy: f32, ratio: Option<f32>) -> Crop {
    const LEAST: f32 = 0.05;
    if sides == 0 {
        return Crop {
            x: (from.x + dx).clamp(0.0, (1.0 - from.w).max(0.0)),
            y: (from.y + dy).clamp(0.0, (1.0 - from.h).max(0.0)),
            ..from
        };
    }
    let (left, right, top, bottom) = (
        sides & 1 != 0,
        sides & 2 != 0,
        sides & 4 != 0,
        sides & 8 != 0,
    );
    let (mut x0, mut x1) = (from.x, from.x + from.w);
    let (mut y0, mut y1) = (from.y, from.y + from.h);
    // (one that keeps its shape can be smaller than that already, close to a side)
    if left {
        x0 = (x0 + dx).clamp(0.0, (x1 - LEAST).max(0.0));
    }
    if right {
        x1 = (x1 + dx).clamp((x0 + LEAST).min(1.0), 1.0);
    }
    if top {
        y0 = (y0 + dy).clamp(0.0, (y1 - LEAST).max(0.0));
    }
    if bottom {
        y1 = (y1 + dy).clamp((y0 + LEAST).min(1.0), 1.0);
    }
    let Some(r) = ratio else {
        return Crop {
            x: x0,
            y: y0,
            w: x1 - x0,
            h: y1 - y0,
        };
    };
    let (mut w, mut h) = (x1 - x0, y1 - y0);
    // (an edge leads; at a corner, the way that was dragged furthest)
    if (left || right) && (!(top || bottom) || w / from.w > h / from.h) {
        h = w / r;
    } else {
        w = h * r;
    }
    // what stays where it is: the corner across, or the middle of the edge across
    let ax = if left {
        1.0
    } else if right {
        0.0
    } else {
        0.5
    };
    let ay = if top {
        1.0
    } else if bottom {
        0.0
    } else {
        0.5
    };
    let (px, py) = (from.x + from.w * ax, from.y + from.h * ay);
    let room = |p: f32, a: f32| {
        let before = if a > 0.0 { p / a } else { f32::MAX };
        let after = if a < 1.0 {
            (1.0 - p) / (1.0 - a)
        } else {
            f32::MAX
        };
        before.min(after)
    };
    let k = (room(px, ax) / w).min(room(py, ay) / h).min(1.0);
    let (w, h) = (w * k, h * k);
    Crop {
        x: (px - w * ax).max(0.0),
        y: (py - h * ay).max(0.0),
        w,
        h,
    }
}

/// The largest crop of a shape around the middle of what's cropped now.
pub fn crop_to(now: Crop, ratio: f32) -> Crop {
    let (cx, cy) = (now.x + now.w / 2.0, now.y + now.h / 2.0);
    let (w, h) = if ratio >= 1.0 {
        (1.0, 1.0 / ratio)
    } else {
        (ratio, 1.0)
    };
    Crop {
        x: (cx - w / 2.0).clamp(0.0, 1.0 - w),
        y: (cy - h / 2.0).clamp(0.0, 1.0 - h),
        w,
        h,
    }
}

/// Light and colour that suit a photo, as steps like any other. A photo that's fine
/// gets a little of it too, or pressing the button would seem to do nothing.
pub fn auto(img: &RgbaImage) -> Light {
    let mut counts = [0u32; 256];
    let (mut colour, mut n) = (0.0f64, 0u32);
    for p in img.as_raw().as_chunks::<4>().0.iter().step_by(7) {
        // (see-through: nothing to go by)
        if p[3] < 128 {
            continue;
        }
        let c = [p[0], p[1], p[2]].map(|v| f32::from(v) / 255.0);
        counts[usize::from(to_byte(luma(c)))] += 1;
        let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        colour += f64::from(if hi > 0.0 { (hi - lo) / hi } else { 0.0 });
        n += 1;
    }
    if n == 0 {
        return Light::default();
    }
    let at = |part: f32| {
        let mut left = (n as f32 * part) as u32;
        for (i, c) in counts.iter().enumerate() {
            if *c >= left {
                return i as f32 / 255.0;
            }
            left -= c;
        }
        1.0
    };
    let (black, dark, mid, bright, white) = (at(0.01), at(0.25), at(0.5), at(0.9), at(0.99));
    let colour = (colour / f64::from(n)) as f32;
    // (how far it's below what's fine, or above it)
    let less = |v: f32, than: f32| (than - v).max(0.0);
    let more = |v: f32, than: f32| (v - than).max(0.0);
    // (nothing really white: it can be brighter. A bright sky already: only the dark parts)
    let room = ((0.99 - bright) / 0.3).clamp(0.15, 1.0);
    // (a street at night or the moon: dark because it is. Its lights show that it was lit enough)
    let night = ((0.12 - mid) / 0.1).clamp(0.0, 1.0) * ((white - 0.45) / 0.2).clamp(0.0, 1.0);
    // (and what has nothing bright in it at all was taken with too little light)
    let up = less(mid, 0.5) * 1.15 * room + less(white, 0.85) * 1.1;
    let range = white - black;
    // (then it takes a lot more, and contrast would take it back: that darkens what's dark)
    let dim = ((0.55 - white) / 0.3).clamp(0.0, 1.0);
    let light = Light {
        // (never darker: what's burnt out would only turn grey)
        exposure: (up * (1.0 - 0.7 * night)).min(0.55 + 0.45 * dim),
        // (a little more of it suits nearly every photo, and a flat one a lot; not one that's
        // black and white nearly everywhere already)
        contrast: (0.32 + less(range, 0.88) * 0.8 - more(bright - dark, 0.6) * 0.9)
            .clamp(0.06, 0.55)
            * (1.0 - 0.7 * dim),
        // (dark parts of a photo that's bright enough elsewhere)
        shadows: ((0.1 + less(dark, 0.26) * 1.5) * ((bright - 0.3) / 0.4).clamp(0.0, 1.0))
            .clamp(0.0, 0.42)
            * (1.0 - 0.6 * night),
        highlights: -(more(bright, 0.72) * 1.1).clamp(0.0, 0.28),
        // (black and white stays black and white)
        saturation: if colour < 0.04 {
            0.0
        } else {
            (0.24 + less(colour, 0.3) * 0.4 - more(colour, 0.42) * 0.5).clamp(0.0, 0.3)
        },
        ..balance(img)
    };
    // (less than this nobody sees)
    let round = |v: f32| match (v * 100.0).round() / 100.0 {
        v if v.abs() < 0.04 => 0.0,
        v => v,
    };
    Light {
        exposure: round(light.exposure),
        contrast: round(light.contrast),
        shadows: round(light.shadows),
        highlights: round(light.highlights),
        warmth: round(light.warmth),
        tint: round(light.tint),
        saturation: round(light.saturation),
        ..light
    }
}

/// Takes away a colour that lies over the whole photo (a lamp's yellow, the blue of the shade): only
/// the warmth and the tint. What's nearly grey tells, and only if it agrees with what's brightest:
/// a meadow, a red wall or an evening's light isn't a mistake.
fn balance(img: &RgbaImage) -> Light {
    let linear = |v: u8| (f32::from(v) / 255.0).powf(2.2);
    let (mut grey, mut bright) = (Vec::new(), Vec::new());
    let mut n = 0u32;
    for p in img.as_raw().as_chunks::<4>().0.iter().step_by(11) {
        let (hi, lo) = (p[0].max(p[1]).max(p[2]), p[0].min(p[1]).min(p[2]));
        // (too dark, burnt out or see-through: its colour says nothing)
        if hi < 30 || p[3] < 128 {
            continue;
        }
        n += 1;
        if hi > 250 {
            continue;
        }
        let c = [p[0], p[1], p[2]].map(linear);
        // (nearly grey, also under a strong lamp)
        if f32::from(hi - lo) < f32::from(hi) * 0.42 {
            grey.push(c);
        }
        bright.push((luma(c), c));
    }
    if n == 0 || (grey.len() as f32) < n as f32 * 0.12 || bright.len() < 50 {
        return Light::default();
    }
    let mean = |all: &mut dyn Iterator<Item = [f32; 3]>| {
        let (mut sum, mut n) = ([0.0f64; 3], 0.0);
        for c in all {
            // (each as much as any other, however bright)
            let l = f64::from(luma(c).max(1e-4));
            for i in 0..3 {
                sum[i] += f64::from(c[i]) / l;
            }
            n += 1.0;
        }
        let g = (sum[1] / f64::max(n, 1.0)).max(1e-6);
        ((sum[0] / n / g) as f32, (sum[2] / n / g) as f32)
    };
    let top = bright.len() / 20;
    let from = bright.len() - top.max(1);
    bright.select_nth_unstable_by(from, |a, b| a.0.total_cmp(&b.0));
    // (what the two sliders have to be for this to come out grey: see `Tone::new`)
    let sliders = |(r, b): (f32, f32)| {
        let m = (r + b) / 2.0;
        ((b - r) / (b + r) / 0.3, (1.0 - m) / (0.1 * m + 0.2))
    };
    let a = sliders(mean(&mut grey.iter().copied()));
    let b = sliders(mean(&mut bright[from..].iter().map(|b| b.1)));
    // (as much as both say, and not all of it: some of the light's colour is why it was taken)
    let both = |a: f32, b: f32, fine: f32, all: f32| {
        if a * b <= 0.0 {
            return 0.0;
        }
        let v = a.abs().min(b.abs());
        ((v - fine).max(0.0) * all).min(0.4) * a.signum()
    };
    // (warm is what fur, wood, skin and evenings are: there it has to be a lot)
    let (fine, all) = if a.0 > 0.0 { (0.08, 0.8) } else { (0.3, 0.6) };
    Light {
        warmth: both(a.0, b.0, fine, all),
        tint: both(a.1, b.1, 0.2, 0.6),
        ..Light::default()
    }
}

/// Light and colour, worked out once for all pixels.
struct Tone {
    light: Light,
    linear: Vec<f32>,
    back: Vec<f32>,
    /// What the warmth and the tint multiply each colour by.
    balance: [f32; 3],
    more: f32,
}

impl Tone {
    const STEPS: usize = 4096;

    fn new(light: Light) -> Self {
        Self::with_steps(light, 256)
    }

    fn deep(light: Light) -> Self {
        Self::with_steps(light, 65536)
    }

    fn with_steps(light: Light, steps: usize) -> Self {
        let linear = (0..steps)
            .map(|i| {
                let c = i as f32 / (steps - 1) as f32;
                if c <= 0.04045 {
                    c / 12.92
                } else {
                    ((c + 0.055) / 1.055).powf(2.4)
                }
            })
            .collect();
        let back = (0..=Self::STEPS + 1)
            .map(|i| {
                // (finer steps in the dark, where the eye sees them)
                let l = (i as f32 / Self::STEPS as f32).powi(2);
                if l <= 0.003_130_8 {
                    l * 12.92
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                }
            })
            .collect();
        let (w, t) = (light.warmth * 0.3, light.tint * 0.2);
        let b = [1.0 + w + t * 0.5, 1.0 - t, 1.0 - w + t * 0.5];
        // (as bright as before: only the colour moves)
        let l = luma(b);
        Tone {
            light,
            linear,
            back,
            balance: b.map(|v| v / l),
            more: (light.exposure * 1.8).exp2(),
        }
    }

    fn back(&self, l: f32) -> f32 {
        let at = l.clamp(0.0, 1.0).sqrt() * Self::STEPS as f32;
        let i = at as usize;
        lerp(self.back[i], self.back[i + 1], at - i as f32)
    }

    fn apply<T: Channel>(&self, px: [T; 3]) -> [f32; 3] {
        let k = self.light;
        let c = [0, 1, 2].map(|i| {
            let l = self.linear[px[i].integer() as usize] * self.balance[i];
            // (brighter without white areas growing: black and white stay where they are)
            let l = if self.more > 1.0 {
                let l = l.min(1.0);
                l * self.more / (1.0 + (self.more - 1.0) * l)
            } else {
                l * self.more
            };
            self.back(l)
        });
        let l = luma(c);
        let mut to = l;
        to += k.shadows * 1.3 * l * (1.0 - l).powi(3);
        to += k.highlights * 1.3 * l.powi(3) * (1.0 - l);
        // (full white has no detail to bring back, but should still look calmer)
        to -= (-k.highlights).max(0.0) * 0.06 * l.powi(6);
        to = if k.contrast >= 0.0 {
            lerp(to, smooth(to), k.contrast)
        } else {
            lerp(to, 0.5 + (to - 0.5) * 0.55, -k.contrast)
        };
        let to = to.clamp(0.0, 1.0);
        // (dark parts are lifted by adding: multiplying would bring out their noise's colours)
        let c = if l > 0.02 {
            c.map(|v| v * to / l)
        } else {
            c.map(|v| v + to - l)
        };
        let s = 1.0
            + if k.saturation > 0.0 {
                k.saturation * 0.9
            } else {
                k.saturation
            };
        c.map(|v| (to + (v - to) * s).clamp(0.0, 1.0))
    }
}

fn to_byte(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// Every row, on all of the processor's cores.
pub(super) fn in_rows<T: Channel>(
    img: &mut ImageBuffer<T::Pixel, Vec<T>>,
    f: impl Fn(u32, &mut [T]) + Sync,
) {
    let (w, h) = img.dimensions();
    let row = w as usize * 4;
    if row == 0 || h == 0 {
        return;
    }
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let share = (h as usize).div_ceil(cores);
    let f = &f;
    std::thread::scope(|t| {
        for (n, part) in img.chunks_mut(row * share).enumerate() {
            t.spawn(move || {
                for (y, r) in part.chunks_exact_mut(row).enumerate() {
                    f((n * share + y) as u32, r);
                }
            });
        }
    });
}

fn sharpen<T: Channel>(img: &mut ImageBuffer<T::Pixel, Vec<T>>, by: f32) {
    let from = img.clone();
    let (w, h) = from.dimensions();
    if w < 3 || h < 3 {
        return;
    }
    let raw = from.as_raw();
    let row = w as usize * 4;
    in_rows(img, |y, out| {
        let y = y as usize;
        let up = y.saturating_sub(1) * row;
        let down = (y + 1).min(h as usize - 1) * row;
        let here = y * row;
        for x in 0..w as usize {
            let (l, r) = (x.saturating_sub(1) * 4, (x + 1).min(w as usize - 1) * 4);
            let m = x * 4;
            for c in 0..3 {
                let v = |at: usize| raw[at + c].value();
                let mid = v(here + m);
                let soft = (4.0 * mid
                    + 2.0 * (v(up + m) + v(down + m) + v(here + l) + v(here + r))
                    + v(up + l)
                    + v(up + r)
                    + v(down + l)
                    + v(down + r))
                    / 16.0;
                out[m + c] = T::from_value((mid + (mid - soft) * by * 2.2) / T::MAX);
            }
        }
    });
}

fn scale_by_alpha<T: Channel>(img: &mut ImageBuffer<T::Pixel, Vec<T>>, down: bool) {
    in_rows(img, |_, row| {
        for p in row.as_chunks_mut::<4>().0 {
            let a = p[3].integer();
            for c in &mut p[..3] {
                let value = if down {
                    (c.integer() * a + T::MAX_INT / 2) / T::MAX_INT
                } else {
                    (c.integer() * T::MAX_INT + a / 2)
                        .checked_div(a)
                        .unwrap_or(0)
                        .min(T::MAX_INT)
                };
                *c = T::from_integer(value);
            }
        }
    });
}

/// The colour at a point between pixels: from the 16 around it (Catmull-Rom, which stays sharp).
fn between<T: Channel>(img: &ImageBuffer<T::Pixel, Vec<T>>, x: f32, y: f32) -> [T; 4] {
    let (w, h) = (img.width() as i32, img.height() as i32);
    let (fx, fy) = (x.floor(), y.floor());
    let parts = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [
            0.5 * (-t + 2.0 * t2 - t3),
            0.5 * (2.0 - 5.0 * t2 + 3.0 * t3),
            0.5 * (t + 4.0 * t2 - 3.0 * t3),
            0.5 * (t3 - t2),
        ]
    };
    let (px, py) = (parts(x - fx), parts(y - fy));
    let mut sum = [0.0f32; 4];
    for (j, wy) in py.iter().enumerate() {
        let sy = (fy as i32 + j as i32 - 1).clamp(0, h - 1) as u32;
        for (i, wx) in px.iter().enumerate() {
            let sx = (fx as i32 + i as i32 - 1).clamp(0, w - 1) as u32;
            let c = img.get_pixel(sx, sy).channels();
            for (s, c) in sum.iter_mut().zip(c) {
                *s += c.value() * wx * wy;
            }
        }
    }
    sum.map(|v| T::from_value(v.clamp(0.0, T::MAX) / T::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tiny_crop_can_be_dragged_by_every_side() {
        // (kept to a shape, close to a corner: smaller than it can be made by hand)
        for (x, y) in [(0.0, 0.0), (0.99, 0.99), (0.0, 0.99), (0.5, 0.5)] {
            for sides in 0..16u8 {
                for d in [-0.5, -0.001, 0.0, 0.001, 0.5] {
                    for ratio in [None, Some(0.1), Some(9.0)] {
                        let from = Crop {
                            x,
                            y,
                            w: 0.01,
                            h: 0.01,
                        };
                        let c = drag_crop(from, sides, d, d, ratio);
                        assert!(c.w > 0.0 && c.h > 0.0, "{sides} {d} {ratio:?}");
                        assert!(c.x >= -1e-4 && c.x + c.w <= 1.0001, "{sides} {d} {ratio:?}");
                        assert!(c.y >= -1e-4 && c.y + c.h <= 1.0001, "{sides} {d} {ratio:?}");
                    }
                }
            }
        }
    }

    /// Every pixel different: its place says what it is.
    fn sample(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| Rgba([x as u8, y as u8, 77, 255]))
    }

    fn legacy_cases() -> (RgbaImage, Vec<Edit>) {
        let img = RgbaImage::from_fn(97, 61, |x, y| {
            Rgba([
                (x * 37 + y * 11 + x * y) as u8,
                (x * 13 + y * 43 + x * y * 3) as u8,
                (x * 71 + y * 7 + x * y * 5) as u8,
                255,
            ])
        });
        let mut edits = Vec::new();
        for (i, filter) in Filter::ALL.into_iter().enumerate() {
            let light = match i % 7 {
                0 => Light {
                    exposure: 0.37,
                    ..Light::default()
                },
                1 => Light {
                    contrast: -0.42,
                    ..Light::default()
                },
                2 => Light {
                    highlights: -0.51,
                    ..Light::default()
                },
                3 => Light {
                    shadows: 0.63,
                    ..Light::default()
                },
                4 => Light {
                    warmth: 0.29,
                    ..Light::default()
                },
                5 => Light {
                    tint: -0.34,
                    ..Light::default()
                },
                _ => Light {
                    saturation: 0.48,
                    ..Light::default()
                },
            };
            edits.push(Edit {
                light,
                filter,
                filter_less: 0.23,
                turns: (i % 4) as u8,
                mirrored: true,
                straighten: if i == 1 { -7.3 } else { 0.0 },
                crop: if i == 2 {
                    Crop {
                        x: 0.13,
                        y: 0.08,
                        w: 0.79,
                        h: 0.83,
                    }
                } else {
                    Crop::ALL
                },
                ..Edit::default()
            });
        }
        edits.push(Edit {
            light: Light {
                sharpness: 0.45,
                vignette: 0.35,
                ..Light::default()
            },
            ..Edit::default()
        });
        edits.push(Edit {
            marks: vec![
                Mark {
                    pen: Pen::Pen,
                    colour: [230, 30, 190],
                    width: 0.035,
                    points: vec![(0.13, 0.24), (0.45, 0.5)],
                },
                Mark {
                    pen: Pen::Marker,
                    colour: [230, 30, 190],
                    width: 0.035,
                    points: vec![(0.65, 0.62), (0.77, 0.62), (0.91, 0.3)],
                },
            ],
            ..Edit::default()
        });
        edits.push(Edit {
            light: Light {
                sharpness: 0.27,
                vignette: -0.31,
                ..Light::default()
            },
            turns: 3,
            mirrored: true,
            straighten: -7.3,
            crop: Crop {
                x: 0.09,
                y: 0.12,
                w: 0.78,
                h: 0.76,
            },
            ..Edit::default()
        });
        (img, edits)
    }

    #[test]
    fn old_edit_checksums() {
        let (img, edits) = legacy_cases();
        let checksums: Vec<_> = edits
            .iter()
            .enumerate()
            .map(|(i, edit)| {
                let mut source = img.clone();
                if i == 11 {
                    for px in source.pixels_mut() {
                        px[3] = 128;
                    }
                }
                let result = edit.apply(source);
                format!("{:x}", md5::compute(result.as_raw()))
            })
            .collect();
        assert_eq!(
            checksums,
            [
                "5f1afee49110c3f1f267fc7b17067d18",
                "ed64b4af7d01f64acc33e8af0f7d3411",
                "8f6c5560299ad889d288b1d957dde018",
                "537d8dc3cde611545ba3ed748845f61b",
                "d449b8b2d78e072dd92d42bb6f10a995",
                "30b2397d897b2c47fb175b0fe1b9ecb9",
                "c70e007cf7a9329762dddeba4bd1d74f",
                "d150153142cb2b1771a4555661415b1b",
                "018dfe4a922851769ee290ed79a79475",
                "12c3266af1da21dfe2581716932c7e03",
                "8526efce36e51ea6432ed10c3fc6d4bb",
                "5fb955d10ff3ea1e58c4f4f4b6f79f7c",
            ]
        );
    }

    #[test]
    fn deep_edits_stay_within_one_eight_bit_step() {
        let (img, edits) = legacy_cases();
        let wide = Rgba16Image::from_fn(img.width(), img.height(), |x, y| {
            Rgba(img.get_pixel(x, y).0.map(|v| u16::from(v) * 257))
        });
        for (i, edit) in edits.iter().enumerate() {
            let mut source = wide.clone();
            if i == 11 {
                for px in source.pixels_mut() {
                    px[3] = 128 * 257;
                }
            }
            let expected = if i == 11 {
                let mut source = img.clone();
                for px in source.pixels_mut() {
                    px[3] = 128;
                }
                edit.apply(source)
            } else {
                edit.apply(img.clone())
            };
            let actual = image::DynamicImage::ImageRgba16(edit.apply_deep(source)).into_rgba8();
            assert_eq!(actual.dimensions(), expected.dimensions(), "case {i}");
            for (x, (a, b)) in actual.pixels().zip(expected.pixels()).enumerate() {
                for c in 0..3 {
                    assert!(
                        a[c].abs_diff(b[c]) <= 1,
                        "case {i}, pixel {x}, colour {c}: {} != {}",
                        a[c],
                        b[c]
                    );
                }
            }
        }
    }

    #[test]
    fn deep_light_keeps_more_than_eight_bit_steps() {
        let ramp = Rgba16Image::from_fn(65536, 1, |x, _| {
            let value = x as u16;
            Rgba([value, value, value, 65535])
        });
        let edit = Edit {
            light: Light {
                exposure: 0.01,
                ..Light::default()
            },
            ..Edit::default()
        };
        let mut values: Vec<_> = edit.apply_deep(ramp).pixels().map(|p| p[0]).collect();
        values.sort_unstable();
        values.dedup();
        assert!(values.len() > 20_000, "only {} output levels", values.len());
    }

    #[test]
    fn deep_drawing_keeps_untouched_pixels_exact() {
        let original = Rgba16Image::from_fn(37, 29, |x, y| {
            Rgba([
                (x * 997 + 1) as u16,
                (y * 1103 + 17) as u16,
                ((x + y) * 71 + 31) as u16,
                65535,
            ])
        });
        let edit = Edit {
            marks: vec![Mark {
                pen: Pen::Pen,
                colour: [245, 7, 191],
                width: 0.04,
                points: vec![(0.02, 0.02), (0.12, 0.1)],
            }],
            ..Edit::default()
        };
        let result = edit.apply_deep(original.clone());
        let mut drawn = false;
        for (x, y, pixel) in result.enumerate_pixels() {
            if x >= 10 || y >= 10 {
                assert_eq!(pixel, original.get_pixel(x, y), "untouched at {x},{y}");
            } else {
                drawn |= pixel != original.get_pixel(x, y);
            }
        }
        assert!(drawn);
    }

    #[test]
    fn deep_patch_uses_its_alpha_and_keeps_the_rest_exact() {
        let original = Rgba16Image::from_pixel(20, 20, Rgba([12345, 23456, 34567, 65535]));
        let mut picture = RgbaImage::new(2, 2);
        picture.put_pixel(0, 0, Rgba([255, 20, 10, 128]));
        let patch = Arc::new(Patch {
            at: (3, 4),
            of: (20, 20),
            picture,
            shown: None,
            marks: Vec::new(),
            by: "test",
        });
        let result = Edit {
            gone: vec![patch],
            ..Edit::default()
        }
        .apply_deep(original.clone());
        for (x, y, pixel) in result.enumerate_pixels() {
            if (x, y) == (3, 4) {
                let over = [255u32 * 257, 20 * 257, 10 * 257];
                for c in 0..3 {
                    let want =
                        (u32::from(original.get_pixel(x, y)[c]) * 127 + over[c] * 128 + 127) / 255;
                    assert!(u32::from(pixel[c]).abs_diff(want) < 200, "{pixel:?} {want}");
                }
            } else {
                assert_eq!(pixel, original.get_pixel(x, y), "at {x},{y}");
            }
        }
    }

    #[test]
    fn every_deep_edit_handles_all_small_sizes() {
        let (_, edits) = legacy_cases();
        for (i, edit) in edits.into_iter().enumerate() {
            for w in 1..=9 {
                for h in 1..=9 {
                    let mut source = RgbaImage::from_pixel(w, h, Rgba([41, 99, 173, 255]));
                    if i == 11 {
                        for px in source.pixels_mut() {
                            px[3] = 128;
                        }
                    }
                    let wide = Rgba16Image::from_fn(w, h, |x, y| {
                        let p = source.get_pixel(x, y);
                        Rgba(p.0.map(|v| u16::from(v) * 257))
                    });
                    let _ = edit.apply(source);
                    let _ = edit.apply_deep(wide);
                }
            }
        }
    }

    #[test]
    fn nothing_to_do_changes_nothing() {
        let img = sample(40, 30);
        assert!(Edit::default().is_nothing());
        assert_eq!(Edit::default().apply(img.clone()), img);
        // (and light that's back at 0 after going through all the sums)
        let t = Tone::new(Light::default());
        for v in 0..=255u8 {
            assert_eq!(t.apply([v, 99, 255 - v]).map(to_byte), [v, 99, 255 - v]);
        }
    }

    #[test]
    fn turning_and_mirroring_move_pixels_and_keep_them_all() {
        let img = sample(40, 30);
        let e = Edit {
            turns: 1,
            ..Edit::default()
        };
        let r = e.apply(img.clone());
        assert_eq!(r.dimensions(), (30, 40));
        assert_eq!(
            r.get_pixel(29, 0),
            img.get_pixel(0, 0),
            "top left goes top right"
        );
        let four = Edit {
            turns: 4,
            ..Edit::default()
        };
        assert!(four.is_nothing());
        let m = Edit {
            mirrored: true,
            ..Edit::default()
        };
        assert_eq!(m.apply(m.apply(img.clone())), img);
    }

    #[test]
    fn a_point_leads_to_the_same_pixel_as_the_picture_does() {
        let img = sample(40, 30);
        for mirrored in [false, true] {
            for turns in 0..4 {
                let e = Edit {
                    turns,
                    mirrored,
                    ..Edit::default()
                };
                let out = e.apply(img.clone());
                let (w, h) = out.dimensions();
                for (x, y) in [(0, 0), (w - 1, 0), (3, 7), (w - 2, h - 1)] {
                    let p = e.to_photo(
                        ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32),
                        (40, 30),
                    );
                    let (px, py) = ((p.0 * 40.0) as u32, (p.1 * 30.0) as u32);
                    assert_eq!(
                        out.get_pixel(x, y),
                        img.get_pixel(px, py),
                        "{mirrored} {turns}"
                    );
                }
            }
        }
    }

    #[test]
    fn turning_and_mirroring_what_is_seen_takes_the_crop_along() {
        let img = sample(40, 30);
        let start = Edit {
            crop: Crop {
                x: 0.1,
                y: 0.2,
                w: 0.3,
                h: 0.5,
            },
            ..Edit::default()
        };
        let seen = start.apply(img.clone());
        let mut e = start.clone();
        e.turn(true);
        assert_eq!(e.apply(img.clone()), image::imageops::rotate90(&seen));
        e.mirror();
        assert_eq!(
            e.apply(img.clone()),
            image::imageops::flip_horizontal(&image::imageops::rotate90(&seen))
        );
        e.mirror();
        e.turn(false);
        assert_eq!(e.apply(img), seen);
    }

    #[test]
    fn a_step_can_be_taken_away() {
        let mut e = Edit {
            light: Light {
                exposure: 0.2,
                warmth: 0.1,
                ..Light::default()
            },
            filter: Filter::Film,
            straighten: 1.5,
            crop: Crop {
                x: 0.0,
                y: 0.0,
                w: 0.5,
                h: 0.5,
            },
            ..Edit::default()
        };
        e.turn(true);
        e.mirror();
        let all = e.steps();
        assert_eq!(all.len(), 7);
        for (i, gone) in all.iter().enumerate() {
            let left = e.without(i).steps();
            assert_eq!(left.len(), 6, "{gone}: {left:?}");
            assert!(!left.contains(gone));
        }
        assert_eq!(e.without(99), e);
    }

    #[test]
    fn a_crop_is_dragged_within_the_photo_and_keeps_its_shape() {
        let c = Crop {
            x: 0.2,
            y: 0.2,
            w: 0.4,
            h: 0.4,
        };
        assert_eq!(
            drag_crop(c, 0, 9.0, -9.0, None),
            Crop {
                x: 0.6,
                y: 0.0,
                ..c
            }
        );
        let r = drag_crop(c, 2 | 8, 0.1, 0.2, None);
        assert!((r.w - 0.5).abs() < 1e-5 && (r.h - 0.6).abs() < 1e-5);
        for sides in [1u8, 2, 4, 8, 5, 6, 9, 10] {
            for (dx, dy) in [(0.3, 0.1), (-0.9, 0.9), (0.05, -0.5), (2.0, 2.0)] {
                for ratio in [None, Some(1.0), Some(0.4), Some(3.0)] {
                    let from = ratio.map_or(c, |r| crop_to(c, r));
                    let d = drag_crop(from, sides, dx, dy, ratio);
                    assert!(
                        d.x >= 0.0 && d.y >= 0.0 && d.x + d.w <= 1.0001 && d.y + d.h <= 1.0001,
                        "{sides} {dx} {dy} {ratio:?}: {d:?}"
                    );
                    assert!(d.w > 0.01 && d.h > 0.01);
                    if let Some(r) = ratio {
                        assert!(
                            (d.w / d.h / r - 1.0).abs() < 0.01,
                            "{sides} {ratio:?}: {d:?}"
                        );
                    }
                }
            }
        }
    }

    /// DDP_SET: photos; DDP_OUT: a folder for the pictures, before and after.
    #[test]
    #[ignore = "needs photos"]
    fn auto_on_a_folder() {
        let var = |k: &str| std::path::PathBuf::from(std::env::var_os(k).unwrap());
        let lab = |p: &[u8]| {
            let c = [p[0], p[1], p[2]].map(|v| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            let f = |v: f32| {
                if v > 0.008856 {
                    v.cbrt()
                } else {
                    7.787 * v + 16.0 / 116.0
                }
            };
            let x = f((0.4124 * c[0] + 0.3576 * c[1] + 0.1805 * c[2]) / 0.9505);
            let y = f(0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]);
            let z = f((0.0193 * c[0] + 0.1192 * c[1] + 0.9505 * c[2]) / 1.089);
            [116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z)]
        };
        let mut all: Vec<_> = std::fs::read_dir(var("DDP_SET"))
            .unwrap()
            .flatten()
            .collect();
        all.sort_by_key(|e| e.path());
        let mut sheet = RgbaImage::new(1920, all.len().div_ceil(6) as u32 * 116);
        let mut sums = Vec::new();
        for (n, p) in all.iter().enumerate() {
            let Ok(img) = image::open(p.path()) else {
                continue;
            };
            let img = img.thumbnail(400, 400).into_rgba8();
            let l = auto(&img);
            let after = Edit {
                light: l,
                ..Edit::default()
            }
            .apply(img.clone());
            let (mut sum, mut burnt) = (0.0, [0u32; 2]);
            for (a, b) in img.pixels().zip(after.pixels()) {
                let (x, y) = (lab(&a.0), lab(&b.0));
                sum += (0..3).map(|i| (x[i] - y[i]).powi(2)).sum::<f32>().sqrt();
                burnt[0] += u32::from(a[0].max(a[1]).max(a[2]) == 255);
                burnt[1] += u32::from(b[0].max(b[1]).max(b[2]) == 255);
            }
            let many = (img.width() * img.height()) as f32;
            sums.push(sum / many);
            let b = burnt.map(|v| v as f32 * 100.0 / many);
            println!(
                "{n:3} {:5.1} burnt {:4.1} to {:4.1}  e{:.2} c{:.2} s{:.2} h{:.2} w{:.2} t{:.2} v{:.2}  {:?}",
                sum / many,
                b[0],
                b[1],
                l.exposure,
                l.contrast,
                l.shadows,
                l.highlights,
                l.warmth,
                l.tint,
                l.saturation,
                p.file_name()
            );
            for (i, img) in [img, after].iter().enumerate() {
                let s = image::imageops::thumbnail(
                    img,
                    156,
                    (156 * img.height() / img.width()).min(112),
                );
                let x = n as i64 % 6 * 320 + i as i64 * 158;
                image::imageops::replace(&mut sheet, &s, x, n as i64 / 6 * 116);
            }
        }
        sums.sort_by(f32::total_cmp);
        let at = |k: usize| sums[sums.len() * k / 100];
        println!(
            "least {:.1}, a tenth under {:.1}, half {:.1}, a tenth over {:.1}",
            sums[0],
            at(10),
            at(50),
            at(90)
        );
        image::DynamicImage::ImageRgba8(sheet)
            .into_rgb8()
            .save(var("DDP_OUT"))
            .unwrap();
    }

    #[test]
    fn auto_helps_a_dark_photo_a_lot_and_a_good_one_a_little() {
        let dark = RgbaImage::from_fn(64, 64, |x, y| Rgba([x as u8, y as u8, 30, 255]));
        assert!(auto(&dark).exposure > 0.3);
        // (all of the light, all of the colours, nothing over them)
        let good = RgbaImage::from_fn(256, 90, |x, y| {
            let v = x as f32;
            let c = |n: u32| (v * if y / 30 == n { 1.0 } else { 0.6 }) as u8;
            Rgba([c(0), c(1), c(2), 255])
        });
        let good = RgbaImage::from_fn(256, 90, |x, y| {
            let p = good
                .get_pixel(x, y)
                .0
                .map(|v| (f32::from(v) / 255.0).powf(0.6));
            Rgba(p.map(|v| (v * 255.0) as u8))
        });
        let l = auto(&good);
        assert!(
            l.exposure < 0.15 && l.warmth == 0.0 && l.tint == 0.0,
            "{l:?}"
        );
        assert!(l.contrast >= 0.04 && l.saturation >= 0.04, "{l:?}");
        assert_eq!(auto(&RgbaImage::new(0, 0)), Light::default());
        assert_eq!(auto(&RgbaImage::new(90, 90)), Light::default());
    }

    #[test]
    fn auto_takes_a_lamps_colour_away_but_not_a_meadows() {
        let wall = |by: [f32; 3]| {
            RgbaImage::from_fn(200, 200, |x, y| {
                let v = 40.0 + (x + y) as f32 * 0.5;
                let [r, g, b] = by.map(|k| (v * k).min(245.0) as u8);
                Rgba([r, g, b, 255])
            })
        };
        let l = auto(&wall([0.85, 1.0, 1.12]));
        assert!(l.warmth > 0.05 && l.tint.abs() < 0.2, "blue: {l:?}");
        let l = auto(&wall([1.12, 1.0, 0.68]));
        assert!(l.warmth < -0.05, "yellow: {l:?}");
        let l = auto(&wall([0.86, 1.12, 0.86]));
        assert!(l.tint > 0.05, "green: {l:?}");
        // what's really green isn't grey under a green lamp
        let l = auto(&wall([0.5, 1.0, 0.3]));
        assert_eq!((l.warmth, l.tint), (0.0, 0.0), "{l:?}");
    }

    #[test]
    fn cropping_takes_the_right_part() {
        let e = Edit {
            crop: Crop {
                x: 0.25,
                y: 0.5,
                w: 0.5,
                h: 0.5,
            },
            ..Edit::default()
        };
        let r = e.apply(sample(40, 30));
        assert_eq!(r.dimensions(), (20, 15));
        assert_eq!(r.get_pixel(0, 0).0[..2], [10, 15]);
        assert_eq!(r.get_pixel(19, 14).0[..2], [29, 29]);
    }

    #[test]
    fn straightening_leaves_no_empty_corner() {
        for angle in [-45.0, -12.5, 0.1, 3.0, 30.0, 45.0] {
            for (w, h) in [(80, 40), (40, 80), (50, 50)] {
                let e = Edit {
                    straighten: angle,
                    ..Edit::default()
                };
                for corner in [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                    let (x, y) = e.to_photo(corner, (w, h));
                    let inside = -0.001..=1.001;
                    assert!(
                        inside.contains(&x) && inside.contains(&y),
                        "{angle} {w}x{h}: {x} {y}"
                    );
                }
                let (rw, rh) = e.apply(sample(w, h)).dimensions();
                assert!(rw <= w && rh <= h && rw > 0 && rh > 0);
            }
        }
    }

    #[test]
    fn light_goes_the_way_it_says() {
        let grey = |l: Light, v: u8| Tone::new(l).apply([v; 3]).map(to_byte)[0];
        let with = |f: fn(&mut Light)| {
            let mut l = Light::default();
            f(&mut l);
            l
        };
        assert!(grey(with(|l| l.exposure = 0.5), 100) > 120);
        assert!(grey(with(|l| l.exposure = -0.5), 100) < 80);
        assert_eq!(grey(with(|l| l.exposure = 1.0), 255), 255);
        assert_eq!(grey(with(|l| l.exposure = 1.0), 0), 0);
        assert!(grey(with(|l| l.shadows = 1.0), 40) > 60);
        assert!(grey(with(|l| l.highlights = -1.0), 220) < 205);
        assert!(grey(with(|l| l.contrast = 1.0), 60) < 50);
        let warm = Tone::new(with(|l| l.warmth = 1.0)).apply([120u8; 3]);
        assert!(warm[0] > warm[2]);
        let dull = Tone::new(with(|l| l.saturation = -1.0)).apply([200u8, 40, 90]);
        assert!((dull[0] - dull[2]).abs() < 0.01);
        // (no slider turns lighter into darker)
        for way in [-1.0, 1.0] {
            for l in [
                Light {
                    shadows: way,
                    ..Light::default()
                },
                Light {
                    highlights: way,
                    ..Light::default()
                },
                Light {
                    contrast: way,
                    ..Light::default()
                },
                Light {
                    exposure: way,
                    ..Light::default()
                },
            ] {
                let t = Tone::new(l);
                let all: Vec<f32> = (0..=255u8).map(|v| t.apply([v; 3])[1]).collect();
                assert!(all.windows(2).all(|w| w[1] >= w[0] - 0.004), "{l:?}");
            }
        }
    }

    #[test]
    fn a_drawing_stays_on_what_it_points_at() {
        let mark = Mark {
            pen: Pen::Pen,
            colour: [255, 0, 0],
            width: 0.1,
            points: vec![(0.25, 0.25)],
        };
        let e = Edit {
            marks: vec![mark],
            turns: 1,
            ..Edit::default()
        };
        let r = e.apply(RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 255])));
        assert_eq!(
            r.get_pixel(75, 25).0,
            [255, 0, 0, 255],
            "turned with the photo"
        );
        assert_eq!(r.get_pixel(25, 25).0, [0, 0, 0, 255]);
        for pen in [Pen::Arrow, Pen::Box, Pen::Marker] {
            let m = Mark {
                pen,
                colour: [255, 0, 0],
                width: 0.05,
                points: vec![(0.2, 0.2), (0.8, 0.8)],
            };
            let e = Edit {
                marks: vec![m],
                ..Edit::default()
            };
            let r = e.apply(RgbaImage::from_pixel(100, 100, Rgba([0, 0, 0, 255])));
            assert!(r.get_pixel(20, 20).0[0] > 90, "{pen:?}");
        }
    }

    #[test]
    fn filters_and_the_rest_work_on_any_size() {
        for (w, h) in [(1, 1), (2, 5), (33, 7)] {
            for filter in Filter::ALL {
                let e = Edit {
                    filter,
                    light: Light {
                        sharpness: 1.0,
                        vignette: 0.7,
                        ..Light::default()
                    },
                    ..Edit::default()
                };
                assert_eq!(e.apply(sample(w, h)).dimensions(), (w, h));
            }
        }
        let e = Edit {
            filter: Filter::Mono,
            filter_less: 0.5,
            straighten: 2.0,
            ..Edit::default()
        };
        assert_eq!(e.steps(), ["Mono filter 50%", "Straightened +2.0°"]);
    }

    #[test]
    fn what_fades_in_is_laid_over_sixteen_bits_once() {
        let mut img = Rgba16Image::from_fn(64, 4, |x, _| {
            Rgba([(x * 1000 + 77) as u16, 30000, 9, 65535])
        });
        let was = img.clone();
        // (half of white over the left, nothing over the right)
        in_eight(&mut img, |i| {
            for (_, _, p) in i.enumerate_pixels_mut().filter(|p| p.0 < 32) {
                p[0] = ((u32::from(p[0]) + 255) / 2) as u8;
            }
        });
        for (x, y, p) in img.enumerate_pixels() {
            let old = was.get_pixel(x, y);
            if x < 32 {
                let to = (i32::from(old[0]) + 65535) / 2;
                assert!((i32::from(p[0]) - to).abs() < 400, "{x} {p:?} {to}");
                assert_eq!(p[1], old[1]);
            } else {
                assert_eq!(p, old);
            }
        }
    }
}
