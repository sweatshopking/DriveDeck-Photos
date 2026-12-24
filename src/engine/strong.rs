// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! A stronger eraser, for big things: Moebius, by Kangsheng Duan, Ziyang Xu and others (HUST and
//! VIVO AI Lab, 2026; HUSTVL License 1.0). Where LaMa goes on with what's around, this one knows what
//! places look like and draws what could have been there, in 13 steps from noise. It takes as many times
//! longer. On the processor, so that it needs no graphics card, and none of its memory.
//!
//! Three parts, as Simon Willison made them into ONNX: one makes the picture small (64 by 64, with
//! four numbers for each), one says what's noise in that, and one makes it a picture again.

use drivedeck_core::tr;
use image::{GrayImage, Rgb, RgbImage};
use std::path::Path;
use tract_cores::multithread::{Executor, multithread_tract_scope};
use tract_fill::prelude::*;

use super::fetch::File;

pub const NAME: &str = "moebius";
pub const FILES: [File; 3] = [
    File {
        name: "moebius-small.onnx",
        link: "https://huggingface.co/simonw/Moebius-ONNX/resolve/5bf1ef5d2861ec01a727183a3f95dc64f352120e/vae_encoder.onnx",
        sum: "b8b81d41e757222a0707665ba9d826703987855e5bed056036b90b988968042f",
        size: 136_757_093,
    },
    File {
        name: "moebius.onnx",
        link: "https://huggingface.co/simonw/Moebius-ONNX/resolve/5bf1ef5d2861ec01a727183a3f95dc64f352120e/unet.onnx",
        sum: "e3f90f52f72378339b990459fadb29a68d3c7b5c6851545ba42774f489160b08",
        size: 906_698_976,
    },
    File {
        name: "moebius-picture.onnx",
        link: "https://huggingface.co/simonw/Moebius-ONNX/resolve/5bf1ef5d2861ec01a727183a3f95dc64f352120e/vae_decoder.onnx",
        sum: "d90ef0b7f6c8c8b7234459c8b449d70be0033bf1576c842e8b9991baf3934280",
        size: 198_078_671,
    },
];

const SIDE: usize = 512;
/// The small picture's side.
const S: usize = 64;
/// How much the small picture's numbers are scaled: this model's own, not the usual one.
const SCALE: f32 = 0.13025;
const STEPS: usize = 14;
/// How much it's to be what belongs there rather than anything at all. (Its makers use 2; at 4.5
/// it invents fewer things where something was erased, says the one who made a phone app of it.)
const SURE: f32 = 4.5;

type Small = tract_ndarray::Array4<f32>;

/// One of the three. Each is there only while it's needed: together they'd take 3 GB of memory.
struct Part {
    plan: Arc<TypedRunnableModel>,
    cores: Executor,
}

impl Part {
    fn open(dir: &Path, n: usize, takes: &[TypedFact]) -> Result<Self, String> {
        let plan = || -> TractResult<_> {
            let mut m = tract_fill::onnx().model_for_path(dir.join(FILES[n].name))?;
            for (i, t) in takes.iter().enumerate() {
                m = m.with_input_fact(i, t.clone().into())?;
            }
            m.into_optimized()?.into_runnable()
        };
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        Ok(Self {
            plan: plan().map_err(|e| tr!("The files can't be used: {}", e))?,
            cores: Executor::multithread(cores.min(16)),
        })
    }

    fn run(&self, of: TVec<TValue>) -> Option<Small> {
        let out = multithread_tract_scope(self.cores.clone(), || self.plan.run(of)).ok()?;
        let out = out.first()?.to_plain_array_view::<f32>().ok()?;
        let out = out.to_owned().into_dimensionality().ok()?;
        (!out.iter().any(|v: &f32| !v.is_finite())).then_some(out)
    }
}

