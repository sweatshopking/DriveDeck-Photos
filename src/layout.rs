// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The timeline's justified rows: each day under its own heading, photos side by side at their own
//! shape, every full row filling the width exactly (as in the mockup).

pub const GAP: f32 = 6.0;
/// The height a row aims for, unless zoomed; full rows stretch or shrink a little from it.
pub const TARGET: f32 = 196.0;
const LABEL: f32 = 24.0;
const DAY_GAP: f32 = 22.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// Index into the items given.
    pub index: usize,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DayLabel {
    pub y: f32,
    /// Index of the day's first item.
    pub first: usize,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Layout {
    /// In order, top to bottom.
    pub tiles: Vec<Placed>,
    pub labels: Vec<DayLabel>,
    pub height: f32,
}

impl Layout {
    /// Leaves room above everything.
    pub fn lower(&mut self, by: f32) {
        self.tiles.iter_mut().for_each(|t| t.y += by);
        self.labels.iter_mut().for_each(|l| l.y += by);
        self.height += by;
    }
}

/// `ratios`: each item's width / height. `days`: each item's day (any number, the same for one
/// day); items come newest first, so a day's items are next to each other. `target`: the row height
/// aimed for.
pub fn justify(ratios: &[f32], days: &[i64], width: f32, target: f32) -> Layout {
    let mut out = Layout::default();
    if width < target {
        return out;
    }
    let mut y = 0.0f32;
    let mut i = 0;
    while i < ratios.len() {
        let day = days[i];
        let end = (i..ratios.len())
            .find(|&k| days[k] != day)
            .unwrap_or(ratios.len());
        out.labels.push(DayLabel { y, first: i });
        y += LABEL;
        let mut row: Vec<usize> = Vec::new();
        let mut sum = 0.0f32;
        for k in i..end {
            let r = ratios[k].clamp(0.4, 3.0);
            let r = if r.is_finite() { r } else { 1.5 };
            row.push(k);
            sum += r;
            let gaps = GAP * (row.len() - 1) as f32;
            if sum * target + gaps >= width {
                let h = (width - gaps) / sum;
                place(&mut out.tiles, &row, ratios, y, h, Some(width));
                y += h + GAP;
                row.clear();
                sum = 0.0;
            }
        }
        if !row.is_empty() {
            // the day's last, short row keeps the usual height (never stretched to fill)
            place(&mut out.tiles, &row, ratios, y, target, None);
            y += target + GAP;
        }
        y += DAY_GAP;
        i = end;
    }
    out.height = y;
    out
}

fn place(
    tiles: &mut Vec<Placed>,
    row: &[usize],
    ratios: &[f32],
    y: f32,
    h: f32,
    fill: Option<f32>,
) {
    let mut x = 0.0f32;
    for (n, &k) in row.iter().enumerate() {
        let r = ratios[k].clamp(0.4, 3.0);
        let r = if r.is_finite() { r } else { 1.5 };
        let mut w = (r * h).round();
        // (the last of a full row takes up the rounding, so the row ends exactly at the edge)
        if n == row.len() - 1
            && let Some(width) = fill
        {
            w = width - x;
        }
        tiles.push(Placed {
            index: k,
            x,
            y,
            w,
            h: h.round(),
        });
        x += w + GAP;
    }
}

/// The tiles between `top` and `bottom` (a range into `layout.tiles`).
pub fn visible(layout: &Layout, top: f32, bottom: f32) -> std::ops::Range<usize> {
    let a = layout.tiles.partition_point(|t| t.y + t.h < top);
    let b = layout.tiles.partition_point(|t| t.y <= bottom);
    a..b.max(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_rows_fill_the_width_and_days_start_new_rows() {
        let ratios = [1.5, 1.5, 1.0, 0.75, 1.5, 1.5, 1.5, 1.5, 2.0];
        let days = [1, 1, 1, 1, 1, 1, 1, 2, 2];
        let l = justify(&ratios, &days, 1000.0, TARGET);
        assert_eq!(l.tiles.len(), ratios.len());
        assert_eq!(l.labels.len(), 2);
        // every row: tiles side by side with a gap, a full one ending at the edge
        let mut rows: Vec<Vec<Placed>> = Vec::new();
        for t in &l.tiles {
            match rows.last_mut() {
                Some(r) if r[0].y == t.y => r.push(*t),
                _ => rows.push(vec![*t]),
            }
        }
        for r in &rows {
            for w in r.windows(2) {
                assert!((w[1].x - (w[0].x + w[0].w + GAP)).abs() < 0.01);
            }
        }
        let first = &rows[0];
        let end = first.last().map(|t| t.x + t.w).unwrap();
        assert!(
            (end - 1000.0).abs() < 0.01,
            "a full row fills the width: {end}"
        );
        // day 2 starts its own row, under its own heading, below day 1
        let day2 = l.tiles.iter().find(|t| t.index == 7).unwrap();
        assert_eq!(day2.x, 0.0);
        assert!(
            l.labels[1].y
                > l.tiles
                    .iter()
                    .filter(|t| t.index < 7)
                    .map(|t| t.y)
                    .fold(0.0, f32::max)
        );
        assert_eq!(l.labels[1].first, 7);
        // the short last row isn't stretched
        assert_eq!(l.tiles.last().unwrap().h, TARGET.round());
    }

    #[test]
    fn visible_range_and_odd_inputs() {
        let ratios = vec![1.5; 200];
        let days: Vec<i64> = (0..200).map(|i| i / 10).collect();
        let l = justify(&ratios, &days, 1200.0, TARGET);
        let r = visible(&l, 1000.0, 1600.0);
        assert!(!r.is_empty());
        for t in &l.tiles[r.clone()] {
            assert!(t.y + t.h >= 1000.0 && t.y <= 1600.0);
        }
        assert!(l.tiles[..r.start].iter().all(|t| t.y + t.h < 1000.0));
        assert_eq!(
            justify(&[f32::NAN, 0.0, 50.0], &[1, 1, 1], 800.0, TARGET)
                .tiles
                .len(),
            3,
            "odd shapes still placed"
        );
        assert!(
            justify(&[1.0], &[1], 10.0, TARGET).tiles.is_empty(),
            "too narrow: nothing, no panic"
        );
        assert_eq!(justify(&[], &[], 800.0, TARGET), Layout::default());
    }
}
