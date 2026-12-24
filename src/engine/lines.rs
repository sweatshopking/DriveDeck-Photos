// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lines of text in a picture: from a map that says how likely each spot is text to a slanted box
//! around each line, and from such a box to the line by itself, upright, ready to be read. Only sums,
//! no model: engine/reading.rs has those.

use image::RgbImage;

/// Where a line is, in parts of the picture (so it fits a bigger one of the same photo as well): its
/// top left, top right, and bottom left corner. The fourth follows from them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot(pub [[f32; 2]; 3]);

/// From this likelihood on, a spot is part of a line; and so likely a line has to be on the whole.
const SPOT: f32 = 0.2;
const LINE: f32 = 0.45;
/// The model marks the heart of a line only: its box is made bigger by this much of area / outline.
const GROW: f32 = 1.4;
/// Thinner ones (on the map) can't be read anyway.
const THIN: f32 = 3.0;

/// A stretch of a row: which row, from where, to where (not in it any more).
type Run = (usize, usize, usize);

/// The spots that touch each other, as the stretches they're made of.
fn blobs(map: &[f32], wide: usize) -> Vec<Vec<Run>> {
    let mut runs: Vec<Run> = Vec::new();
    let mut with: Vec<usize> = Vec::new();
    fn root(with: &mut [usize], mut a: usize) -> usize {
        while with[a] != a {
            with[a] = with[with[a]];
            a = with[a];
        }
        a
    }
    let mut above = 0..0;
    for (y, row) in map.chunks_exact(wide).enumerate() {
        let first = runs.len();
        let mut x = 0;
        while x < wide {
            if row[x] <= SPOT {
                x += 1;
                continue;
            }
            let from = x;
            while x < wide && row[x] > SPOT {
                x += 1;
            }
            runs.push((y, from, x));
            with.push(with.len());
        }
        // (also those that only touch at a corner)
        let mut a = above.start;
        for i in first..runs.len() {
            while a < above.end && runs[a].2 < runs[i].1 {
                a += 1;
            }
            let mut b = a;
            while b < above.end && runs[b].1 <= runs[i].2 {
                let (p, q) = (root(&mut with, i), root(&mut with, b));
                with[p.max(q)] = p.min(q);
                b += 1;
            }
        }
        above = first..runs.len();
    }
    let mut place = vec![usize::MAX; runs.len()];
    let mut out: Vec<Vec<Run>> = Vec::new();
    for (i, run) in runs.iter().enumerate() {
        let r = root(&mut with, i);
        if place[r] == usize::MAX {
            place[r] = out.len();
            out.push(Vec::new());
        }
        out[place[r]].push(*run);
    }
    out
}

type At = [f32; 2];

fn less(a: At, b: At) -> At {
    [a[0] - b[0], a[1] - b[1]]
}
fn dot(a: At, b: At) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

/// The corners of the rubber band around them.
fn hull(mut p: Vec<At>) -> Vec<At> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    let half = |all: &mut dyn Iterator<Item = At>| {
        let mut out: Vec<At> = Vec::new();
        for q in all {
            while let [.., a, b] = out[..] {
                let (u, v) = (less(b, a), less(q, a));
                if u[0] * v[1] - u[1] * v[0] > 0.0 {
                    break;
                }
                out.pop();
            }
            out.push(q);
        }
        out.pop();
        out
    };
    let mut out = half(&mut p.iter().copied());
    out.extend(half(&mut p.iter().rev().copied()));
    out
}

