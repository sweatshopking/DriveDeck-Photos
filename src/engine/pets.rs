// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Finds cats and dogs in photos, and says how alike two are, on this computer only, like `faces`.
//! Two models: YOLOX (Apache 2.0) finds the animals, DINOv2 (Apache 2.0) turns each into 384
//! numbers that are close for the same one.

use drivedeck_core::tr;
use std::path::Path;

use image::RgbImage;
use image::imageops::{self, FilterType};
use tract_onnx::pb::ModelProto;
use tract_onnx::prelude::*;

use super::faces::{self, Face, Frame, Kind, MODELS, beside, one_long};
use super::fetch::File;

/// The picture an animal is looked for in.
pub(super) const SIDE: usize = 416;
/// The picture it's told by.
const TELL: usize = 224;
/// A pet this sure counts beside another one (see `faces::beside`). Alone it has to be surer
/// (`Kind::sure`): what's hardly seen can't be told apart either.
const BESIDE: f32 = 0.3;
/// Animals smaller than this (in pixels of the photo as it's looked at) say too little.
const LEAST: f32 = 90.0;

type Plan = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

/// What tract needs changed in a model.
fn ready(model: &mut ModelProto) {
    // (what it says about sizes on the way is for any picture, not this size)
    let Some(g) = &mut model.graph else { return };
    g.value_info.clear();
    for o in &mut g.output {
        o.r#type = None;
    }
    // (DINOv2's map of places is made to fit the picture by a curve, which tract hasn't got: a
    // straight line does it as well. Only the curve: YOLOX makes its maps bigger by doubling each
    // spot, and blurred, it takes two animals for one)
    for n in g.node.iter_mut().filter(|n| n.op_type == "Resize") {
        for a in n
            .attribute
            .iter_mut()
            .filter(|a| a.name == "mode" && a.s == b"cubic")
        {
            a.s = b"linear".to_vec();
        }
    }
}

fn plan(dir: &Path, m: &File, side: usize) -> Result<Plan, String> {
    let plan = || -> TractResult<Plan> {
        let onnx = tract_onnx::onnx();
        let mut said = onnx.proto_model_for_path(dir.join(m.name))?;
        ready(&mut said);
        onnx.model_for_proto_model(&said)?
            .with_input_fact(0, f32::fact([1, 3, side, side]).into())?
            .into_optimized()?
            .into_runnable()
    };
    plan().map_err(|e| tr!("The files for cats and dogs can't be used: {}", e))
}

/// Only what `look` needs: it knows 80 kinds of things.
pub(super) fn finds(dir: &Path) -> Result<Plan, String> {
    plan(dir, &MODELS[2], SIDE)
}

pub struct Finder {
    find: Plan,
    tell: Plan,
}

/// An animal that was found, in pixels.
#[derive(Debug, Clone, Copy)]
struct Found {
    kind: Kind,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    sure: f32,
}

impl Finder {
    pub fn open(dir: &Path) -> Result<Finder, String> {
        Ok(Finder {
            find: plan(dir, &MODELS[2], SIDE)?,
            tell: plan(dir, &MODELS[3], TELL)?,
        })
    }

