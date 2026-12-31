// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The time ribbon at the right of Moments: a mark for each month, and for each year in Years.

use super::*;

pub(super) fn connect(ui: &PhotosWindow) {
    ui.on_ribbon_clicked(|y| {
        with(|s, ui| {
            let at = ribbon_at(ui, y, marks(s));
            if s.scale > 0 {
                let most = ui.get_stacks_most();
                ui.set_stacks_y(-scroll_for(&stack_tops(s, ui), at, most));
            } else {
                let top = scroll_for(&month_tops(s), at, most_scroll(s, ui));
                go_to(s, ui, top);
            }
        });
    });
    ui.on_ribbon_step(|delta| {
        with(|s, ui| {
            let by = s.wheel.months(delta, std::time::Instant::now());
            step(s, ui, by);
        });
    });
    // (Up and Down, after the ribbon was used)
    ui.on_ribbon_key(|by| {
        with(|s, ui| step(s, ui, by));
    });
    ui.on_stacks_moved(|| {
        with(|s, ui| {
            if s.view == 0 && s.scale > 0 {
                show_stacks(s, ui);
            }
        });
    });
    let w = ui.as_weak();
    ui.on_ribbon_month(move |y| {
        // (asked for while drawing: never when the state is in use)
        STATE
            .with(|s| {
                let s = s.try_borrow().ok()?;
                let s = s.as_ref()?;
                let i = ribbon_at(&w.upgrade()?, y, marks(s)) as usize;
                if s.scale > 0 {
                    return s.groups.get(i).map(|g| stack_short(s, g));
                }
                s.months.get(i).map(|m| month_short(m.0))
            })
            .unwrap_or_default()
            .into()
    });
}

/// So many months on, or back when negative.
fn step(s: &mut State, ui: &PhotosWindow, by: i32) {
    if by == 0 {
        return;
    }
    if s.scale > 0 {
        // (a row at a time: those beside each other are on screen together)
        let mut rows = stack_tops(s, ui);
        rows.dedup();
        let to = months_on(&rows, -ui.get_stacks_y(), by);
        ui.set_stacks_y(-to.min(ui.get_stacks_most()));
    } else {
        let to = months_on(&month_tops(s), s.scroll, by).min(most_scroll(s, ui));
        go_to(s, ui, to);
    }
}

/// How many marks there are.
fn marks(s: &State) -> usize {
    if s.scale > 0 {
        s.groups.len()
    } else {
        s.months.len()
    }
}

/// The month or year a stack is of. (See `groups`.)
fn stack_key(g: &FolderEntry) -> i32 {
    g.prefix.parse().unwrap_or(0)
}

/// "Dec 2026", or "2026" in Years.
fn stack_short(s: &State, g: &FolderEntry) -> String {
    if s.scale == 2 {
        g.name.clone()
    } else {
        month_short(stack_key(g))
    }
}

/// How far down each stack's row starts.
fn stack_tops(s: &State, ui: &PhotosWindow) -> Vec<f32> {
    let cols = ui.get_stacks_cols().max(1) as usize;
    let row = |i: usize| (i / cols) as f32 * ui.get_stacks_tall();
    (0..s.groups.len()).map(row).collect()
}

/// The ribbon beside the stacks of Months and Years: all those on screen are lit.
pub(super) fn show_stacks(s: &State, ui: &PhotosWindow) {
    let marks: Vec<(i32, u64)> = s
        .groups
        .iter()
        .map(|g| {
            let key = stack_key(g);
            let year = if s.scale == 2 {
                key
            } else {
                key.div_euclid(12)
            };
            (year, g.photos + g.videos)
        })
        .collect();
    let (from, seen) = (-ui.get_stacks_y(), ui.get_stacks_seen());
    // (on screen: its middle is)
    let tops = stack_tops(s, ui);
    let middle = ui.get_stacks_tall() / 2.0;
    let first = tops.partition_point(|t| t + middle < from);
    let end = tops.partition_point(|t| t + middle < from + seen);
    let name = s.groups.get(first).map(|g| stack_short(s, g));
    ui.set_lens(name.unwrap_or_default().into());
    draw(ui, &marks, first..end);
}

/// Where the timeline goes for so many months on from here, or back.
fn months_on(tops: &[f32], from: f32, by: i32) -> f32 {
    let n = by.unsigned_abs() as usize;
    if by > 0 {
        let next = tops.partition_point(|t| *t <= from + 1.0);
        tops.get(next + n - 1).copied().unwrap_or(f32::MAX)
    } else {
        // (up goes to the start of this month first, then to the ones before)
        let before = tops.partition_point(|t| *t < from - 1.0);
        before.checked_sub(n).map_or(0.0, |i| tops[i])
    }
}

