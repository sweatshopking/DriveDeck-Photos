// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What's in a photo, for finding it with words like "dog on a beach", in any language: a model
//! that turns pictures and words into rows of numbers that are alike when they mean the same
//! (SigLIP 2 by Google, Apache 2.0). On this PC only. The smallest versions of it find clearly
//! less (measured 2026-12-22 on 1,000 public photos), so it's the half-precision one.

use drivedeck_core::tr;
use std::os::unix::fs::FileExt;
use std::path::Path;

use image::RgbImage;
use prost::Message;
use tract_onnx::pb;
use tract_onnx::prelude::*;

use super::fetch::{self, File};
use super::words::Pieces;

/// Raised when photos have to be looked at again.
pub const VERSION: u32 = 1;
/// How many numbers a photo or a phrase is.
pub const LONG: usize = 768;
/// More alike than this: it's found. (On the 1,000 photos, in 12 languages: 82 % of what it
/// finds is right, and it finds 62 % of what's there.)
pub const ALIKE: f32 = 0.07;
const SIDE: u32 = 224;
/// The pieces of a phrase it reads; the rest is filled with nothing.
const PIECES: usize = 64;

macro_rules! at {
    ($f:literal) => {
        concat!(
            "https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad/",
            $f
        )
    };
}

const LOOKS: File = File {
    name: "content-look-1.onnx",
    link: at!("onnx/vision_model_fp16.onnx"),
    sum: "a1959f7bd3993a607e48839f6d01e25b876fe76afda301b028b78eef68aabd95",
    size: 186_039_516,
};
const READS: File = File {
    name: "content-read-1.onnx",
    link: at!("onnx/text_model_fp16.onnx"),
    sum: "711da56ada0a4aa11c7dd3320df741081a3cae4f0ae1b5e5c6d5b294738d0eb0",
    size: 564_862_230,
};
const LIST: File = File {
    name: "content-list-1.model",
    link: at!("tokenizer.model"),
    sum: "61a7b147390c64585d6c3543dd6fc636906c9af3865a5548f27f31aee1d4c8e2",
    size: 4_241_003,
};
/// `READS`, taken apart: the table of words stays on the disk, only a phrase's rows are read.
const TABLE: &str = "content-words-1.bin";
const REST: &str = "content-read-1.part.onnx";
const TABLE_SIZE: u64 = 256_000 * LONG as u64 * 2;

pub fn ready(dir: &Path) -> bool {
    fetch::has(dir, &LOOKS)
        && fetch::has(dir, &LIST)
        && dir.join(REST).exists()
        && std::fs::metadata(dir.join(TABLE)).is_ok_and(|m| m.len() == TABLE_SIZE)
}

/// Fetches it (755 MB, once). `far`: 0 to 1; it says whether to go on.
pub fn get(dir: &Path, far: &mut dyn FnMut(f32) -> bool) -> Result<(), String> {
    if ready(dir) {
        return Ok(());
    }
    let mut on = true;
    fetch::fetch(dir, &[LOOKS, LIST, READS], &tr!("the search"), &mut |f| {
        on = far(f);
        on
    })?;
    if on {
        take_apart(dir).map_err(|e| tr!("The files couldn't be prepared: {}", e))?;
    }
    Ok(())
}

/// All of it, off the disk.
pub fn forget(dir: &Path) {
    for f in [LOOKS.name, READS.name, LIST.name, TABLE, REST] {
        let _ = std::fs::remove_file(dir.join(f));
    }
}

/// Half-precision numbers are 10 in these files, usual ones 1.
const HALF: i32 = 10;
const FULL: i32 = 1;
const ROWS: &str = "text_model.embeddings.token_embedding.weight";
const ROWS_OUT: &str = "/text_model/embeddings/token_embedding/Gather_output_0";

type No = Box<dyn std::error::Error>;