    /// A pet that you pointed at, in a photo with these known pets. And the known one whose frame had
    /// both of them, as it is without this one: its number among them.
    pub fn pointed(
        &self,
        img: &RgbImage,
        at: (f32, f32),
        known: &[(Frame, Kind)],
    ) -> Result<(Face, Option<(usize, Face)>), String> {
        let no = |e: TractError| e.to_string();
        let (w, h) = (img.width() as f32, img.height() as f32);
        let px = (at.0 * w, at.1 * h);
        let frames: Vec<Frame> = known.iter().map(|k| k.0).collect();
        let frames = faces::in_pixels(&frames, w, h);
        let (rows, k) = look(&self.find, img).map_err(no)?;
        let mut all = read(&rows, k, (w, h), faces::HARDLY);
        let side = faces::usual_size(&frames, w.min(h) * 0.5);
        let [x, y, pw, ph] = faces::around(px, side * 1.5, (w, h));
        let part = imageops::crop_imm(img, x, y, pw, ph).to_image();
        let (rows, k) = look(&self.find, &part).map_err(no)?;
        for mut f in read(&rows, k, (pw as f32, ph as f32), faces::HARDLY) {
            f.x += x as f32;
            f.y += y as f32;
            all.push(f);
        }
        all.sort_by(|a, b| b.sure.total_cmp(&a.sure));
        let at: Vec<Frame> = all.iter().map(|f| [f.x, f.y, f.w, f.h]).collect();
        // whose frame the spot is in, or the nearest: what isn't seen is taken for the same kind
        let one = match faces::which(&at, px, &frames, 0.45) {
            Some(i) => all[i],
            None => {
                let f = faces::there(px, &frames, (w, h), 1.0);
                let whose = (0..frames.len())
                    .max_by(|a, b| {
                        let much = |i: &usize| faces::shared(&frames[*i], &f).0;
                        much(a).total_cmp(&much(b))
                    })
                    .map_or(Kind::Cat, |i| known[i].1);
                Found {
                    kind: whose,
                    x: f[0],
                    y: f[1],
                    w: f[2],
                    h: f[3],
                    sure: 0.0,
                }
            }
        };
        let now = [one.x, one.y, one.w, one.h];
        let other = frames
            .iter()
            .enumerate()
            .find_map(|(i, f)| Some((i, faces::without(f, &now)?)));
        let other = match other {
            Some((i, [x, y, w, h])) => {
                let f = Found {
                    kind: known[i].1,
                    x,
                    y,
                    w,
                    h,
                    sure: 0.0,
                };
                Some((i, self.pet(img, &f)?))
            }
            None => None,
        };
        Ok((self.pet(img, &one)?, other))
    }

    fn pet(&self, img: &RgbImage, f: &Found) -> Result<Face, String> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let part = imageops::crop_imm(img, f.x as u32, f.y as u32, f.w as u32, f.h as u32);
        Ok(Face {
            kind: f.kind,
            x: f.x / w,
            y: f.y / h,
            w: f.w / w,
            h: f.h / h,
            sure: f.sure,
            like: self.tell(&part.to_image()).map_err(|e| e.to_string())?,
        })
    }

    /// The cats and dogs of a photo (upright, `faces::LOOK` long at most).
    pub fn pets(&self, img: &RgbImage) -> Result<Vec<Face>, String> {
        let (w, h) = (img.width() as f32, img.height() as f32);
        let (rows, k) = look(&self.find, img).map_err(|e| e.to_string())?;
        let found = with_beside(read(&rows, k, (w, h), BESIDE));
        found.iter().map(|f| self.pet(img, f)).collect()
    }

    fn tell(&self, pet: &RgbImage) -> TractResult<Vec<f32>> {
        const MID: [f32; 3] = [0.485, 0.456, 0.406];
        const WIDE: [f32; 3] = [0.229, 0.224, 0.225];
        let small = imageops::resize(pet, TELL as u32, TELL as u32, FilterType::Triangle);
        let mut input = Tensor::zero::<f32>(&[1, 3, TELL, TELL])?;
        {
            let to = input.as_slice_mut::<f32>()?;
            for (x, y, p) in small.enumerate_pixels() {
                for c in 0..3 {
                    to[c * TELL * TELL + y as usize * TELL + x as usize] =
                        (f32::from(p[c]) / 255.0 - MID[c]) / WIDE[c];
                }
            }
        }
        let said = self.tell.run(tvec!(input.into()))?;
        // (the first row is about the whole picture)
        Ok(one_long(
            said[0].as_slice::<f32>()?[..Kind::Dog.long()].to_vec(),
        ))
    }
}

/// What it says about a picture (see `read`), and how much smaller it saw it.
pub(super) fn look(plan: &Plan, img: &RgbImage) -> TractResult<(Vec<f32>, f32)> {
    // (as big as fits, from the top left; the rest is grey, as it learned)
    let k = SIDE as f32 / img.width().max(img.height()) as f32;
    let side = |v: u32| ((v as f32 * k).round() as u32).clamp(1, SIDE as u32);
    let small = imageops::resize(
        img,
        side(img.width()),
        side(img.height()),
        FilterType::Triangle,
    );
    let mut input = Tensor::zero::<f32>(&[1, 3, SIDE, SIDE])?;
    {
        let to = input.as_slice_mut::<f32>()?;
        to.fill(114.0);
        for (x, y, p) in small.enumerate_pixels() {
            let at = y as usize * SIDE + x as usize;
            // (blue first)
            for c in 0..3 {
                to[c * SIDE * SIDE + at] = f32::from(p[2 - c]);
            }
        }
    }
    let said = plan.run(tvec!(input.into()))?;
    Ok((said[0].as_slice::<f32>()?.to_vec(), k))
}