/// What fills the hole (anything but black) in `img`; all three are 512 each way. `first`: the same
/// picture as the other eraser filled it. A faint trace of that is under the noise it begins with, or
/// it wouldn't know how light it is there. `far`: 0 to nearly 1 (what comes
/// after this takes a while too), and it says whether to go on. `Ok(None)`: it had no answer, or wasn't to go on.
pub fn fill(
    dir: &Path,
    img: &RgbImage,
    first: &RgbImage,
    hole: &GrayImage,
    seed: u64,
    far: &(dyn Fn(f32) -> bool + Sync),
) -> Result<Option<RgbImage>, String> {
    // (the parts before and after the steps are about as long as one of them each)
    let all = (STEPS + 2) as f32;
    let (around, first) = {
        let small = Part::open(dir, 0, &[f32::fact([1, 3, SIDE, SIDE])])?;
        // (-1 to 1, and grey where the hole is)
        let of = |img: &RgbImage, holes: bool| {
            let of = Small::from_shape_fn((1, 3, SIDE, SIDE), |(_, c, y, x)| {
                let (x, y) = (x as u32, y as u32);
                if holes && hole.get_pixel(x, y)[0] > 0 {
                    return 0.0;
                }
                f32::from(img.get_pixel(x, y)[c]) / 127.5 - 1.0
            });
            let out = small.run(tvec!(Tensor::from(of).into()))?;
            // (it says how sure it is, too, in the other four)
            (out.shape() == [1, 8, S, S]).then(|| {
                Small::from_shape_fn((1, 4, S, S), |(_, c, y, x)| out[[0, c, y, x]] * SCALE)
            })
        };
        (of(img, true), of(first, false))
    };
    let (Some(around), Some(first)) = (around, first) else {
        return Ok(None);
    };
    if !far(1.0 / all) {
        return Ok(None);
    }
    let made = {
        let takes = [f32::fact([2, 9, S, S]), i64::fact([2]), i64::fact([2, 10])];
        let step = Part::open(dir, 1, &takes)?;
        // (what it's asked for, in its own words: the second row is what belongs there, the first anything)
        let words = tract_ndarray::Array2::from_shape_fn((2, 10), |(r, c)| {
            (if r == 0 { c + 10 } else { c }) as i64
        });
        let words: TValue = Tensor::from(words).into();
        let noise = |now: &Small, t: usize| {
            let k = (SIDE / S) as u32;
            let of = Small::from_shape_fn((2, 9, S, S), |(_, c, y, x)| match c {
                0..4 => now[[0, c, y, x]],
                4 => f32::from(u8::from(hole.get_pixel(x as u32 * k, y as u32 * k)[0] > 0)),
                _ => around[[0, c - 5, y, x]],
            });
            let when = Tensor::from(tract_ndarray::arr1(&[t as i64; 2]));
            let both = step.run(tvec!(Tensor::from(of).into(), when.into(), words.clone()))?;
            (both.shape() == [2, 4, S, S]).then(|| {
                Small::from_shape_fn((1, 4, S, S), |(_, c, y, x)| {
                    let (any, fits) = (both[[0, c, y, x]], both[[1, c, y, x]]);
                    any + SURE * (fits - any)
                })
            })
        };
        let mut done = 0;
        steps(under(&first, start(seed)), |now, t| {
            let n = noise(now, t);
            done += 1;
            n.filter(|_| far((done + 1) as f32 / all))
        })
    };
    let Some(made) = made else { return Ok(None) };
    let picture = Part::open(dir, 2, &[f32::fact([1, 4, S, S])])?;
    let out = picture.run(tvec!(Tensor::from(made.mapv(|v| v / SCALE)).into()));
    let Some(out) = out.filter(|o| o.shape() == [1, 3, SIDE, SIDE]) else {
        return Ok(None);
    };
    if !far((STEPS + 1) as f32 / all) {
        return Ok(None);
    }
    Ok(Some(RgbImage::from_fn(SIDE as u32, SIDE as u32, |x, y| {
        Rgb([0, 1, 2].map(|c| {
            let v = out[[0, c, y as usize, x as usize]];
            ((v.clamp(-1.0, 1.0) + 1.0) * 127.5 + 0.5) as u8
        }))
    })))
}