fn take_apart(dir: &Path) -> Result<(), No> {
    let whole = dir.join(READS.name);
    let mut m = pb::ModelProto::decode(&*std::fs::read(&whole)?)?;
    let g = m.graph.as_mut().ok_or("nothing in it")?;
    let table = g
        .initializer
        .iter()
        .position(|t| t.name == ROWS && t.data_type == HALF)
        .ok_or("no table of words")?;
    let table = g.initializer.swap_remove(table).raw_data;
    if table.len() as u64 != TABLE_SIZE {
        return Err("the table of words has another size".into());
    }
    g.node.retain(|n| !n.output.iter().any(|o| o == ROWS_OUT));
    let mut rows = g.input.first().cloned().ok_or("no input")?;
    rows.name = ROWS_OUT.into();
    g.input.push(rows);
    let put = |name: &str, bytes: &[u8]| -> std::io::Result<()> {
        let new = dir.join(name).with_extension("new");
        std::fs::write(&new, bytes)?;
        std::fs::rename(&new, dir.join(name))
    };
    put(TABLE, &table)?;
    drop(table);
    put(REST, &m.encode_to_vec())?;
    std::fs::remove_file(whole)?;
    Ok(())
}

/// Reads a model, its numbers in full (that's what a processor is quick with).
fn open(file: &Path) -> Result<InferenceModel, No> {
    let mut m = pb::ModelProto::decode(&*std::fs::read(file)?)?;
    let g = m.graph.as_mut().ok_or("nothing in it")?;
    // (its own notes about sizes are for any number of pictures at once, and get in the way)
    g.value_info.clear();
    for t in g.initializer.iter_mut().filter(|t| t.data_type == HALF) {
        t.raw_data = full(&t.raw_data).flat_map(f32::to_le_bytes).collect();
        t.data_type = FULL;
    }
    for a in g
        .node
        .iter_mut()
        .filter(|n| n.op_type == "Cast")
        .flat_map(|n| &mut n.attribute)
    {
        if a.name == "to" && a.i == i64::from(HALF) {
            a.i = i64::from(FULL);
        }
    }
    Ok(tract_onnx::onnx()
        .with_ignore_output_shapes(true)
        .model_for_proto_model(&m)?)
}

fn full(half: &[u8]) -> impl Iterator<Item = f32> {
    half.as_chunks::<2>()
        .0
        .iter()
        .map(|b| f16::from_le_bytes(*b).to_f32())
}

type Plan = SimplePlan<TypedFact, Box<dyn TypedOp>, Graph<TypedFact, Box<dyn TypedOp>>>;

/// Runs a model, and takes its last answer: one row of numbers, one long.
fn row(plan: &Plan, inputs: TVec<TValue>) -> Option<Vec<f32>> {
    let out = plan.run(inputs).ok()?;
    let v: Vec<f32> = out.last()?.as_slice::<f32>().ok()?.to_vec();
    (v.len() == LONG && v.iter().all(|x| x.is_finite())).then(|| super::faces::one_long(v))
}

/// Looks at photos.
pub struct Looks(Plan);

impl Looks {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let plan = || -> Result<Plan, No> {
            let side = SIDE as usize;
            Ok(open(&dir.join(LOOKS.name))?
                .with_input_fact(0, f32::fact([1, 3, side, side]).into())?
                .into_optimized()?
                .into_runnable()?)
        };
        plan()
            .map(Self)
            .map_err(|e| tr!("The files can't be used: {}", e))
    }

    pub fn look(&self, img: &RgbImage) -> Option<Vec<f32>> {
        // (all of the photo, squeezed into a square: how it was taught)
        let img = image::imageops::resize(img, SIDE, SIDE, image::imageops::FilterType::Triangle);
        let side = SIDE as usize;
        let of = tract_ndarray::Array4::from_shape_fn((1, 3, side, side), |(_, c, y, x)| {
            f32::from(img.get_pixel(x as u32, y as u32)[c]) / 127.5 - 1.0
        });
        row(&self.0, tvec!(Tensor::from(of).into()))
    }
}

/// Reads what's typed.
pub struct Reads {
    plan: Plan,
    pieces: Pieces,
    table: std::fs::File,
}