/// What the model said, a row for every spot of three grids: where, how sure it's anything, and
/// how much it's each of 80 things.
fn read(rows: &[f32], k: f32, (w, h): (f32, f32), least: f32) -> Vec<Found> {
    const LONG: usize = 85;
    const CAT: usize = 5 + 15;
    const DOG: usize = 5 + 16;
    let mut out = Vec::new();
    let mut at = 0;
    for step in [8usize, 16, 32] {
        let wide = SIDE / step;
        let s = step as f32;
        for i in 0..wide * wide {
            let Some(r) = rows.get(at..at + LONG) else {
                return out;
            };
            at += LONG;
            let (kind, much) = if r[CAT] > r[DOG] {
                (Kind::Cat, r[CAT])
            } else {
                (Kind::Dog, r[DOG])
            };
            let sure = r[4] * much;
            // (a bear, a sheep or a cushion that's only a little like one isn't one)
            if sure < least || r[5..].iter().any(|v| *v > much) {
                continue;
            }
            let (cx, cy) = (
                (r[0] + (i % wide) as f32) * s / k,
                (r[1] + (i / wide) as f32) * s / k,
            );
            let (fw, fh) = (r[2].exp() * s / k, r[3].exp() * s / k);
            let (x, y) = (
                (cx - fw / 2.0).clamp(0.0, w - 1.0),
                (cy - fh / 2.0).clamp(0.0, h - 1.0),
            );
            out.push(Found {
                kind,
                x,
                y,
                w: (cx + fw / 2.0).min(w) - x,
                h: (cy + fh / 2.0).min(h) - y,
                sure,
            });
        }
    }
    out
}

/// Many boxes for one animal: only the surest.
fn one_each(mut all: Vec<Found>) -> Vec<Found> {
    all.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut out: Vec<Found> = Vec::new();
    for f in all {
        let same = out.iter().any(|o| {
            let w = (f.x + f.w).min(o.x + o.w) - f.x.max(o.x);
            let h = (f.y + f.h).min(o.y + o.h) - f.y.max(o.y);
            let both = w.max(0.0) * h.max(0.0);
            both / (f.w * f.h + o.w * o.h - both) > 0.45
        });
        if !same {
            out.push(f);
        }
    }
    out
}