/// The smallest box around a blob, whichever way it lies: the way along it, the way across it, and
/// from where to where it goes in each.
fn boxed(blob: &[Run]) -> Option<(At, At, [f32; 4])> {
    let corners = blob.iter().flat_map(|&(y, a, b)| {
        let (y, a, b) = (y as f32, a as f32, b as f32);
        [[a, y], [b, y], [a, y + 1.0], [b, y + 1.0]]
    });
    let h = hull(corners.collect());
    let mut best: Option<(f32, At, At, [f32; 4])> = None;
    for i in 0..h.len() {
        let e = less(h[(i + 1) % h.len()], h[i]);
        let long = dot(e, e).sqrt();
        if long == 0.0 {
            continue;
        }
        let u = [e[0] / long, e[1] / long];
        let v = [-u[1], u[0]];
        let ends = |w: At| {
            h.iter()
                .map(|p| dot(*p, w))
                .fold((f32::MAX, f32::MIN), |(a, b), x| (a.min(x), b.max(x)))
        };
        let ((a, b), (c, d)) = (ends(u), ends(v));
        let area = (b - a) * (d - c);
        if best.is_none_or(|b| area < b.0) {
            best = Some((area, u, v, [a, b, c, d]));
        }
    }
    best.map(|(_, u, v, e)| (u, v, e))
}

/// The lines on a map of `wide` spots a row, in reading order. `used`: how much of the map the
/// picture fills (from its top left).
pub fn find(map: &[f32], wide: usize, used: (usize, usize)) -> Vec<Spot> {
    let mut out = Vec::new();
    for blob in blobs(map, wide) {
        let many: usize = blob.iter().map(|r| r.2 - r.1).sum();
        let sum: f32 = blob
            .iter()
            .map(|&(y, a, b)| map[y * wide + a..y * wide + b].iter().sum::<f32>())
            .sum();
        if many < 10 || sum / (many as f32) < LINE {
            continue;
        }
        let Some((mut u, mut v, [mut a, mut b, mut c, mut d])) = boxed(&blob) else {
            continue;
        };
        let (long, high) = (b - a, d - c);
        if long.min(high) < THIN {
            continue;
        }
        let grow = long * high * GROW / (2.0 * (long + high));
        (a, b, c, d) = (a - grow, b + grow, c - grow, d + grow);
        // (u goes right and v down, whichever edge it was found by)
        if u[0].abs() < u[1].abs() {
            (u, v) = (v, u);
            (a, b, c, d) = (c, d, a, b);
        }
        if u[0] < 0.0 {
            u = [-u[0], -u[1]];
            (a, b) = (-b, -a);
        }
        if v[1] < 0.0 {
            v = [-v[0], -v[1]];
            (c, d) = (-d, -c);
        }
        let at = |along: f32, down: f32| {
            [
                (u[0] * along + v[0] * down) / used.0 as f32,
                (u[1] * along + v[1] * down) / used.1 as f32,
            ]
        };
        out.push(Spot([at(a, c), at(b, c), at(a, d)]));
    }
    in_order(out, used.0 as f32 / used.1 as f32)
}

/// From the top down, and from the left in each row: lines that lie beside each other are one row.
fn in_order(mut spots: Vec<Spot>, ratio: f32) -> Vec<Spot> {
    spots.sort_by(|a, b| a.middle()[1].total_cmp(&b.middle()[1]));
    let mut out: Vec<Spot> = Vec::with_capacity(spots.len());
    let mut row = 0;
    for s in spots {
        if out.len() > row && !s.beside(&out[row], ratio) {
            out[row..].sort_by(|a, b| a.middle()[0].total_cmp(&b.middle()[0]));
            row = out.len();
        }
        out.push(s);
    }
    out[row..].sort_by(|a, b| a.middle()[0].total_cmp(&b.middle()[0]));
    out
}

/// Which way a line is turned to be read, in quarters of a circle.
pub type Turn = u8;

impl Spot {
    fn middle(&self) -> At {
        let [_, b, c] = self.0;
        [(b[0] + c[0]) / 2.0, (b[1] + c[1]) / 2.0]
    }

    /// How long and how high it is on a picture of this size.
    fn size(&self, w: f32, h: f32) -> (f32, f32) {
        let far = |p: At, q: At| ((p[0] - q[0]) * w).hypot((p[1] - q[1]) * h);
        (far(self.0[1], self.0[0]), far(self.0[2], self.0[0]))
    }

