// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Blurs what's behind the one a photo is about. Who or what that is, BiRefNet lite says (by Peng
//! Zheng and others, MIT; made for 512 by 512 by Studio Ludens), on the processor. The edges are
//! plain counting on the photo as big as it is (a guided filter), and the blur is made of the background
//! alone: nothing of the one in front glows around it.

use drivedeck_core::tr;
use image::{GrayImage, Luma, RgbImage, RgbaImage};
use std::path::Path;
use std::sync::Arc;
use tract_cores::multithread::{Executor, multithread_tract_scope};
use tract_fill::pb;
use tract_fill::prelude::*;

use super::fetch::File;
use super::sky::{blurred, byte, linear};

pub const FILE: File = File {
    name: "birefnet-lite-512.onnx",
    link: "https://huggingface.co/studioludens/birefnet-lite-512/resolve/962e67969ec6acec9c19fab76acee4f5e22e990c/onnx/model_fp16.onnx",
    sum: "eff9216bb2f9d3f023d9c2b7196845a7485739ab1f231593633e4d2344ffc516",
    size: 98_484_532,
};

const SIDE: u32 = 512;
/// The longer side of what the edges and the blur are worked out on.
const WORK: u32 = 1280;
/// The most blur there is, as a part of the longer side.
const MOST: f32 = 0.02;

/// Who or what is in front: 255 all of it, `SIDE` each way, whatever the photo's shape.
#[derive(Clone, Debug, PartialEq)]
pub struct Front(GrayImage);

/// A blurred background, as a step of an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Blur {
    pub front: Arc<Front>,
    /// 0 to 1.
    pub much: f32,
}

/// Half-precision numbers are 10 in these files, usual ones 1: a processor is quick with those.
fn widen(t: &mut pb::TensorProto) {
    if t.data_type != 10 {
        return;
    }
    if t.raw_data.is_empty() {
        t.float_data = (t.int32_data.drain(..))
            .map(|i| f16::from_bits(i as u16).to_f32())
            .collect();
    } else {
        let all = t.raw_data.as_chunks::<2>().0.iter();
        t.raw_data = all
            .flat_map(|b| f16::from_le_bytes(*b).to_f32().to_le_bytes())
            .collect();
    }
    t.data_type = 1;
}

/// Looks for it: a quarter of a minute, half of that to get ready. `Ok(None)`: nothing stands out. It takes
/// 2 GB of memory meanwhile, and keeps none of it.
pub fn find(dir: &Path, img: &RgbImage) -> Result<Option<Front>, String> {
    let plan = || -> TractResult<_> {
        let onnx = tract_fill::onnx().with_ignore_output_shapes(true);
        let mut how = onnx.proto_model_for_path(dir.join(FILE.name))?;
        for g in how.graph.iter_mut() {
            // (its own notes about sizes still say half)
            g.value_info.clear();
            g.initializer.iter_mut().for_each(widen);
            for n in &mut g.node {
                let cast = n.op_type == "Cast";
                for a in &mut n.attribute {
                    if cast && a.name == "to" && a.i == 10 {
                        a.i = 1;
                    }
                    a.t.iter_mut().for_each(widen);
                }
            }
        }
        let side = SIDE as usize;
        onnx.model_for_proto_model(&how)?
            .with_input_fact(0, f32::fact([1, 3, side, side]).into())?
            .into_optimized()?
            .into_runnable()
    };
    let plan = plan().map_err(|e| tr!("The files can't be used: {}", e))?;
    const MID: [f32; 3] = [0.485, 0.456, 0.406];
    const WIDE: [f32; 3] = [0.229, 0.224, 0.225];
    let small = image::imageops::resize(img, SIDE, SIDE, image::imageops::FilterType::Triangle);
    let side = SIDE as usize;
    let of = tract_ndarray::Array4::from_shape_fn((1, 3, side, side), |(_, c, y, x)| {
        let v = f32::from(small.get_pixel(x as u32, y as u32)[c]) / 255.0;
        (v - MID[c]) / WIDE[c]
    });
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    let out = multithread_tract_scope(Executor::multithread(cores.min(16)), || {
        plan.run(tvec!(Tensor::from(of).into()))
    })
    .map_err(|e| tr!("The files can't be used: {}", e))?;
    let seen = out.last().and_then(|o| {
        let o = o.to_plain_array_view::<f32>().ok()?;
        let all: Vec<f32> = o.iter().copied().collect();
        (all.len() == side * side && all.iter().all(|v| v.is_finite())).then_some(all)
    });
    let Some(seen) = seen else { return Ok(None) };
    let map = GrayImage::from_fn(SIDE, SIDE, |x, y| {
        let v = seen[y as usize * side + x as usize];
        Luma([(255.0 / (1.0 + (-v).exp())).round() as u8])
    });
    Ok(Front::sure(map))
}

