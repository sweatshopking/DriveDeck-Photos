// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds faces in photos, and says how alike two are. All of it on this computer: no photo and
//! no face goes anywhere. The two models are fetched once, when People is turned on: YuNet (MIT)
//! finds faces, SFace (Apache 2.0) turns each into 128 numbers that are close for the same person.

use drivedeck_core::tr;
use std::path::Path;

use image::{RgbImage, imageops};
use tract_onnx::prelude::*;

use super::fetch::{self, File};

/// Raised when faces have to be looked for again (another model, or a better way).
pub const VERSION: u32 = 3;

/// How many numbers a face is.
pub const LONG: usize = 128;

/// Whose face: a person's, or a pet's (all of the animal then: see `pets`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    #[default]
    Person = 0,
    Cat = 1,
    Dog = 2,
}

impl Kind {
    pub fn of(n: i64) -> Kind {
        match n {
            1 => Kind::Cat,
            2 => Kind::Dog,
            _ => Kind::Person,
        }
    }

    /// This sure, and it's one wherever it is. Less sure, and it's only one beside another (`beside`).
    pub fn sure(self) -> f32 {
        match self {
            Kind::Person => 0.8,
            Kind::Cat | Kind::Dog => 0.5,
        }
    }

    /// How many numbers say what one is like.
    pub fn long(self) -> usize {
        match self {
            Kind::Person => LONG,
            Kind::Cat | Kind::Dog => 384,
        }
    }
}

/// The picture a face is looked for in.
const SIDE: usize = 640;

/// Faces smaller than this (in pixels of the photo, up to `LOOK` long) say too little.
const LEAST: f32 = 36.0;

/// A face this sure counts beside another one (see `beside`).
const BESIDE: f32 = 0.5;

/// The size a photo is looked at.
pub const LOOK: u32 = 1600;

/// The two for faces, and the two for `pets`.
pub(super) const MODELS: [File; 4] = [
    File {
        name: "face_detection_yunet_2023mar.onnx",
        link: "https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_detection_yunet/face_detection_yunet_2023mar.onnx",
        sum: "8f2383e4dd3cfbb4553ea8718107fc0423210dc964f9f4280604804ed2552fa4",
        size: 232_589,
    },
    File {
        name: "face_recognition_sface_2021dec.onnx",
        link: "https://media.githubusercontent.com/media/opencv/opencv_zoo/48b10fa505aeb51fbd127fc60a5c660040e823b7/models/face_recognition_sface/face_recognition_sface_2021dec.onnx",
        sum: "0ba9fbfa01b5270c96627c4ef784da859931e02f04419c829e83484087c34e79",
        size: 38_696_353,
    },
    File {
        name: "yolox_tiny.onnx",
        link: "https://github.com/Megvii-BaseDetection/YOLOX/releases/download/0.1.1rc0/yolox_tiny.onnx",
        sum: "427cc366d34e27ff7a03e2899b5e3671425c262ea2291f88bb942bc1cc70b0f7",
        size: 20_219_662,
    },
    File {
        name: "dinov2_small.onnx",
        link: "https://huggingface.co/onnx-community/dinov2-small/resolve/8b1f705a3a7f6f062f6bdd21986c1583d3ef105d/onnx/model.onnx",
        sum: "f22797eabf810a75e41de68d378541ebea372122b25c4ce3ef25ff618250c20a",
        size: 88_532_934,
    },
];

pub use super::fetch::folder;

pub fn ready(dir: &Path) -> bool {
    MODELS.iter().all(|m| fetch::has(dir, m))
}

/// Fetches what isn't there. `far`: 0 to 1.
pub fn fetch(dir: &Path, far: &mut dyn FnMut(f32) -> bool) -> Result<(), String> {
    fetch::fetch(dir, &MODELS, &tr!("People"), far)
}

/// A face in a photo: where, in parts of its width and height, and its numbers.
#[derive(Debug, Clone, PartialEq)]
pub struct Face {
    pub kind: Kind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// How sure it is that it's one, 0 to 1.
    pub sure: f32,
    pub like: Vec<f32>,
}

/// A face that was found, in pixels: its box, how sure, and the eyes, nose and corners of the mouth.
#[derive(Debug, Clone, Copy)]
pub(super) struct Found {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub sure: f32,
    pub points: [(f32, f32); 5],
}

