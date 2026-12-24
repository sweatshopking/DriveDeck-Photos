// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Reads the words in a photo: a sign, a receipt, a screenshot. One model finds the lines (and
//! engine/lines.rs makes boxes of what it says), another reads each: PP-OCRv6 small by PaddlePaddle
//! (Apache 2.0), which knows Latin letters, Chinese, and Japanese. A line it isn't sure of is also given
//! to two smaller ones, for Cyrillic and Korean, and the surest answer counts. All on this PC.
//! (Of the words on 12 real receipts, it found 98 %; its smaller sister and the one before it 94 and
//! 95 %. Measured 2026-12-24.)

use drivedeck_core::tr;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use image::RgbImage;
use tract_fill::prelude::*;

use super::fetch::{self, File};
use super::lines::{self, Spot};

/// Raised when photos have to be read again.
pub const VERSION: u32 = 1;

const FIND: File = File {
    name: "read-find-1.onnx",
    link: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx",
    sum: "d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e",
    size: 9_880_512,
};

/// One that reads, and the letters it knows (assets/models, packed: one on a line).
struct Kind {
    file: File,
    letters: &'static [u8],
}

const READ: [Kind; 3] = [
    Kind {
        file: File {
            name: "read-1.onnx",
            link: "https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx",
            sum: "5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634",
            size: 21_159_378,
        },
        letters: include_bytes!("../../assets/models/letters.gz"),
    },
    Kind {
        file: File {
            name: "read-cyrillic-1.onnx",
            link: "https://github.com/GreatV/oar-ocr/releases/download/v0.3.0/cyrillic_pp-ocrv5_mobile_rec.onnx",
            sum: "a18d96d7c8d73d90f2ed056549caa1de3a8e6cb744cccba16cd593ea8cd2d569",
            size: 8_076_390,
        },
        letters: include_bytes!("../../assets/models/letters-cyrillic.gz"),
    },
    Kind {
        file: File {
            name: "read-korean-1.onnx",
            link: "https://github.com/GreatV/oar-ocr/releases/download/v0.3.0/korean_pp-ocrv5_mobile_rec.onnx",
            sum: "2d7ed96308065a86103325d22af07a88c4d06afc009f21602a4882342c0cc054",
            size: 13_446_374,
        },
        letters: include_bytes!("../../assets/models/letters-korean.gz"),
    },
];

fn files() -> impl Iterator<Item = &'static File> {
    std::iter::once(&FIND).chain(READ.iter().map(|k| &k.file))
}

pub fn ready(dir: &Path) -> bool {
    files().all(|f| fetch::has(dir, f))
}

/// Fetches them (52 MB, once). `far`: 0 to 1; it says whether to go on.
pub fn get(dir: &Path, far: &mut dyn FnMut(f32) -> bool) -> Result<(), String> {
    let all: Vec<&File> = files().collect();
    fetch::fetch(dir, &all, &tr!("the search"), far)
}

/// All of it, off the disk.
pub fn forget(dir: &Path) {
    for f in files() {
        let _ = std::fs::remove_file(dir.join(f.name));
    }
}

type No = Box<dyn std::error::Error + Send + Sync>;
type Plan = Arc<TypedRunnableModel>;

/// A model, made ready for each size of picture when that's first needed.
struct Model {
    raw: InferenceModel,
    ready: Mutex<HashMap<(usize, usize), Plan>>,
}

impl Model {
    fn open(file: &Path) -> Result<Self, No> {
        let onnx = tract_fill::onnx().with_ignore_output_shapes(true);
        let mut m = onnx.proto_model_for_path(file)?;
        // (its own notes about sizes are for any number of pictures at once, and get in the way)
        m.graph.as_mut().ok_or("nothing in it")?.value_info.clear();
        let raw = onnx.model_for_proto_model(&m)?;
        Ok(Self {
            raw,
            ready: Mutex::default(),
        })
    }

    /// What it says of a picture: three colours, `high` by `wide`.
    fn run(&self, picture: Vec<f32>, high: usize, wide: usize) -> Result<Arc<Tensor>, No> {
        let plan = {
            let mut all = self.ready.lock().unwrap_or_else(|e| e.into_inner());
            match all.get(&(high, wide)) {
                Some(p) => p.clone(),
                None => {
                    let shape = f32::fact([1, 3, high, wide]);
                    let p = self.raw.clone().with_input_fact(0, shape.into())?;
                    let p = p.into_optimized()?.into_runnable()?;
                    all.entry((high, wide)).or_insert(p).clone()
                }
            }
        };
        let x = Tensor::from_shape(&[1, 3, high, wide], &picture)?;
        let out = plan.run(tvec!(x.into()))?;
        Ok(out.first().ok_or("no answer")?.clone().into_arc_tensor())
    }
}