impl Front {
    /// Nothing, or next to nothing behind it: there's nothing to do.
    fn sure(map: GrayImage) -> Option<Self> {
        let n = map.pixels().filter(|p| p[0] > 127).count();
        let all = (SIDE * SIDE) as usize;
        (n > all / 250 && n < all / 50 * 49).then_some(Self(map))
    }

    /// `plainly`: for a photo's HDR layer, which has no edges to go by.
    pub fn lay(&self, img: &mut RgbaImage, much: f32, plainly: bool) {
        let (w, h) = img.dimensions();
        if w < 8 || h < 8 || much < 0.005 {
            return;
        }
        let k = (WORK as f32 / w.max(h) as f32).min(1.0);
        let side = |v: u32| ((v as f32 * k).round() as u32).max(4);
        let (sw, sh) = (side(w), side(h));
        let small = image::imageops::thumbnail(&*img, sw, sh);
        let (uw, uh) = (sw as usize, sh as usize);
        let map = image::imageops::resize(&self.0, sw, sh, image::imageops::FilterType::Triangle);
        let map: Vec<f32> = map.pixels().map(|p| f32::from(p[0]) / 255.0).collect();

        // how much of each pixel is in front, as a rule of how light it is: fine hair goes by that
        let grey = |p: &[u8]| {
            (0.299 * f32::from(p[0]) + 0.587 * f32::from(p[1]) + 0.114 * f32::from(p[2])) / 255.0
        };
        let g: Vec<f32> = small.pixels().map(|p| grey(&p.0)).collect();
        let (slope, base) = if plainly {
            (vec![0.0; map.len()], map.clone())
        } else {
            let r = (sw.max(sh) / 200).max(2) as usize;
            let soft = |v: Vec<f32>| blurred(v, uw, uh, r);
            let by = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(a, b)| a * b).collect();
            let (mg, mm) = (soft(g.clone()), soft(map.clone()));
            let (gg, gm) = (soft(by(&g, &g)), soft(by(&g, &map)));
            let slope: Vec<f32> = (0..g.len())
                .map(|i| (gm[i] - mg[i] * mm[i]) / (gg[i] - mg[i] * mg[i] + 1e-3))
                .collect();
            let base = (0..g.len()).map(|i| mm[i] - slope[i] * mg[i]).collect();
            (soft(slope), soft(base))
        };

        // the background alone, blurred: each pixel counts as much as it isn't in front
        let lin = linear();
        // (a little around the one in front is still of their colour)
        let near = blurred(map.clone(), uw, uh, 2);
        let back: Vec<f32> = near
            .iter()
            .map(|m| (1.0 - m * 1.6).clamp(0.0, 1.0))
            .collect();
        let far = (much.clamp(0.0, 1.0).powf(1.4) * MOST * sw.max(sh) as f32).max(1.0);
        let wide = |v: Vec<f32>| {
            // (three times the mean is as good as round)
            (0..3).fold(v, |v, _| blurred(v, uw, uh, far.round() as usize))
        };
        let mut four: Vec<Vec<f32>> = Vec::with_capacity(4);
        std::thread::scope(|s| {
            let (small, back, wide) = (&small, &back, &wide);
            let all: Vec<_> = (0..4)
                .map(|c| {
                    s.spawn(move || {
                        let of = small.pixels().zip(back).map(|(p, b)| match c {
                            3 => *b + 1e-5,
                            _ => lin[usize::from(p[c])] * (*b + 1e-5),
                        });
                        wide(of.collect())
                    })
                })
                .collect();
            four.extend(all.into_iter().filter_map(|t| t.join().ok()));
        });
        if four.len() < 4 {
            return;
        }