pub(super) type Plan = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

fn plan(dir: &Path, m: &File, side: usize) -> Result<Plan, String> {
    let plan = || -> TractResult<Plan> {
        tract_onnx::onnx()
            .model_for_path(dir.join(m.name))?
            .with_input_fact(0, f32::fact([1, 3, side, side]).into())?
            .into_optimized()?
            .into_runnable()
    };
    plan().map_err(|e| tr!("The face files can't be used: {}", e))
}

/// Only what `look` needs.
pub(super) fn finds(dir: &Path) -> Result<Plan, String> {
    plan(dir, &MODELS[0], SIDE)
}

pub struct Finder {
    find: Plan,
    tell: Plan,
}

impl Finder {
    pub fn open(dir: &Path) -> Result<Finder, String> {
        Ok(Finder {
            find: plan(dir, &MODELS[0], SIDE)?,
            tell: plan(dir, &MODELS[1], 112)?,
        })
    }

    /// Somebody's face that you pointed at, in a photo (as `faces` takes it) with these known faces.
    pub fn pointed(&self, img: &RgbImage, at: (f32, f32), known: &[Frame]) -> Result<Face, String> {
        let no = |e: TractError| e.to_string();
        let (w, h) = (img.width() as f32, img.height() as f32);
        let (px, known) = ((at.0 * w, at.1 * h), in_pixels(known, w, h));
        let mut all = see(&self.find, img, HARDLY).map_err(no)?;
        // (and from closer, or from farther when it fills the photo)
        let close = around(px, usual_size(&known, w.min(h) * 0.25) * 4.0, (w, h));
        let part = imageops::crop_imm(img, close[0], close[1], close[2], close[3]).to_image();
        let (dx, dy) = (close[0] as f32, close[1] as f32);
        for mut f in see(&self.find, &part, HARDLY).map_err(no)? {
            f.x += dx;
            f.y += dy;
            f.points.iter_mut().for_each(|p| *p = (p.0 + dx, p.1 + dy));
            all.push(f);
        }
        all.sort_by(|a, b| b.sure.total_cmp(&a.sure));
        let frames: Vec<Frame> = all.iter().map(|f| [f.x, f.y, f.w, f.h]).collect();
        let f = match which(&frames, px, &known, 0.3) {
            Some(i) => all[i],
            // (it sees nobody: where you pointed, as big as the others)
            None => {
                let [x, y, w, h] = there(px, &known, (w, h), 1.3);
                let points = IN_IT.map(|p| (x + p.0 * w, y + p.1 * h));
                Found {
                    x,
                    y,
                    w,
                    h,
                    sure: 0.0,
                    points,
                }
            }
        };
        self.face(img, &f)
    }

    fn face(&self, img: &RgbImage, f: &Found) -> Result<Face, String> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        Ok(Face {
            kind: Kind::Person,
            x: (f.x / w).clamp(0.0, 1.0),
            y: (f.y / h).clamp(0.0, 1.0),
            w: (f.w / w).min(1.0),
            h: (f.h / h).min(1.0),
            sure: f.sure,
            like: self
                .tell(&upright(img, &f.points))
                .map_err(|e| e.to_string())?,
        })
    }

    /// The faces of a photo (upright, `LOOK` long at most), the biggest first.
    pub fn faces(&self, img: &RgbImage) -> Result<Vec<Face>, String> {
        let found = see(&self.find, img, BESIDE).map_err(|e| e.to_string())?;
        let mut out = with_beside(found)
            .iter()
            .map(|f| self.face(img, f))
            .collect::<Result<Vec<Face>, String>>()?;
        out.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
        Ok(out)
    }

    fn tell(&self, face: &RgbImage) -> TractResult<Vec<f32>> {
        let mut input = Tensor::zero::<f32>(&[1, 3, 112, 112])?;
        {
            let to = input.as_slice_mut::<f32>()?;
            for (x, y, p) in face.enumerate_pixels() {
                for c in 0..3 {
                    to[c * 112 * 112 + y as usize * 112 + x as usize] = f32::from(p[c]);
                }
            }
        }
        let said = self.tell.run(tvec!(input.into()))?;
        Ok(one_long(said[0].as_slice::<f32>()?.to_vec()))
    }
}