    /// Is it in one row with that one? (`ratio`: of the picture, wide by high.)
    pub fn beside(&self, o: &Spot, ratio: f32) -> bool {
        let high = self.size(ratio, 1.0).1.min(o.size(ratio, 1.0).1);
        (self.middle()[1] - o.middle()[1]).abs() < high / 2.0
    }

    /// Text that goes up or down the picture.
    pub fn stands(&self, w: u32, h: u32) -> bool {
        let (long, high) = self.size(w as f32, h as f32);
        high > long * 1.5
    }

    /// Left, top, width, height.
    pub fn around(&self) -> [f32; 4] {
        let [a, b, c] = self.0;
        let d = [b[0] + c[0] - a[0], b[1] + c[1] - a[1]];
        let ends = |i: usize| {
            let all = [a[i], b[i], c[i], d[i]];
            let low = all.into_iter().fold(1.0f32, f32::min).max(0.0);
            (low, all.into_iter().fold(0.0f32, f32::max).min(1.0))
        };
        let ((x, r), (y, l)) = (ends(0), ends(1));
        [x, y, (r - x).max(0.0), (l - y).max(0.0)]
    }

    /// The line by itself, `high` pixels high and at most `most` wide, cut out of the photo.
    pub fn cut(&self, img: &RgbImage, turn: Turn, high: u32, most: u32) -> RgbImage {
        let [a, b, c] = self.0;
        let d = [b[0] + c[0] - a[0], b[1] + c[1] - a[1]];
        let [a, b, c] = match turn % 4 {
            0 => [a, b, c],
            // (it's read from the bottom up, on its head, or from the top down)
            1 => [c, a, d],
            2 => [d, c, b],
            _ => [b, d, a],
        };
        let (w, h) = (img.width() as f32, img.height() as f32);
        let (long, tall) = Spot([a, b, c]).size(w, h);
        let wide = ((high as f32 * long / tall.max(1.0)).round() as u32).clamp(8, most);
        // (a big one is made smaller: each pixel is the middle of what falls on it)
        let step = |of: f32, to: u32| ((of / to as f32).ceil() as u32).clamp(1, 8);
        let (nx, ny) = (step(long, wide), step(tall, high));
        let (along, down) = (less(b, a), less(c, a));
        let many = (nx * ny) as f32;
        RgbImage::from_fn(wide, high, |x, y| {
            let mut sum = [0.0f32; 3];
            for sy in 0..ny {
                for sx in 0..nx {
                    let s = (x as f32 + (sx as f32 + 0.5) / nx as f32) / wide as f32;
                    let t = (y as f32 + (sy as f32 + 0.5) / ny as f32) / high as f32;
                    let px = (a[0] + along[0] * s + down[0] * t) * w - 0.5;
                    let py = (a[1] + along[1] * s + down[1] * t) * h - 0.5;
                    let p = between(img, px, py);
                    sum.iter_mut().zip(p).for_each(|(s, p)| *s += p);
                }
            }
            image::Rgb(sum.map(|s| (s / many).round() as u8))
        })
    }
}