impl Reads {
    pub fn open(dir: &Path) -> Result<Self, String> {
        let make = || -> Result<Self, No> {
            Ok(Self {
                plan: open(&dir.join(REST))?
                    .with_input_fact(0, i64::fact([1, PIECES]).into())?
                    .with_input_fact(1, f32::fact([1, PIECES, LONG]).into())?
                    .into_optimized()?
                    .into_runnable()?,
                pieces: Pieces::new(&std::fs::read(dir.join(LIST.name))?).ok_or("no words")?,
                table: std::fs::File::open(dir.join(TABLE))?,
            })
        };
        make().map_err(|e| tr!("The files can't be used: {}", e))
    }

    pub fn read(&self, phrase: &str) -> Option<Vec<f32>> {
        let mut ids = self.pieces.cut(&phrase.to_lowercase());
        ids.truncate(PIECES - 1);
        // (1 ends it, 0 is nothing)
        ids.push(1);
        ids.resize(PIECES, 0);
        let mut rows = Vec::with_capacity(PIECES * LONG);
        let mut one = vec![0u8; LONG * 2];
        for id in &ids {
            let at = u64::try_from(*id).ok()? * one.len() as u64;
            self.table.read_exact_at(&mut one, at).ok()?;
            rows.extend(full(&one));
        }
        let ids = tract_ndarray::Array2::from_shape_vec((1, PIECES), ids).ok()?;
        let rows = tract_ndarray::Array3::from_shape_vec((1, PIECES, LONG), rows).ok()?;
        row(
            &self.plan,
            tvec!(Tensor::from(ids).into(), Tensor::from(rows).into()),
        )
    }
}

/// A photo's row as it's kept: a byte for each number is enough to tell by.
pub fn small(row: &[f32]) -> Vec<u8> {
    let most = row.iter().fold(1e-9f32, |m, x| m.max(x.abs()));
    row.iter()
        .map(|x| (x / most * 127.0).round() as i8 as u8)
        .collect()
}

/// How alike a phrase and a kept photo are.
pub fn alike(phrase: &[f32], kept: &[u8]) -> f32 {
    let (mut sum, mut long) = (0f32, 0f32);
    for (p, k) in phrase.iter().zip(kept) {
        let k = f32::from(*k as i8);
        sum += p * k;
        long += k * k;
    }
    if long > 0.0 { sum / long.sqrt() } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_row_is_as_alike_as_the_whole_one() {
        let make = |k: usize| {
            crate::engine::faces::one_long(
                (0..LONG)
                    .map(|i| ((i * k) % 97) as f32 / 48.0 - 1.0)
                    .collect(),
            )
        };
        let (a, b) = (make(31), make(57));
        let real: f32 = a.iter().zip(&b).map(|(x, y)| x * y).sum();
        assert!((alike(&a, &small(&b)) - real).abs() < 0.003);
        assert!((alike(&a, &small(&a)) - 1.0).abs() < 0.003);
        assert_eq!(alike(&a, &[]), 0.0);
        assert_eq!(alike(&a, &small(&vec![0.0; LONG])), 0.0);
    }

    /// DDP_CONTENT=folder with the files and photos named 000000000139.jpg …; DDP_WORDS: phrases.
    #[test]
    #[ignore = "needs 755 MB of files"]
    fn finds_what_is_asked_for() {
        let dir = std::path::PathBuf::from(std::env::var("DDP_CONTENT").unwrap());
        if !ready(&dir) {
            get(&dir, &mut |_| true).unwrap();
        }
        let t = std::time::Instant::now();
        let reads = Reads::open(&dir).unwrap();
        println!("words open in {:?}", t.elapsed());
        for p in std::env::var("DDP_WORDS").unwrap().split(',') {
            let t = std::time::Instant::now();
            println!(
                "{p}: {:?} {:?} {:?}",
                reads.pieces.cut(p),
                &reads.read(p).unwrap()[..4],
                t.elapsed()
            );
        }
        let looks = Looks::open(&dir).unwrap();
        for f in std::env::var("DDP_PHOTOS").unwrap().split(',') {
            let img = image::open(f).unwrap().to_rgb8();
            let t = std::time::Instant::now();
            println!(
                "{f}: {:?} {:?}",
                &looks.look(&img).unwrap()[..4],
                t.elapsed()
            );
        }
    }
}