/// Where the faces are, in pixels: those it's sure of.
pub(super) fn look(plan: &Plan, img: &RgbImage) -> TractResult<Vec<Found>> {
    see(plan, img, Kind::Person.sure()).map(one_each)
}

/// Every box that's a face to it, this sure at least: many for each face.
fn see(plan: &Plan, img: &RgbImage, least: f32) -> TractResult<Vec<Found>> {
    // (as big as fits, from the top left; the rest stays black)
    let k = SIDE as f32 / img.width().max(img.height()) as f32;
    let side = |v: u32| ((v as f32 * k).round() as u32).clamp(1, SIDE as u32);
    let small = image::imageops::thumbnail(img, side(img.width()), side(img.height()));
    let mut input = Tensor::zero::<f32>(&[1, 3, SIDE, SIDE])?;
    {
        let to = input.as_slice_mut::<f32>()?;
        for (x, y, p) in small.enumerate_pixels() {
            let at = y as usize * SIDE + x as usize;
            // (blue first)
            for c in 0..3 {
                to[c * SIDE * SIDE + at] = f32::from(p[2 - c]);
            }
        }
    }
    let said = plan.run(tvec!(input.into()))?;
    let part = |i: usize| said[i].as_slice::<f32>();
    let mut found = Vec::new();
    // (three grids: small, middling and big faces)
    for (n, step) in [8usize, 16, 32].into_iter().enumerate() {
        let (class, thing, frame, points) = (part(n)?, part(n + 3)?, part(n + 6)?, part(n + 9)?);
        let wide = SIDE / step;
        let s = step as f32;
        for i in 0..wide * wide {
            let sure = (class[i].clamp(0.0, 1.0) * thing[i].clamp(0.0, 1.0)).sqrt();
            if sure < least {
                continue;
            }
            let (c, r) = ((i % wide) as f32, (i / wide) as f32);
            let b = &frame[i * 4..i * 4 + 4];
            let (cx, cy) = ((c + b[0]) * s, (r + b[1]) * s);
            let (fw, fh) = (b[2].exp() * s, b[3].exp() * s);
            let p = &points[i * 10..i * 10 + 10];
            found.push(Found {
                x: (cx - fw / 2.0) / k,
                y: (cy - fh / 2.0) / k,
                w: fw / k,
                h: fh / k,
                sure,
                points: std::array::from_fn(|j| {
                    ((p[j * 2] + c) * s / k, (p[j * 2 + 1] + r) * s / k)
                }),
            });
        }
    }
    Ok(found)
}

/// Made as long as 1, so how alike two are is just their product.
pub fn one_long(mut v: Vec<f32>) -> Vec<f32> {
    let l = v.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
    v.iter_mut().for_each(|x| *x /= l);
    v
}