/// Where the ribbon's marks start, from the window's top, and how far down they go.
fn ribbon_span(ui: &PhotosWindow) -> (f32, f32) {
    let top = ui.get_grid_top() + 24.0;
    (top, (ui.get_win_height() - top - 60.0).max(100.0))
}

/// Which month a point on the ribbon is at (2.5: halfway between the third and fourth marks).
/// `y`: from the timeline's top, as the pointer has it.
fn ribbon_at(ui: &PhotosWindow, y: f32, months: usize) -> f32 {
    let (top, h) = ribbon_span(ui);
    on_mark((y + ui.get_grid_top() - top) / h, h, months)
}

/// `along`: part of the ribbon's height. A few pixels beside a mark count as on it.
fn on_mark(along: f32, h: f32, months: usize) -> f32 {
    let gaps = months.saturating_sub(1) as f32;
    let at = along.clamp(0.0, 1.0) * gaps;
    let near = (5.0 * gaps / h).min(0.3);
    if (at - at.round()).abs() <= near {
        at.round()
    } else {
        at
    }
}

/// How far down the timeline each month starts.
fn month_tops(s: &State) -> Vec<f32> {
    s.months
        .iter()
        .map(|m| {
            let i = s.layout.tiles.partition_point(|t| t.index < m.3);
            let y = s.layout.tiles.get(i).map_or(0.0, |t| t.y);
            // (the very first one: all the way up)
            if m.3 == 0 { 0.0 } else { (y - 30.0).max(0.0) }
        })
        .collect()
}

/// Where to scroll for a point on the ribbon: between two marks, that far between the months.
fn scroll_for(tops: &[f32], at: f32, most: f32) -> f32 {
    let i = at.max(0.0) as usize;
    let Some(&a) = tops.get(i) else { return 0.0 };
    // (the last mark is the end of the timeline)
    if i + 1 >= tops.len() {
        return if i == 0 { a.min(most) } else { most };
    }
    (a + (tops[i + 1] - a) * at.fract()).min(most)
}

/// The ribbon beside every photo: a mark per month.
pub(super) fn show(s: &State, ui: &PhotosWindow, here: usize) {
    let marks: Vec<(i32, u64)> = s
        .months
        .iter()
        .map(|m| (m.0.div_euclid(12), m.1 + m.2))
        .collect();
    draw(ui, &marks, here..here + 1);
}