/// Noise to begin with: another each time, so that trying again gives something else.
fn start(seed: u64) -> Small {
    let mut s = seed | 1;
    let mut chance = || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        ((s >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    };
    // (Box and Muller's way from even chance to a bell curve)
    let mut bell = || {
        let far = (-2.0 * chance().ln()).sqrt();
        (far * (std::f64::consts::TAU * chance()).cos()) as f32
    };
    for _ in 0..8 {
        bell();
    }
    let all = [(); 4].map(|()| 0.0357 * bell());
    Small::from_shape_fn((1, 4, S, S), |(_, c, _, _)| bell() + all[c])
}

/// How much of the picture there is among the noise, for each of the 1000 steps it learned with.
fn clear() -> Vec<f64> {
    let (a, b) = (0.00085f64.sqrt(), 0.012f64.sqrt());
    let mut left = 1.0;
    (0..1000)
        .map(|i| {
            left *= 1.0 - (a + (b - a) * f64::from(i) / 999.0).powi(2);
            left
        })
        .collect()
}

/// Which of the 1000 steps are taken. (The very first is left out, as its makers do.)
fn taken() -> Vec<usize> {
    (0..STEPS - 1).rev().map(|i| i * (1000 / STEPS)).collect()
}

/// As much of the picture under the noise as there is at the first step.
fn under(picture: &Small, mut noise: Small) -> Small {
    let is = clear()[taken()[0]];
    let (a, b) = (is.sqrt() as f32, (1.0 - is).sqrt() as f32);
    noise.zip_mut_with(picture, |n, p| *n = a * p + b * *n);
    noise
}

/// From noise to picture (DDIM: Song, Meng and Ermon, 2020). `noise` says what's noise, at one of
/// the 1000 steps; when it says nothing, there's no picture.
fn steps(mut now: Small, mut noise: impl FnMut(&Small, usize) -> Option<Small>) -> Option<Small> {
    let clear = clear();
    let all = taken();
    for (i, t) in all.iter().enumerate() {
        let n = noise(&now, *t)?;
        let (is, next) = (clear[*t], all.get(i + 1).map_or(1.0, |t| clear[*t]));
        let (a, b) = (is.sqrt() as f32, (1.0 - is).sqrt() as f32);
        let (c, d) = (next.sqrt() as f32, (1.0 - next).sqrt() as f32);
        now.zip_mut_with(&n, |v, n| *v = c * (*v - b * n) / a + d * n);
    }
    Some(now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Luma;

    #[test]
    fn it_begins_with_even_noise_and_another_each_time() {
        let a = start(1);
        let n = a.len() as f32;
        let mean = a.sum() / n;
        let wide = (a.mapv(|v| (v - mean).powi(2)).sum() / n).sqrt();
        assert!(
            mean.abs() < 0.06 && (wide - 1.0).abs() < 0.03,
            "{mean} {wide}"
        );
        assert_eq!(a, start(1));
        assert_ne!(a, start(3));
    }

    #[test]
    fn who_knows_the_noise_gets_the_picture() {
        // (somebody who always knows exactly what's noise and what isn't)
        let picture = Small::from_shape_fn((1, 4, S, S), |(_, c, y, x)| {
            (x as f32 / 9.0).sin() + c as f32 * 0.2 - y as f32 / 64.0
        });
        let clear = clear();
        let mut asked = Vec::new();
        let out = steps(start(5), |now, t| {
            asked.push(t);
            let (a, b) = (clear[t].sqrt() as f32, (1.0 - clear[t]).sqrt() as f32);
            let mut n = now.clone();
            n.zip_mut_with(&picture, |v, p| *v = (*v - a * p) / b.max(1e-6));
            Some(n)
        })
        .unwrap();
        assert_eq!(
            (asked.len(), asked[0], *asked.last().unwrap()),
            (13, 852, 0)
        );
        let far = out.iter().zip(&picture).map(|(a, b)| (a - b).abs());
        assert!(far.fold(0.0, f32::max) < 1e-3);
        assert_eq!(steps(start(5), |_, _| None), None);
        // (what's under the noise to begin with: a little)
        let begun = under(&picture, start(5));
        let much = (&begun * &picture).sum() / (&picture * &picture).sum();
        assert!((0.02..0.3).contains(&much), "{much}");
    }

    #[test]
    fn the_files_are_whole_and_from_one_place() {
        for f in &FILES {
            assert!(
                f.link
                    .starts_with("https://huggingface.co/simonw/Moebius-ONNX/resolve/5bf1ef5d")
            );
            assert!(f.sum.len() == 64 && f.sum.bytes().all(|b| b.is_ascii_hexdigit()));
        }
        assert_eq!(FILES.iter().map(|f| f.size / 1_000_000).sum::<u64>(), 1240);
    }

    /// DDP_STRONG: a folder with the three files (or some that are put together the same way).
    #[test]
    #[ignore = "needs 1.2 GB of files"]
    fn runs_from_end_to_end() {
        let dir = std::path::PathBuf::from(std::env::var_os("DDP_STRONG").unwrap());
        let img = RgbImage::from_fn(512, 512, |x, y| Rgb([x as u8, y as u8, 90]));
        let hole = GrayImage::from_fn(512, 512, |x, y| {
            Luma([if (180..330).contains(&x) && y > 200 {
                255
            } else {
                0
            }])
        });
        let t = std::time::Instant::now();
        let seen = std::sync::Mutex::new(Vec::new());
        let out = fill(&dir, &img, &img, &hole, 7, &|v| {
            seen.lock().unwrap().push(v);
            true
        });
        println!("{:?}", t.elapsed());
        out.unwrap()
            .unwrap()
            .save(std::env::temp_dir().join("strong.png"))
            .unwrap();
        let seen = seen.into_inner().unwrap();
        assert!(
            seen.len() == 15 && seen.is_sorted() && seen[14] < 1.0,
            "{seen:?}"
        );
        // and it stops when it's told to
        let out = fill(&dir, &img, &img, &hole, 7, &|v| v < 0.2);
        assert!(out.unwrap().is_none());
    }
}