/// 1 the same, about 0 strangers.
pub fn alike(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

/// Kinds of people's faces in data/strangers.ddp: 256 of strangers, then 64 of poor pictures.
const PEOPLE: usize = 256 + 64;

/// How much one looks like just anybody, to be taken off how alike two are (`usual` of both).
///
/// Models know grown-ups from some parts of the world best. To them, small children are all much
/// alike, and so are people of some groups and cats. So each is compared with 256 kinds of
/// strangers (64 for pets): who's close to several of those has to be more alike to someone to
/// be them. So are 64 kinds of blurred faces and ones turned away, which look like each other more
/// than like who they are. The kinds are averages over groups of public photos, FairFace (CC BY
/// 4.0), Open Images (CC BY 2.0) and COCO; nobody's own face is in them. Made with
/// `tools/strangers.py`, which says from what.
pub fn usual(like: &[f32]) -> f32 {
    static KINDS: std::sync::LazyLock<[Vec<f32>; 2]> = std::sync::LazyLock::new(|| {
        let all = include_bytes!("../../data/strangers.ddp");
        let (people, pets) = all.split_at(PEOPLE * LONG);
        let row = |r: &[u8]| one_long(r.iter().map(|b| f32::from(*b as i8)).collect());
        [
            people.chunks(LONG).flat_map(row).collect(),
            pets.chunks(Kind::Cat.long()).flat_map(row).collect(),
        ]
    });
    let kinds = &KINDS[usize::from(like.len() != LONG)];
    let mut most = [-1.0f32; 4];
    for k in kinds.chunks(like.len()) {
        let v = alike(k, like);
        if v > most[0] {
            most[0] = v;
            most.sort_by(f32::total_cmp);
        }
    }
    most.iter().sum::<f32>() / 4.0 / 4.0
}

/// Many boxes for one face: only the surest.
fn one_each(mut all: Vec<Found>) -> Vec<Found> {
    all.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut out: Vec<Found> = Vec::new();
    for f in all {
        let same = out.iter().any(|o| {
            let w = (f.x + f.w).min(o.x + o.w) - f.x.max(o.x);
            let h = (f.y + f.h).min(o.y + o.h) - f.y.max(o.y);
            let both = w.max(0.0) * h.max(0.0);
            both / (f.w * f.h + o.w * o.h - both) > 0.3
        });
        if !same {
            out.push(f);
        }
    }
    out
}

/// Those it's sure of, and those beside them.
fn with_beside(all: Vec<Found>) -> Vec<Found> {
    let (sure, mut less): (Vec<Found>, _) =
        all.into_iter().partition(|f| f.sure >= Kind::Person.sure());
    let big = |f: &Found| f.w.min(f.h) >= LEAST;
    let mut out = one_each(sure);
    out.retain(big);
    less.retain(big);
    less.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let at = |v: &[Found]| -> Vec<Frame> { v.iter().map(|f| [f.x, f.y, f.w, f.h]).collect() };
    let more = beside(&at(&out), &at(&less), 0.3, 0.7);
    out.extend(more.into_iter().map(|i| less[i]));
    out
}

/// Where something is: x, y, width and height.
pub type Frame = [f32; 4];

/// How much of two is the same: of both together, and of the smaller one.
pub(crate) fn shared(a: &Frame, b: &Frame) -> (f32, f32) {
    let w = (a[0] + a[2]).min(b[0] + b[2]) - a[0].max(b[0]);
    let h = (a[1] + a[3]).min(b[1] + b[3]) - a[1].max(b[1]);
    let both = w.max(0.0) * h.max(0.0);
    let (a, b) = (a[2] * a[3], b[2] * b[3]);
    (both / (a + b - both).max(1e-9), both / a.min(b).max(1e-9))
}

/// Two that touch (a kiss, a pile of cats): the finder is sure of one, and only half sure of the
/// other, which is partly hidden or seen from the side. So those it's less sure of count as well
/// when they're right beside one it's sure of, and not that same one once more. Alone they don't:
/// there it's often a hand, or a cushion. Which of `less` (the surest first) that is. `same`: as
/// much alike as this, and two boxes are of the same one. `inside`: with this much of the smaller
/// one in the other, it's a part of that one (an eye, a paw), or that one and something more.
pub(super) fn beside(sure: &[Frame], less: &[Frame], same: f32, inside: f32) -> Vec<usize> {
    // (this close, in parts of the smaller one)
    const GAP: f32 = 0.15;
    // (an ear beside a face, or a face and a whole crowd, aren't two of a kind)
    const BIGGER: f32 = 4.0;
    let touch = |a: &Frame, b: &Frame| {
        (0..2).all(|i| {
            let apart = a[i].max(b[i]) - (a[i] + a[i + 2]).min(b[i] + b[i + 2]);
            apart < GAP * a[i + 2].min(b[i + 2])
        })
    };
    let mut out: Vec<usize> = Vec::new();
    for (i, f) in less.iter().enumerate() {
        let known = sure.iter().chain(out.iter().map(|i| &less[*i]));
        let again = known
            .map(|o| shared(f, o))
            .any(|(all, part)| all > same || part > inside);
        let near = sure.iter().any(|o| {
            let times = f[2] * f[3] / (o[2] * o[3]).max(1e-9);
            touch(f, o) && (1.0 / BIGGER..BIGGER).contains(&times)
        });
        if near && !again {
            out.push(i);
        }
    }
    out
}

/// As sure as this, and there's something where you pointed.
pub(super) const HARDLY: f32 = 0.15;

/// Where the eyes, nose and corners of the mouth are in a face's frame, as the finder has it.
const IN_IT: [(f32, f32); 5] = [
    (0.27, 0.385),
    (0.73, 0.385),
    (0.505, 0.585),
    (0.32, 0.74),
    (0.7, 0.74),
];

pub(super) fn in_pixels(known: &[Frame], w: f32, h: f32) -> Vec<Frame> {
    let to = |f: &Frame| [f[0] * w, f[1] * h, f[2] * w, f[3] * h];
    known.iter().map(to).collect()
}

/// How big the known ones are, in the middle; else `or`.
pub(super) fn usual_size(known: &[Frame], or: f32) -> f32 {
    let mut all: Vec<f32> = known.iter().map(|f| f[2].max(f[3])).collect();
    all.sort_by(f32::total_cmp);
    all.get(all.len() / 2).copied().unwrap_or(or)
}

/// A square this big around a spot, inside the photo.
pub(super) fn around(at: (f32, f32), side: f32, (w, h): (f32, f32)) -> [u32; 4] {
    let from = |mid: f32, long: f32| (mid - side / 2.0).clamp(0.0, long - 1.0) as u32;
    let (x, y) = (from(at.0, w), from(at.1, h));
    let long =
        |from: u32, mid: f32, all: f32| ((mid + side / 2.0).min(all) as u32).max(from + 1) - from;
    [x, y, long(x, at.0, w), long(y, at.1, h)]
}

/// Which frame (the surest first) you mean with a spot: one that's around it, well inside, and isn't
/// one of the known again.
pub(super) fn which(all: &[Frame], at: (f32, f32), known: &[Frame], same: f32) -> Option<usize> {
    let inside = |f: &Frame| {
        ((at.0 - f[0]) / f[2] - 0.5).abs() < 0.45 && ((at.1 - f[1]) / f[3] - 0.5).abs() < 0.45
    };
    let new = |f: &Frame| !known.iter().any(|k| shared(f, k).0 > same);
    all.iter().position(|f| inside(f) && new(f))
}

/// A frame around a spot, as big as the nearest of the known, and inside the photo. `tall`: how much
/// taller than wide one is when there's none.
pub(super) fn there(at: (f32, f32), known: &[Frame], (w, h): (f32, f32), tall: f32) -> Frame {
    let off = |f: &Frame| (f[0] + f[2] / 2.0 - at.0).hypot(f[1] + f[3] / 2.0 - at.1);
    let near = known.iter().min_by(|a, b| off(a).total_cmp(&off(b)));
    let side = w.min(h) * 0.2;
    let (mut fw, mut fh) = near.map_or((side, side * tall), |f| (f[2], f[3]));
    // (a frame that has both is twice as long one way)
    if near.is_some_and(|f| shared(f, &[at.0, at.1, 1.0, 1.0]).1 > 0.5) {
        if fw > fh {
            fw /= 2.0;
        } else {
            fh /= 2.0;
        }
    }
    let (fw, fh) = (fw.min(w), fh.min(h));
    let to = |mid: f32, long: f32, all: f32| (mid - long / 2.0).clamp(0.0, all - long);
    [to(at.0, fw, w), to(at.1, fh, h), fw, fh]
}

/// What's left of a frame that had two in it, without the one that was pointed out: the bigger part
/// beside it, and a little over the line (they touch). None: it's this one's own frame already.
pub(crate) fn without(both: &Frame, one: &Frame) -> Option<Frame> {
    let [x, y, w, h] = *both;
    // (most of the new one is in it, and it's a good deal bigger. But a small one in front of a big one
    // leaves that one's frame as it is)
    let (_, part) = shared(both, one);
    if part < 0.7 || !(0.25..0.8).contains(&(one[2] * one[3] / (w * h))) {
        return None;
    }
    let (left, right) = (one[0] - x, x + w - one[0] - one[2]);
    let (top, bottom) = (one[1] - y, y + h - one[1] - one[3]);
    let over = |v: f32, all: f32| (v * 1.25).min(all);
    [
        (left * h, [x, y, over(left, w), h]),
        (right * h, [x + w - over(right, w), y, over(right, w), h]),
        (top * w, [x, y, w, over(top, h)]),
        (bottom * w, [x, y + h - over(bottom, h), w, over(bottom, h)]),
    ]
    .into_iter()
    .max_by(|a, b| a.0.total_cmp(&b.0))
    .filter(|(much, _)| *much > w * h * 0.25)
    .map(|(_, f)| f)
}

/// The face alone, 112 by 112, turned and sized so the eyes, nose and mouth are where the model
/// learned them to be.
fn upright(img: &RgbImage, points: &[(f32, f32); 5]) -> RgbImage {
    const AT: [(f32, f32); 5] = [
        (38.2946, 51.6963),
        (73.5318, 51.5014),
        (56.0252, 71.7366),
        (41.5493, 92.3655),
        (70.7299, 92.2041),
    ];
    // (the turn, size and shift that bring the places of the model closest to those in the photo)
    let mid = |p: &[(f32, f32); 5]| {
        let s = p.iter().fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
        (s.0 / 5.0, s.1 / 5.0)
    };
    let (m, t) = (mid(&AT), mid(points));
    let (mut a, mut b, mut n) = (0.0f32, 0.0f32, 0.0f32);
    for (p, q) in AT.iter().zip(points) {
        let (px, py, qx, qy) = (p.0 - m.0, p.1 - m.1, q.0 - t.0, q.1 - t.1);
        a += px * qx + py * qy;
        b += px * qy - py * qx;
        n += px * px + py * py;
    }
    let (a, b) = (a / n, b / n);
    let (w, h) = (img.width() as f32 - 1.0, img.height() as f32 - 1.0);
    // (a big face is averaged over what each pixel covers, not picked from)
    let each = (a.hypot(b).ceil() as i32).clamp(1, 4);
    RgbImage::from_fn(112, 112, |x, y| {
        let mut sum = [0.0f32; 3];
        for i in 0..each * each {
            let part = |k: i32| (k as f32 + 0.5) / each as f32 - 0.5;
            let (px, py) = (
                x as f32 + part(i % each) - m.0,
                y as f32 + part(i / each) - m.1,
            );
            let (qx, qy) = (a * px - b * py + t.0, b * px + a * py + t.1);
            if qx < 0.0 || qy < 0.0 || qx > w || qy > h {
                continue;
            }
            let c = image::imageops::interpolate_bilinear(img, qx, qy);
            if let Some(c) = c {
                for k in 0..3 {
                    sum[k] += f32::from(c[k]);
                }
            }
        }
        image::Rgb(sum.map(|s| (s / (each * each) as f32).round() as u8))
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_face_is_brought_upright() {
        // a photo where the model's own places are turned, bigger and elsewhere
        let turn = |x: f32, y: f32| (1.5 * x - 0.8 * y + 200.0, 0.8 * x + 1.5 * y + 50.0);
        let at = [
            (38.2946, 51.6963),
            (73.5318, 51.5014),
            (56.0252, 71.7366),
            (41.5493, 92.3655),
            (70.7299, 92.2041),
        ];
        let points = at.map(|(x, y)| turn(x, y));
        let mut img = RgbImage::from_pixel(500, 400, image::Rgb([10, 10, 10]));
        for (i, (x, y)) in points.iter().enumerate() {
            for dy in -3..=3 {
                for dx in -3..=3 {
                    let c = image::Rgb([200, 40 * i as u8, 90]);
                    img.put_pixel((*x as i32 + dx) as u32, (*y as i32 + dy) as u32, c);
                }
            }
        }
        let out = upright(&img, &points);
        for (i, (x, y)) in at.iter().enumerate() {
            let p = out.get_pixel(x.round() as u32, y.round() as u32);
            assert!(p[0] > 150 && p[1].abs_diff(40 * i as u8) < 20, "{i}: {p:?}");
        }
    }

    #[test]
    fn the_other_one_in_a_kiss_counts_and_a_hand_doesnt() {
        let f = |x: f32, y: f32, w: f32, sure: f32| Found {
            x,
            y,
            w,
            h: w * 1.3,
            sure,
            points: [(0.0, 0.0); 5],
        };
        let found =
            |all: &[Found]| -> Vec<f32> { with_beside(all.to_vec()).iter().map(|f| f.x).collect() };
        // two that kiss: the second is half hidden; and its box comes more than once
        let kiss = [
            f(100.0, 100.0, 100.0, 0.9),
            f(180.0, 110.0, 90.0, 0.6),
            f(184.0, 112.0, 90.0, 0.55),
        ];
        assert_eq!(found(&kiss), [100.0, 180.0]);
        // nobody it's sure of: nobody
        assert!(found(&kiss[1..]).is_empty());
        // somewhere else in the photo; hardly anything; the same face again; an ear; far too small
        for other in [
            f(400.0, 100.0, 90.0, 0.75),
            f(180.0, 110.0, 90.0, 0.4),
            f(120.0, 105.0, 100.0, 0.7),
            f(195.0, 130.0, 40.0, 0.7),
            f(198.0, 110.0, 30.0, 0.7),
        ] {
            let all: Vec<Found> = [kiss[0], other].into_iter().collect();
            let all = all
                .into_iter()
                .filter(|f| f.sure >= BESIDE)
                .collect::<Vec<_>>();
            assert_eq!(found(&all), [100.0], "{other:?}");
        }
        // one it's only half sure of isn't a reason to believe in a third
        let row = [kiss[0], kiss[1], f(265.0, 110.0, 90.0, 0.6)];
        assert_eq!(found(&row), [100.0, 180.0]);
    }

    #[test]
    fn the_one_you_click_is_found_or_made_room_for() {
        let known = [[100.0, 100.0, 100.0, 130.0]];
        // (the surest first: the known one again, somebody else, and one that's only a big blur)
        let all = [
            [104.0, 98.0, 100.0, 130.0],
            [500.0, 100.0, 90.0, 120.0],
            [180.0, 110.0, 90.0, 120.0],
            [0.0, 0.0, 900.0, 600.0],
        ];
        assert_eq!(which(&all, (230.0, 170.0), &known, 0.3), Some(2));
        assert_eq!(which(&all, (540.0, 170.0), &known, 0.3), Some(1));
        assert_eq!(which(&all[..2], (230.0, 170.0), &known, 0.3), None);
        // nothing there: as big as the one beside it, and never outside the photo
        let size = (900.0, 600.0);
        assert_eq!(
            there((250.0, 165.0), &known, size, 1.3),
            [200.0, 100.0, 100.0, 130.0]
        );
        assert_eq!(
            there((890.0, 5.0), &known, size, 1.3),
            [800.0, 0.0, 100.0, 130.0]
        );
        assert_eq!(
            there((450.0, 300.0), &[], size, 1.3),
            [390.0, 222.0, 120.0, 156.0]
        );
        // in a frame that has both, half of it
        let both = [[100.0, 100.0, 400.0, 200.0]];
        assert_eq!(
            there((400.0, 200.0), &both, size, 1.0),
            [300.0, 100.0, 200.0, 200.0]
        );

        assert_eq!(around((450.0, 300.0), 200.0, size), [350, 200, 200, 200]);
        assert_eq!(around((890.0, 5.0), 200.0, size), [790, 0, 110, 105]);
        assert_eq!(around((450.0, 300.0), 9000.0, size), [0, 0, 900, 600]);
    }

    #[test]
    fn a_frame_that_had_both_becomes_the_other_ones() {
        let both = [100.0, 100.0, 400.0, 200.0];
        // the right one is out: the left part, and a little more as they touch
        let left = without(&both, &[300.0, 110.0, 190.0, 190.0]).unwrap();
        assert_eq!(left, [100.0, 100.0, 250.0, 200.0]);
        let right = without(&both, &[100.0, 110.0, 190.0, 190.0]).unwrap();
        assert!((right[0] - 237.5).abs() < 0.1 && (right[0] + right[2] - 500.0).abs() < 0.1);
        // on top of each other
        let low = without(&[0.0, 0.0, 200.0, 400.0], &[10.0, 0.0, 180.0, 200.0]).unwrap();
        assert_eq!(low, [0.0, 150.0, 200.0, 250.0]);
        // beside it, hardly in it, a small one before it, or as big as all of it: that frame is fine
        assert_eq!(without(&both, &[200.0, 200.0, 90.0, 90.0]), None);
        assert_eq!(without(&both, &[520.0, 100.0, 200.0, 200.0]), None);
        assert_eq!(without(&both, &[440.0, 100.0, 300.0, 200.0]), None);
        assert_eq!(without(&both, &[110.0, 100.0, 380.0, 190.0]), None);
    }

    #[test]
    fn like_everybody_counts_for_less() {
        let all = include_bytes!("../../data/strangers.ddp");
        assert_eq!(all.len(), PEOPLE * LONG + 64 * Kind::Cat.long());
        let row = |r: &[u8]| one_long(r.iter().map(|b| f32::from(*b as i8)).collect::<Vec<f32>>());
        // a kind of stranger is very usual; what's like nobody isn't
        for r in [&all[..LONG], &all[PEOPLE * LONG..][..384]] {
            let one = row(r);
            let odd: Vec<f32> = (0..one.len())
                .map(|i| if i == 5 { 1.0 } else { 0.0 })
                .collect();
            assert!(usual(&one) > 0.12 && usual(&one) <= 0.25, "{}", usual(&one));
            assert!(usual(&odd) < 0.1, "{}", usual(&odd));
        }
    }

    #[test]
    fn two_blurred_faces_are_two() {
        let all = include_bytes!("../../data/strangers.ddp");
        let poor = all[256 * LONG..PEOPLE * LONG].chunks(LONG);
        let taken = poor.filter(|kind| {
            // (two that are mostly what blur makes of anybody, and a little themselves)
            let one = |step: usize| {
                let mut v = one_long(kind.iter().map(|b| f32::from(*b as i8)).collect());
                for i in (0..LONG).step_by(step) {
                    v[i] += if i % 2 == 0 { 0.2 } else { -0.2 };
                }
                one_long(v)
            };
            let (a, b) = (one(3), one(5));
            alike(&a, &b) - usual(&a) - usual(&b) > 0.38
        });
        // (without those kinds it's 41 of the 64)
        assert!(taken.count() < 10);
    }

    #[test]
    #[ignore = "downloads 148 MB"]
    fn the_models_can_be_fetched() {
        let d = tempfile::tempdir().unwrap();
        let mut last = 0.0;
        fetch(d.path(), &mut |far| {
            last = far;
            true
        })
        .unwrap();
        assert!(ready(d.path()) && last > 0.99);
        Finder::open(d.path()).unwrap();
        crate::engine::pets::Finder::open(d.path()).unwrap();
    }

    /// The numbers of every face in the photos listed in `DDP_LIST` (a line each), into `DDP_OUT`:
    /// line, x y w h of the face, how sure, its place in the photo, then what it's like. For
    /// measuring how well people are told apart, on a public set of faces.
    #[test]
    #[ignore = "needs the models and a list of photos"]
    fn numbers_of_a_list() {
        use std::io::Write;
        let var = |k: &str| PathBuf::from(std::env::var_os(k).unwrap());
        let list = std::fs::read_to_string(var("DDP_LIST")).unwrap();
        let list: Vec<&str> = list.lines().collect();
        let (next, out) = (
            std::sync::atomic::AtomicUsize::new(0),
            std::sync::Mutex::new(std::fs::File::create(var("DDP_OUT")).unwrap()),
        );
        std::thread::scope(|s| {
            for _ in 0..5 {
                s.spawn(|| {
                    let f = Finder::open(&var("DDP_FACES")).unwrap();
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(p) = list.get(i) else { break };
                        let img = image::open(p).unwrap().to_rgb8();
                        for a in f.faces(&img).unwrap() {
                            let like: Vec<String> = a.like.iter().map(f32::to_string).collect();
                            let at = [a.x, a.y, a.w, a.h, a.sure].map(|v| v.to_string());
                            let mut out = out.lock().unwrap();
                            writeln!(out, "{i} {} {}", at.join(" "), like.join(" ")).unwrap();
                        }
                    }
                });
            }
        });
    }

    /// With the models and some portraits in `DDP_FACES` ("name-1.jpg", "name-2.jpg"…): only
    /// numbers are said.
    #[test]
    #[ignore = "needs the models and portraits"]
    fn tells_people_apart() {
        let dir = PathBuf::from(std::env::var_os("DDP_FACES").unwrap());
        let f = Finder::open(&dir).unwrap();
        let mut all = Vec::new();
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_some_and(|e| e == "jpg"))
            .collect();
        files.sort();
        for p in files {
            let img = crate::engine::thumbs::decode(&p).unwrap();
            let img = img.thumbnail(LOOK, LOOK).to_rgb8();
            let t = std::time::Instant::now();
            let faces = f.faces(&img).unwrap();
            let name = p.file_stem().unwrap().to_string_lossy().into_owned();
            println!("{name}: {} faces, {:?}", faces.len(), t.elapsed());
            all.extend(faces.into_iter().next().map(|x| (name, x)));
        }
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                println!("{} {}: {:.2}", a.0, b.0, alike(&a.1.like, &b.1.like));
            }
        }
    }
}
