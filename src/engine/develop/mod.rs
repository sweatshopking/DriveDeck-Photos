// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Develops RAW photos from what the sensor saw. Begun on January 1, 2027, and not used by the window yet: what's there is
//! the reading (`sensor`), light that comes back (`highlights`), and the start of the brightness curve (`light`).
//! What comes next: the note project-photos-raw.md.
#![allow(dead_code)]

mod balance;
mod highlights;
mod lens;
mod light;
mod noise;
pub(super) mod rows;
mod sensor;

#[cfg(test)]
mod tests {
    use super::*;

    /// DDP_RAWS: a folder with RAW photos of many cameras; DDP_ONLY: part of a name. Says how each is read, and what light the
    /// camera's own picture made of which brightness (in stops from the one that became half as bright as can be).
    #[test]
    #[ignore]
    fn probe() {
        let only = std::env::var("DDP_ONLY").unwrap_or_default();
        let mut all: Vec<_> = std::fs::read_dir(std::env::var("DDP_RAWS").unwrap())
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|p| p.to_string_lossy().contains(&only))
            .collect();
        all.sort();
        for f in all {
            let file = std::fs::read(&f).unwrap();
            let name = f.file_name().unwrap().to_string_lossy().into_owned();
            let t = std::time::Instant::now();
            let Some(mut s) = sensor::Sensor::open(&file) else {
                println!("{name}: no");
                continue;
            };
            let open = t.elapsed().as_millis();
            let Some((mut small, size)) = s.small(1920) else {
                println!("{name}: no small");
                continue;
            };
            let took = t.elapsed().as_millis() - open;
            let t = std::time::Instant::now();
            highlights::bring_back(&mut small);
            let back = t.elapsed().as_millis();
            let m = s.matrix;
            let mut y: Vec<f32> = small
                .px
                .iter()
                .map(|p| {
                    let p = p.map(|v| f32::from(v) / 65535.0);
                    light::luma(m.map(|r| (r[0] * p[0] + r[1] * p[1] + r[2] * p[2]).max(0.0)))
                })
                .collect();
            y.sort_by(f32::total_cmp);
            let Some(j) = crate::engine::raw::quick(&f) else {
                println!("{name}: no jpeg");
                continue;
            };
            let j = j.thumbnail(1000, 1000).into_rgb8();
            let d = |v: u8| {
                let v = f32::from(v) / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            let e = |l: f32| {
                if l <= 0.003_130_8 {
                    l * 12.92
                } else {
                    1.055 * l.powf(1.0 / 2.4) - 0.055
                }
            };
            let mut yj: Vec<f32> = j.pixels().map(|p| e(light::luma(p.0.map(d)))).collect();
            yj.sort_by(f32::total_cmp);
            let at = |v: f32| {
                let i = yj.partition_point(|a| *a < v);
                let q = i as f32 / yj.len() as f32;
                if !(0.002..0.998).contains(&q) {
                    f32::NAN
                } else {
                    y[(q * y.len() as f32) as usize]
                }
            };
            let half = at(0.5);
            let c: Vec<String> = [
                0.03f32, 0.06, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 0.95, 0.98, 0.992,
            ]
            .iter()
            .map(|v| format!("{:.2}", (at(*v) / half).log2()))
            .collect();
            println!(
                "CURVE {name}: {}x{} of {size:?} jpeg {}x{} open {open} small {took} back {back} full {:.2?} white {:.2?} half {half:.3} | {}",
                small.w,
                small.h,
                j.width(),
                j.height(),
                small.full,
                s.white,
                c.join(" ")
            );
        }
    }
}