/// The longest side of what lines are looked for in. (A photo's 800 pixel preview has all it needs.)
pub const LOOK: u32 = 960;
/// How big a photo is best for reading what was found in it.
pub const READING: u32 = 2400;
/// How high the readers want a line, and the widths it's filled up to: a few, as each is prepared for.
/// (Shorter than 320 they get short words wrong: it's what they were taught on.)
const HIGH: usize = 48;
const WIDE: [usize; 5] = [320, 640, 960, 1600, 2400];
/// Less sure than this: is it upside down, or are they other letters?
const UNSURE: f32 = 0.88;
/// Less sure than this it's no text, only something that looked like it.
const SURE: f32 = 0.6;
/// A page of a book has more; it's found by these just as well.
const MOST: usize = 400;

/// A line that was read, and the box around it: left, top, width, height, in parts of the photo.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub at: [f32; 4],
}

pub struct Reader {
    find: Model,
    read: Vec<(Model, Vec<String>)>,
}

impl Reader {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let open = || -> Result<Self, No> {
            let read = READ.iter().map(|k| {
                let model = Model::open(&dir.join(k.file.name))?;
                Ok((model, letters(k.letters)?))
            });
            Ok(Self {
                find: Model::open(&dir.join(FIND.name))?,
                read: read.collect::<Result<_, No>>()?,
            })
        };
        open().map_err(|e| tr!("The files can't be used: {}", e))
    }

    /// Where there's text. Quick, and most photos have none.
    pub fn find(&self, img: &RgbImage) -> Option<Vec<Spot>> {
        let long = img.width().max(img.height()) as f32;
        let by = (LOOK as f32 / long).min(1.0);
        let side = |n: u32| ((n as f32 * by).round() as u32).max(1);
        let (w, h) = (side(img.width()), side(img.height()));
        let small;
        let img = if by < 1.0 {
            small = image::imageops::thumbnail(img, w, h);
            &small
        } else {
            img
        };
        // (a square, or half of one: it's prepared for few shapes)
        let fill = |n: u32| match n {
            0..=480 => 480,
            481..=736 => 736,
            _ => LOOK as usize,
        };
        let (wide, high) = (fill(w), fill(h));
        // (blue comes first, and what it was taught on had these middles and spreads)
        const MIDDLE: [f32; 3] = [0.485, 0.456, 0.406];
        const SPREAD: [f32; 3] = [0.229, 0.224, 0.225];
        let x = planes(img, high, wide, |v, c| (v / 255.0 - MIDDLE[c]) / SPREAD[c]);
        let map = self.find.run(x, high, wide).ok()?;
        let map = map.to_plain_array_view::<f32>().ok()?;
        let map: Vec<f32> = map.iter().copied().collect();
        (map.len() == wide * high).then(|| lines::find(&map, wide, (w as usize, h as usize)))
    }

    /// Reads what was found, in the same photo or a bigger one of it. In reading order.
    pub fn read(&self, img: &RgbImage, spots: &[Spot]) -> Vec<Line> {
        spots
            .iter()
            .take(MOST)
            .filter_map(|s| {
                let text = self.line(img, s)?;
                Some(Line {
                    text,
                    at: s.around(),
                })
            })
            .collect()
    }

    fn line(&self, img: &RgbImage, s: &Spot) -> Option<String> {
        let most = WIDE[WIDE.len() - 1] as u32;
        let up = u8::from(s.stands(img.width(), img.height()));
        let ask = |who: usize, turn| self.ask(who, &s.cut(img, turn, HIGH as u32, most));
        let mut best = ask(0, up)?;
        if best.1 < UNSURE {
            // (it has to be clearly better on its head: most photos are the right way up)
            let on_its_head = ask(0, up + 2)?;
            if on_its_head.1 > best.1 + 0.1 {
                best = on_its_head;
            }
        }
        for turn in [up, up + 2] {
            for who in 1..self.read.len() {
                if best.1 < UNSURE
                    && let Some(o) = ask(who, turn)
                    && o.1 > best.1
                {
                    best = o;
                }
            }
        }
        let text = best.0.trim();
        // (a single letter is easily seen in a fence or a wave)
        let few = text.chars().filter(|c| c.is_alphanumeric()).count() < 2;
        (best.1 >= if few { UNSURE } else { SURE }).then(|| text.to_string())
    }

    /// What one of them reads in a line, and how sure it is of it.
    fn ask(&self, who: usize, line: &RgbImage) -> Option<(String, f32)> {
        let (model, letters) = &self.read[who];
        let wide = WIDE.into_iter().find(|w| *w >= line.width() as usize)?;
        let x = planes(line, HIGH, wide, |v, _| v / 127.5 - 1.0);
        let out = model.run(x, HIGH, wide).ok()?;
        let out = out.to_plain_array_view::<f32>().ok()?;
        let each = *out.shape().last()?;
        let (text, sure) = spell(out.as_slice()?, each, letters);
        // (of letters it doesn't know it only sees the commas between, and is quite sure of those)
        let says = text.chars().any(char::is_alphanumeric);
        Some((text, if says { sure } else { 0.0 }))
    }
}