/// Those it's sure of, and those beside them.
fn with_beside(all: Vec<Found>) -> Vec<Found> {
    let (sure, mut less): (Vec<Found>, _) = all.into_iter().partition(|f| f.sure >= f.kind.sure());
    let big = |f: &Found| f.w.min(f.h) >= LEAST;
    let mut out = one_each(sure);
    out.retain(big);
    less.retain(big);
    less.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let at = |v: &[Found]| -> Vec<Frame> { v.iter().map(|f| [f.x, f.y, f.w, f.h]).collect() };
    // (less than for faces: the back half of a dog, or its tail, looks a bit like a dog as well)
    let more = beside(&at(&out), &at(&less), 0.45, 0.4);
    out.extend(more.into_iter().map(|i| less[i]));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_become_boxes_in_the_photo() {
        let mut rows = vec![0.0f32; 3549 * 85];
        // the middle grid's spot 3, 2: a dog 64 by 32, seen twice; and a cat that's more a bear
        let at = |n: usize| (52 * 52 + n) * 85;
        for (n, sure) in [(2 * 26 + 3, 0.9), (2 * 26 + 4, 0.8)] {
            let r = &mut rows[at(n)..at(n) + 85];
            r[0] = if n == 55 { 0.5 } else { -0.5 };
            r[1] = 0.5;
            r[2] = 4f32.ln();
            r[3] = 2f32.ln();
            r[4] = 1.0;
            r[5 + 16] = sure;
        }
        let r = &mut rows[at(400)..at(400) + 85];
        (r[4], r[5 + 15], r[5 + 21]) = (1.0, 0.7, 0.8);
        let found = one_each(read(&rows, 0.5, (1280.0, 960.0), BESIDE));
        assert_eq!(found.len(), 1);
        let f = found[0];
        assert_eq!((f.kind, f.sure), (Kind::Dog, 0.9));
        // (3.5 · 16 / 0.5 = 112, less half of 128; and it stays inside the photo)
        assert!((f.x - 48.0).abs() < 0.1 && (f.w - 128.0).abs() < 0.1);
        assert!((f.y - 48.0).abs() < 0.1 && (f.h - 64.0).abs() < 0.1);
    }

    #[test]
    fn only_a_curve_is_made_straight() {
        use tract_onnx::pb::{AttributeProto, GraphProto, NodeProto};
        let node = |mode: &[u8]| NodeProto {
            op_type: "Resize".into(),
            attribute: vec![AttributeProto {
                name: "mode".into(),
                s: mode.to_vec(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut m = ModelProto {
            graph: Some(GraphProto {
                node: vec![node(b"nearest"), node(b"cubic")],
                ..Default::default()
            }),
            ..Default::default()
        };
        ready(&mut m);
        let modes: Vec<_> = m
            .graph
            .unwrap()
            .node
            .iter()
            .map(|n| n.attribute[0].s.clone())
            .collect();
        assert_eq!(modes, [b"nearest".to_vec(), b"linear".to_vec()]);
    }

    #[test]
    fn pets_in_a_pile_are_counted_one_by_one() {
        let f = |kind, x: f32, sure| Found {
            kind,
            x,
            y: 200.0,
            w: 300.0,
            h: 250.0,
            sure,
        };
        let found = |all: &[Found]| -> Vec<(Kind, f32)> {
            let all = with_beside(all.to_vec());
            all.iter().map(|f| (f.kind, f.x)).collect()
        };
        let (cat, dog) = (Kind::Cat, Kind::Dog);
        let pile = [f(cat, 100.0, 0.8), f(dog, 320.0, 0.35), f(cat, 330.0, 0.32)];
        // (a cat and a dog in the same place are one, whichever it's surer of)
        assert_eq!(found(&pile), [(cat, 100.0), (dog, 320.0)]);
        // alone it's a cushion; and the same cat isn't two
        assert!(found(&pile[1..]).is_empty());
        assert_eq!(found(&[pile[0], f(cat, 150.0, 0.45)]), [(cat, 100.0)]);
        assert_eq!(found(&[pile[0], f(dog, 700.0, 0.45)]), [(cat, 100.0)]);
        // nor is its back half another one
        assert_eq!(found(&[pile[0], f(cat, 250.0, 0.45)]), [(cat, 100.0)]);
    }

    /// Every cat and dog in the photos listed in `DDP_LIST`, into `DDP_OUT` (as
    /// `faces::numbers_of_a_list`): for measuring, on public photos.
    #[test]
    #[ignore = "needs the models and a list of photos"]
    fn numbers_of_a_list() {
        use std::io::Write;
        let var = |k: &str| std::path::PathBuf::from(std::env::var_os(k).unwrap());
        let list = std::fs::read_to_string(var("DDP_LIST")).unwrap();
        let list: Vec<&str> = list.lines().collect();
        let whole = std::env::var_os("DDP_WHOLE").is_some();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let out = std::sync::Mutex::new(std::fs::File::create(var("DDP_OUT")).unwrap());
        let f = Finder::open(&var("DDP_PETS")).unwrap();
        let began = std::time::Instant::now();
        std::thread::scope(|s| {
            for _ in 0..5 {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(p) = list.get(i) else { break };
                        let img = image::open(p).unwrap().to_rgb8();
                        let found = if whole {
                            // (the photo is the animal already)
                            let like = f.tell(&img).unwrap();
                            vec![Face {
                                kind: Kind::Dog,
                                x: 0.0,
                                y: 0.0,
                                w: 1.0,
                                h: 1.0,
                                sure: 1.0,
                                like,
                            }]
                        } else {
                            f.pets(&img).unwrap()
                        };
                        for a in found {
                            let at = [a.x, a.y, a.w, a.h, a.sure].map(|v| v.to_string());
                            let like: Vec<String> = a.like.iter().map(f32::to_string).collect();
                            let mut out = out.lock().unwrap();
                            writeln!(
                                out,
                                "{i} {} {} {}",
                                a.kind as i64,
                                at.join(" "),
                                like.join(" ")
                            )
                            .unwrap();
                        }
                    }
                });
            }
        });
        println!("{:?} for {}", began.elapsed(), list.len());
    }
}