/// The marks, by year and number of photos (longer = more), years labelled, newest at the top.
fn draw(ui: &PhotosWindow, marks: &[(i32, u64)], here: std::ops::Range<usize>) {
    let (top, h) = ribbon_span(ui);
    let n = marks.len().max(2) as f32 - 1.0;
    let most = marks.iter().map(|m| m.1).max().unwrap_or(1).max(1) as f32;
    let mut last_year = None;
    let mut last_label_y = f32::NEG_INFINITY;
    let bars: Vec<Bar> = marks
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let year = m.0;
            let y = top + h * i as f32 / n;
            // (a year's label only where there's room for it: never on top of the one before)
            let label = if last_year != Some(year) && y - last_label_y >= 26.0 {
                last_label_y = y;
                year.to_string()
            } else {
                String::new()
            };
            last_year = Some(year);
            Bar {
                y,
                w: 8.0 + 22.0 * (m.1 as f32).ln_1p() / most.ln_1p(),
                year: label.into(),
                here: here.contains(&i),
            }
        })
        .collect();
    let mut bars = bars;
    let lens_y = bars.get(here.start).map(|b| b.y - 13.0).unwrap_or(131.0);
    // (the date beside the ribbon would cover a year this close to it)
    for b in &mut bars {
        if (b.y - 13.0 - lens_y).abs() < 22.0 {
            b.year = "".into();
        }
    }
    ui.set_lens_y(lens_y);
    ui.set_bars(ModelRc::new(VecModel::from(bars)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wheel_steps_through_months() {
        let start = std::time::Instant::now();
        let mut w = Wheel::default();
        assert_eq!(w.months(-60.0, start), 1);
        let later = start + std::time::Duration::from_secs(1);
        let mut fine = Wheel::default();
        let n: i32 = (0..8).map(|_| fine.months(-7.5, later)).sum();
        assert!((1..=2).contains(&n), "eight eighths: {n}");
        let tops = [0.0, 100.0, 400.0, 1000.0];
        assert_eq!(months_on(&tops, 0.0, 1), 100.0);
        assert_eq!(months_on(&tops, 0.0, 3), 1000.0);
        assert_eq!(months_on(&tops, 0.0, 9), f32::MAX);
        assert_eq!(months_on(&tops, 450.0, -1), 400.0);
        assert_eq!(months_on(&tops, 400.0, -1), 100.0);
        assert_eq!(months_on(&tops, 400.0, -9), 0.0);
    }

    #[test]
    fn the_ribbon_goes_where_it_is_clicked() {
        let tops = [0.0, 100.0, 400.0, 1000.0];
        let to = |at| scroll_for(&tops, at, 1200.0);
        assert_eq!(to(0.0), 0.0, "the top is the top");
        assert_eq!((to(1.0), to(2.0)), (100.0, 400.0));
        assert_eq!(to(1.5), 250.0, "between two marks");
        assert_eq!(to(3.0), 1200.0, "and the end the end");
        assert_eq!(scroll_for(&tops, 2.0, 300.0), 300.0);
        assert_eq!(on_mark(0.334, 900.0, 4), 1.0, "nearly on the mark is on it");
        assert_eq!(on_mark(0.5, 900.0, 4), 1.5);
        assert_eq!(on_mark(7.0, 900.0, 4), 3.0);
        assert_eq!(on_mark(0.5, 900.0, 0), 0.0);
        assert_eq!(scroll_for(&[], 1.0, 50.0), 0.0);
        assert_eq!(scroll_for(&[0.0], 0.0, 50.0), 0.0);
    }

    /// Months and Years have a ribbon too. (The window is 1600 by 1000, the ribbon at its right.)
    #[test]
    fn months_and_years_have_a_ribbon() {
        use slint::Model;
        let ui = pretend::window(false);
        connect(&ui);
        // (eight years, every month of them, newest first)
        let months: Vec<_> = (2019 * 12..2027 * 12).rev().map(|m| (m, 5, 0, 0)).collect();
        let look = |scale| {
            with(|s, ui| {
                s.months = months.clone();
                s.scale = scale;
                super::super::show(s, ui);
            });
            pretend::turn();
            let bars: Vec<Bar> = ui.get_bars().iter().collect();
            bars
        };
        let lit = || {
            let bars = ui.get_bars();
            let lit: Vec<usize> = (0..bars.row_count())
                .filter(|&i| bars.row_data(i).unwrap().here)
                .collect();
            (lit[0], lit[lit.len() - 1])
        };
        let bars = look(1);
        assert_eq!(bars.len(), 96, "a mark for each month");
        assert_eq!(ui.get_lens(), month_short(2026 * 12 + 11));
        assert_eq!(lit().0, 0);
        assert!(lit().1 < 30, "those on screen: {:?}", lit());
        assert!(bars.iter().any(|b| b.year == "2023"));
        // its last mark: the end
        pretend::drag(&ui, &[(1550.0, 985.0)]);
        let end = ui.get_stacks_y();
        assert!(end < -1000.0, "{end}");
        assert_eq!(lit().1, 95);
        // in the middle, and taken along to the top
        pretend::drag(&ui, &[(1550.0, bars[48].y + 1.0)]);
        let half = ui.get_stacks_y();
        assert!(half > end && half < 0.0, "{half}");
        assert!(lit().0 <= 48 && lit().1 >= 48, "{:?}", lit());
        pretend::drag(&ui, &[(1550.0, 600.0), (1550.0, 300.0), (1550.0, 60.0)]);
        assert_eq!(ui.get_stacks_y(), 0.0);
        assert_eq!(lit().0, 0);
        // Up and Down go a row at a time after the ribbon was used, until the page was
        let row = ui.get_stacks_tall();
        pretend::key(&ui, slint::platform::Key::DownArrow);
        pretend::turn();
        assert_eq!(ui.get_stacks_y(), -row);
        pretend::key(&ui, slint::platform::Key::DownArrow);
        pretend::key(&ui, slint::platform::Key::UpArrow);
        pretend::key(&ui, slint::platform::Key::UpArrow);
        pretend::turn();
        assert_eq!(ui.get_stacks_y(), 0.0);
        look(2);
        look(1);
        // the arrow keys take the lit marks along
        for _ in 0..4 {
            pretend::key(&ui, slint::platform::Key::DownArrow);
        }
        std::thread::sleep(std::time::Duration::from_millis(300));
        pretend::turn();
        pretend::turn();
        assert!(lit().0 > 0, "{:?}", lit());
        // the years: all of them fit, and all are lit
        let bars = look(2);
        let years: Vec<_> = bars.iter().filter(|b| !b.year.is_empty()).collect();
        assert_eq!((bars.len(), lit()), (8, (0, 7)));
        // (the newest one's is on the label beside it)
        assert_eq!((years.len(), ui.get_lens().as_str()), (7, "2026"));
        // and every photo as it was
        assert_eq!(ui.invoke_ribbon_month(0.0), "2026");
        assert_eq!(look(0).len(), 0, "no photos, no ribbon");
    }
}