/// The colour at a place between pixels; past the edge it's the edge's.
fn between(img: &RgbImage, x: f32, y: f32) -> [f32; 3] {
    let (right, low) = (img.width() - 1, img.height() - 1);
    let x = x.clamp(0.0, right as f32);
    let y = y.clamp(0.0, low as f32);
    let (x0, y0) = (x as u32, y as u32);
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let (x1, y1) = ((x0 + 1).min(right), (y0 + 1).min(low));
    let at = |x, y| img.get_pixel(x, y).0.map(f32::from);
    let (p, q, r, s) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| {
        let top = p[i] + (q[i] - p[i]) * fx;
        let under = r[i] + (s[i] - r[i]) * fx;
        top + (under - top) * fy
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A map with bars on it: middle, half length, half height, and how far each leans.
    fn map(w: usize, h: usize, bars: &[(f32, f32, f32, f32, f32)]) -> Vec<f32> {
        let mut m = vec![0.0; w * h];
        for (i, p) in m.iter_mut().enumerate() {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            for (cx, cy, l, t, lean) in bars {
                let (s, c) = lean.to_radians().sin_cos();
                let (dx, dy) = (x - cx, y - cy);
                if (dx * c + dy * s).abs() < *l && (dy * c - dx * s).abs() < *t {
                    *p = 0.9;
                }
            }
        }
        m
    }

    #[test]
    fn finds_lines_in_reading_order_whichever_way_they_lean() {
        // two in a row (the right one a little higher), one below, one that leans, a speck
        let bars = [
            (150.0, 48.0, 40.0, 5.0, 0.0),
            (50.0, 52.0, 40.0, 5.0, 0.0),
            (100.0, 80.0, 60.0, 5.0, 0.0),
            (100.0, 150.0, 80.0, 6.0, 20.0),
            (10.0, 190.0, 1.0, 1.0, 0.0),
        ];
        let s = find(&map(200, 200, &bars), 200, (200, 200));
        assert_eq!(s.len(), 4);
        let x: Vec<i32> = s
            .iter()
            .map(|s| (s.middle()[0] * 200.0).round() as i32)
            .collect();
        assert_eq!(x, [50, 150, 100, 100]);
        let (long, high) = s[3].size(200.0, 200.0);
        // (each side is moved out by area * GROW / outline)
        let grow = 160.0 * 12.0 * GROW / (2.0 * 172.0);
        assert!((long - 160.0 - 2.0 * grow).abs() < 3.0, "{long}");
        assert!((high - 12.0 - 2.0 * grow).abs() < 3.0, "{high}");
        let [a, b, _] = s[3].0;
        let lean = ((b[1] - a[1]) / (b[0] - a[0])).atan().to_degrees();
        assert!((lean - 20.0).abs() < 1.5, "{lean}");
        assert!(!s[3].stands(200, 200));
        assert!(s[0].beside(&s[1], 1.0) && !s[0].beside(&s[2], 1.0));
        assert!(find(&[0.0; 400], 20, (20, 20)).is_empty());
    }

    #[test]
    fn only_the_part_the_picture_fills_counts() {
        let m = map(200, 100, &[(50.0, 25.0, 30.0, 5.0, 0.0)]);
        let s = find(&m, 200, (100, 50));
        assert!((s[0].middle()[0] - 0.5).abs() < 0.01 && (s[0].middle()[1] - 0.5).abs() < 0.01);
    }

    #[test]
    fn cuts_a_line_out_upright() {
        // left half red, right half blue, with a white mark at the top left
        let line = RgbImage::from_fn(80, 20, |x, y| match (x, y) {
            (0..10, 0..10) => image::Rgb([255; 3]),
            (0..40, _) => image::Rgb([200, 0, 0]),
            _ => image::Rgb([0, 0, 200]),
        });
        let all = Spot([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]);
        let same = |img: &RgbImage, turn| {
            let c = all.cut(img, turn, 20, 400);
            assert_eq!(c.dimensions(), (80, 20));
            assert_eq!(c.get_pixel(4, 4).0, [255; 3], "turn {turn}");
            assert_eq!(c.get_pixel(20, 15).0, [200, 0, 0]);
            assert_eq!(c.get_pixel(70, 5).0, [0, 0, 200]);
        };
        same(&line, 0);
        same(&image::imageops::rotate270(&line), 1);
        same(&image::imageops::rotate180(&line), 2);
        same(&image::imageops::rotate90(&line), 3);
        // smaller, and never wider than is allowed
        assert_eq!(all.cut(&line, 0, 10, 400).dimensions(), (40, 10));
        assert_eq!(all.cut(&line, 0, 20, 50).dimensions(), (50, 20));
        assert!(all.stands(20, 80) && !all.stands(80, 20));
        let [x, y, w, h] = Spot([[-0.1, 0.2], [0.5, 0.2], [-0.1, 0.4]]).around();
        assert!(x == 0.0 && y == 0.2 && (w - 0.5).abs() < 1e-6 && (h - 0.2).abs() < 1e-6);
    }
}