/// A picture as the models want it: blue, green, red, one after the other, at the top left of a
/// bigger one of nothing.
fn planes(img: &RgbImage, high: usize, wide: usize, of: impl Fn(f32, usize) -> f32) -> Vec<f32> {
    let mut x = vec![0.0; 3 * high * wide];
    for (px, py, p) in img.enumerate_pixels() {
        let (px, py) = (px as usize, py as usize);
        if px < wide && py < high {
            for c in 0..3 {
                x[(c * high + py) * wide + px] = of(f32::from(p.0[2 - c]), c);
            }
        }
    }
    x
}

/// From how likely each letter is at each step along the line to its text. The first is no letter; the
/// same one again and again is one, unless there was none in between.
fn spell(steps: &[f32], each: usize, letters: &[String]) -> (String, f32) {
    let (mut text, mut sure, mut many, mut last) = (String::new(), 0.0, 0, 0);
    for step in steps.chunks_exact(each) {
        let (mut at, mut most) = (0, f32::MIN);
        for (i, v) in step.iter().enumerate() {
            if *v > most {
                (at, most) = (i, *v);
            }
        }
        if at != 0 && at != last {
            // (the one after the last is a space)
            text.push_str(letters.get(at - 1).map_or(" ", String::as_str));
            sure += most;
            many += 1;
        }
        last = at;
    }
    (text, if many > 0 { sure / many as f32 } else { 0.0 })
}

fn letters(packed: &[u8]) -> Result<Vec<String>, No> {
    let mut text = String::new();
    std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(packed), &mut text)?;
    Ok(text
        .trim_end_matches('\n')
        .split('\n')
        .map(String::from)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_reader_has_its_letters() {
        let n: Vec<usize> = READ
            .iter()
            .map(|k| letters(k.letters).unwrap().len())
            .collect();
        // (as many as each says it tells apart, but for none and the space)
        assert_eq!(n, [18708, 850, 11945]);
        let latin = letters(READ[0].letters).unwrap();
        for c in ["a", "ß", "é", "ğ", "ł", "ř", "ş", "犬", "が", "€", "9"] {
            assert!(latin.iter().any(|l| l == c), "{c}");
        }
        assert!(letters(READ[1].letters).unwrap().contains(&"є".to_string()));
        assert!(
            letters(READ[2].letters)
                .unwrap()
                .contains(&"한".to_string())
        );
    }

    #[test]
    fn spells_what_the_steps_say() {
        let abc = ["a", "b"].map(String::from);
        // nothing, a, a, nothing, a, b, space
        let row = |i: usize| (0..4).map(move |k| if k == i { 0.9 } else { 0.03 });
        let steps: Vec<f32> = [0, 1, 1, 0, 1, 2, 3].into_iter().flat_map(row).collect();
        let (text, sure) = spell(&steps, 4, &abc);
        assert_eq!(text, "aab ");
        assert!((sure - 0.9).abs() < 1e-5);
        assert_eq!(spell(&[1.0, 0.0, 0.0, 0.0], 4, &abc), (String::new(), 0.0));
    }

    /// DDP_READING=folder with the files; DDP_PHOTOS=a.jpg,b.jpg
    #[test]
    #[ignore = "needs 52 MB of files"]
    fn reads_photos() {
        let dir = std::path::PathBuf::from(std::env::var("DDP_READING").unwrap());
        let reader = Reader::open(&dir).unwrap();
        for f in std::env::var("DDP_PHOTOS").unwrap().split(',') {
            let img = image::open(f).unwrap().to_rgb8();
            for round in 0..2 {
                let t = std::time::Instant::now();
                let spots = reader.find(&img).unwrap();
                let found = t.elapsed();
                let lines = reader.read(&img, &spots);
                println!("{f} {round}: {found:?}, {:?}", t.elapsed());
                if round == 1 {
                    lines.iter().for_each(|l| println!("  {}", l.text));
                }
            }
        }
    }
}
