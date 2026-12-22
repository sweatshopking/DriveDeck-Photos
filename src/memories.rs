// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! On this day: what was photographed on today's date in earlier years.

use chrono::{Datelike, Days, NaiveDate};

/// One earlier year's photos of this day.
#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    pub years: i32,
    /// In the order given (the newest first).
    pub items: Vec<i64>,
}

/// `photos`: each one's number and day, newest first. When no year has anything from the very day,
/// the days beside it count too (three each way): `true` says they're from the very day.
pub fn of(photos: impl Iterator<Item = (i64, NaiveDate)>, today: NaiveDate) -> (Vec<Memory>, bool) {
    let mut near: Vec<(i32, u64, i64)> = Vec::new();
    for (id, day) in photos {
        if day.year() >= today.year() {
            continue;
        }
        // (most photos are nowhere near: told apart without looking at each year)
        let off = day.ordinal().abs_diff(today.ordinal());
        if (6..359).contains(&off) {
            continue;
        }
        if let Some((years, off)) = apart(day, today).filter(|(_, off)| *off <= 3) {
            near.push((years, off, id));
        }
    }
    let exact = near.iter().any(|n| n.1 == 0);
    let mut out: Vec<Memory> = Vec::new();
    for (years, off, id) in near {
        if exact && off > 0 {
            continue;
        }
        match out.iter_mut().find(|m| m.years == years) {
            Some(m) => m.items.push(id),
            None => out.push(Memory {
                years,
                items: vec![id],
            }),
        }
    }
    out.sort_by_key(|m| m.years);
    (out, exact)
}

/// How many years before today's date it was, and how many days beside it. (A 29th of February
/// counts as the 28th in years without one. Around New Year the nearest date is meant: 31 December
/// is a day from 1 January.)
fn apart(day: NaiveDate, today: NaiveDate) -> Option<(i32, u64)> {
    let (a, b) = (
        today.checked_sub_days(Days::new(3))?,
        today.checked_add_days(Days::new(3))?,
    );
    [a.year(), today.year(), b.year()]
        .into_iter()
        .filter_map(|y| {
            let same = day
                .with_year(y)
                .or_else(|| NaiveDate::from_ymd_opt(y, 2, 28))?;
            Some((y - day.year(), (same - today).num_days().unsigned_abs()))
        })
        .filter(|(years, _)| *years > 0)
        .min_by_key(|(_, off)| *off)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    fn years(photos: &[NaiveDate], today: NaiveDate) -> (Vec<(i32, Vec<i64>)>, bool) {
        let all = photos.iter().enumerate().map(|(i, p)| (i as i64, *p));
        let (m, exact) = of(all, today);
        (m.into_iter().map(|m| (m.years, m.items)).collect(), exact)
    }

    #[test]
    fn the_very_day_first() {
        let photos = [
            d(2026, 12, 22),
            d(2025, 12, 22),
            d(2025, 12, 22),
            d(2025, 12, 21),
            d(2019, 12, 22),
            d(2019, 6, 22),
        ];
        let (m, exact) = years(&photos, d(2026, 12, 22));
        assert!(exact);
        assert_eq!(m, [(1, vec![1, 2]), (7, vec![4])]);
    }

    #[test]
    fn else_the_days_beside_it() {
        let photos = [d(2024, 12, 20), d(2023, 12, 26), d(2020, 12, 25)];
        let (m, exact) = years(&photos, d(2026, 12, 22));
        assert!(!exact);
        assert_eq!(m, [(2, vec![0]), (6, vec![2])]);
        assert_eq!(years(&[], d(2026, 12, 22)).0, []);
    }

    #[test]
    fn leap_days_and_new_year() {
        let leap = [d(2024, 2, 29), d(2020, 2, 29)];
        let (m, exact) = years(&leap, d(2026, 2, 28));
        assert!(exact);
        assert_eq!(m, [(2, vec![0]), (6, vec![1])]);
        assert_eq!(
            years(&leap[1..], d(2024, 2, 29)),
            (vec![(4, vec![0])], true)
        );
        // 31 December 2024 is two years before 31 December 2026, so also "two years ago" a day later
        let (m, exact) = years(&[d(2024, 12, 31)], d(2027, 1, 1));
        assert!(!exact);
        assert_eq!(m, [(2, vec![0])]);
        // yesterday, over New Year: not a memory
        assert_eq!(years(&[d(2026, 12, 31)], d(2027, 1, 1)).0, []);
        assert_eq!(years(&[d(2026, 1, 2)], d(2026, 12, 31)).0, []);
    }
}
