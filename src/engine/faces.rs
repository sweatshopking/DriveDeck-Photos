// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds faces in photos, and says how alike two are. All of it on this computer: no photo and
//! no face goes anywhere. The two models are fetched once, when People is turned on: YuNet (MIT)
//! finds faces, SFace (Apache 2.0) turns each into 128 numbers that are close for the same person.

use drivedeck_core::tr;
use std::path::Path;

use image::RgbImage;
use tract_onnx::prelude::*;

use super::fetch::{self, File};

/// Raised when faces have to be looked for again (another model, or a better way).
pub const VERSION: u32 = 2;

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

    /// The faces of a photo (upright, `LOOK` long at most), the biggest first.
    pub fn faces(&self, img: &RgbImage) -> Result<Vec<Face>, String> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let mut out = Vec::new();
        for f in look(&self.find, img).map_err(|e| e.to_string())? {
            if f.w.min(f.h) < LEAST {
                continue;
            }
            let like = self
                .tell(&upright(img, &f.points))
                .map_err(|e| e.to_string())?;
            out.push(Face {
                kind: Kind::Person,
                x: (f.x / w).clamp(0.0, 1.0),
                y: (f.y / h).clamp(0.0, 1.0),
                w: (f.w / w).min(1.0),
                h: (f.h / h).min(1.0),
                sure: f.sure,
                like,
            });
        }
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

/// Where the faces are, in pixels.
pub(super) fn look(plan: &Plan, img: &RgbImage) -> TractResult<Vec<Found>> {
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
            if sure < 0.8 {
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
    Ok(one_each(found))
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

/// How much one looks like just anybody, to be taken off how alike two are (`usual` of both).
///
/// Models know grown-ups from some parts of the world best. To them, small children are all much
/// alike, and so are people of some groups and cats. So each is compared with 256 kinds of
/// strangers (64 for pets): who's close to several of those has to be more alike to someone to
/// be them. The kinds are averages over groups of public photos, FairFace (CC BY 4.0) and COCO;
/// nobody's own face is in them. Made and measured with `tools/strangers.py`.
pub fn usual(like: &[f32]) -> f32 {
    static KINDS: std::sync::LazyLock<[Vec<f32>; 2]> = std::sync::LazyLock::new(|| {
        let all = include_bytes!("../../data/strangers.ddp");
        let (people, pets) = all.split_at(256 * LONG);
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
    fn like_everybody_counts_for_less() {
        let all = include_bytes!("../../data/strangers.ddp");
        assert_eq!(all.len(), 256 * LONG + 64 * Kind::Cat.long());
        let row = |r: &[u8]| one_long(r.iter().map(|b| f32::from(*b as i8)).collect::<Vec<f32>>());
        // a kind of stranger is very usual; what's like nobody isn't
        for r in [&all[..LONG], &all[256 * LONG..][..384]] {
            let one = row(r);
            let odd: Vec<f32> = (0..one.len())
                .map(|i| if i == 5 { 1.0 } else { 0.0 })
                .collect();
            assert!(usual(&one) > 0.12 && usual(&one) <= 0.25, "{}", usual(&one));
            assert!(usual(&odd) < 0.1, "{}", usual(&odd));
        }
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