        let (kx, ky) = (sw as f32 / w as f32, sh as f32 / h as f32);
        // (the first of it goes quickly from sharp to blurred, without a jump)
        let on = (much / 0.06).min(1.0);
        super::edit::in_rows(img, |y, row| {
            let fy = ((y as f32 + 0.5) * ky - 0.5).clamp(0.0, (sh - 1) as f32);
            let (y0, ty) = (fy as usize, fy.fract());
            let y1 = (y0 + 1).min(uh - 1);
            for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                let fx = ((x as f32 + 0.5) * kx - 0.5).clamp(0.0, (sw - 1) as f32);
                let (x0, tx) = (fx as usize, fx.fract());
                let x1 = (x0 + 1).min(uw - 1);
                let at = |v: &[f32]| {
                    (v[y0 * uw + x0] * (1.0 - tx) + v[y0 * uw + x1] * tx) * (1.0 - ty)
                        + (v[y1 * uw + x0] * (1.0 - tx) + v[y1 * uw + x1] * tx) * ty
                };
                let a = at(&slope) * grey(px) + at(&base);
                // (nearly none is none, and nearly all is all)
                let b = (1.0 - ((a - 0.06) / 0.88).clamp(0.0, 1.0)) * on;
                if b <= 0.002 {
                    continue;
                }
                let n = at(&four[3]);
                for c in 0..3 {
                    let own = lin[usize::from(px[c])];
                    px[c] = byte(own + (at(&four[c]) / n - own) * b);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// A red disc before black and white stripes.
    fn scene(w: u32, h: u32) -> (RgbaImage, Front) {
        let inside = |u: f32, v: f32| (u - 0.5).hypot(v - 0.5) < 0.25;
        let img = RgbaImage::from_fn(w, h, |x, y| {
            if inside(x as f32 / w as f32, y as f32 / h as f32) {
                Rgba([220, 30, 30, 255])
            } else if x / 8 % 2 == 0 {
                Rgba([240, 240, 240, 255])
            } else {
                Rgba([10, 10, 10, 255])
            }
        });
        let map = GrayImage::from_fn(SIDE, SIDE, |x, y| {
            let on = inside(x as f32 / SIDE as f32, y as f32 / SIDE as f32);
            Luma([if on { 255 } else { 0 }])
        });
        (img, Front::sure(map).unwrap())
    }

    #[test]
    fn only_what_is_behind_is_blurred() {
        for (w, h) in [(640, 480), (3000, 2000)] {
            let (was, front) = scene(w, h);
            let mut img = was.clone();
            front.lay(&mut img, 0.0, false);
            assert_eq!(img, was);
            front.lay(&mut img, 1.0, false);
            assert_eq!(img.get_pixel(w / 2, h / 2), was.get_pixel(w / 2, h / 2));
            // the stripes are one grey, with no red of the disc in it, right up to it
            for x in [20, 28, w / 8, w / 2 - w / 4 - w / 50] {
                let Rgba([r, g, b, a]) = *img.get_pixel(x, h / 2);
                assert!(
                    r.abs_diff(g) < 12 && g.abs_diff(b) < 4,
                    "{w} {x}: {r} {g} {b}"
                );
                assert!((120..230).contains(&g) && a == 255, "{w} {x}: {g}");
            }
        }
    }

    #[test]
    fn nothing_in_front_is_nothing_to_do() {
        let all = |v: u8| GrayImage::from_pixel(SIDE, SIDE, Luma([v]));
        assert!(Front::sure(all(0)).is_none() && Front::sure(all(255)).is_none());
    }

    /// DDP_MODELS: the folder with the file (fetched there when it isn't); DDP_PHOTOS: photos;
    /// DDP_OUT: where the blurred ones go.
    #[test]
    #[ignore = "needs 98 MB of files"]
    fn finds_who_is_in_front() {
        let dir = |n: &str| std::path::PathBuf::from(std::env::var(n).unwrap());
        let (models, out) = (dir("DDP_MODELS"), dir("DDP_OUT"));
        crate::engine::fetch::fetch(&models, &[FILE], "a test", &mut |_| true).unwrap();
        for p in std::env::var("DDP_PHOTOS")
            .unwrap()
            .split(',')
            .map(Path::new)
        {
            let img = image::open(p).unwrap();
            let t = std::time::Instant::now();
            let front = find(&models, &img.to_rgb8()).unwrap();
            println!("{p:?}: {} {:?}", front.is_some(), t.elapsed());
            if let Some(f) = front {
                let mut img = img.into_rgba8();
                let t = std::time::Instant::now();
                f.lay(&mut img, 0.6, false);
                println!("laid in {:?}", t.elapsed());
                let name = p.with_extension("png");
                img.save(out.join(name.file_name().unwrap())).unwrap();
            }
        }
    }
}
