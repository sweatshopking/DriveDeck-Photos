// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What's worth seeing again: today's date in earlier years, trips, people through the years,
//! places you keep going back to, big days. Worked out here, from dates, places and names alone;
//! which ones are shown changes from day to day, and stays the same all day.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{Datelike, Days, NaiveDate};

use crate::places::km;

#[derive(Debug, Clone, PartialEq)]
pub enum What {
    /// Today's date (or nearly), this many years ago.
    Years(i32),
    /// Days in a row away from home: where, the first and the last.
    Trip(String, NaiveDate, NaiveDate),
    /// Someone, by name: the first year and the last.
    Person(String, i32, i32),
    /// A place that isn't home, in several years.
    Again(String, i32, i32),
    /// A day with far more photos than usual, and where.
    BigDay(NaiveDate, String),
    /// This month (0 is January) in earlier years.
    Month(u32),
    /// What you love of a year.
    Best(i32),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Memory {
    pub what: What,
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
    let mut out: Vec<(i32, Vec<i64>)> = Vec::new();
    for (years, off, id) in near {
        if exact && off > 0 {
            continue;
        }
        match out.iter_mut().find(|m| m.0 == years) {
            Some(m) => m.1.push(id),
            None => out.push((years, vec![id])),
        }
    }
    out.sort_by_key(|m| m.0);
    let memory = |(years, items)| Memory {
        what: What::Years(years),
        items,
    };
    (out.into_iter().map(memory).collect(), exact)
}

/// A photo as the rest looks at it.
#[derive(Debug, Clone, Copy)]
pub struct Photo<'a> {
    pub id: i64,
    pub day: NaiveDate,
    /// The day is when it was taken, not only when the file was last changed.
    pub dated: bool,
    pub at: Option<(f64, f64)>,
    /// "Medina, Washington, United States", or "" when it isn't known.
    pub place: &'a str,
    pub loved: bool,
}

/// Further than this from where most photos of that time are taken is away.
const AWAY_KM: f64 = 80.0;
/// A run of days away with this many days in between without a place is still the same trip.
const PAUSE: i64 = 3;
/// Longer than this isn't a trip: you lived there.
const LONGEST: i64 = 90;
const LEAST: usize = 10;

/// Everything besides today's date, the ones to show first. `photos`: newest first. `people`: names,
/// and the photos they're in.
pub fn more(photos: &[Photo], people: &[(&str, &HashSet<i64>)], today: NaiveDate) -> Vec<Memory> {
    let photos: Vec<Photo> = photos
        .iter()
        .filter(|p| p.dated && p.day <= today)
        .copied()
        .collect();
    let turn = i64::from(today.num_days_from_ce());
    let homes = Homes::of(&photos);
    let trips = trips(&photos, &homes, today);
    let mut on_trips: HashSet<i64> = HashSet::new();
    for t in &trips {
        on_trips.extend(&t.items);
    }
    // (a trip that was at this time of the year goes first)
    let (season, others): (Vec<&Memory>, Vec<&Memory>) =
        trips.iter().partition(|t| in_season(&t.what, today));
    let mut out: Vec<Memory> = Vec::new();
    let mut first: Vec<Memory> = Vec::new();
    first.extend(one(&season, turn).map(|t| (*t).clone()));
    first.extend(one(&others, turn).map(|t| (*t).clone()));
    let mut trips = first.into_iter();
    out.extend(trips.next());
    // (the others take turns at being next: a narrow window shows only a few)
    let mut rest: Vec<Memory> = [
        one(&named(&photos, people), turn).cloned(),
        one(&again(&photos, &homes), turn).cloned(),
        one(&big_days(&photos, &on_trips, today), turn).cloned(),
        month(&photos, today),
        one(&best(&photos, today), turn).cloned(),
        trips.next(),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !rest.is_empty() {
        let by = turn.rem_euclid(rest.len() as i64) as usize;
        rest.rotate_left(by);
    }
    out.extend(rest);
    out
}

/// Today's one of several.
fn one<T>(of: &[T], turn: i64) -> Option<&T> {
    of.get(turn.checked_rem_euclid(of.len() as i64)? as usize)
}

/// Where you were at home, by quarter of a year: people move.
struct Homes {
    by: HashMap<i32, (f64, f64)>,
    all: Option<(f64, f64)>,
}

type Cell = (i32, i32);

/// The middle of the place with the most different days, and how many days it was.
fn middle(days: &HashMap<Cell, (usize, f64, f64)>) -> Option<(f64, f64)> {
    let around = |c: Cell| {
        let mut sum = (0, 0.0, 0.0);
        for (a, b) in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (a, b))) {
            if let Some(x) = days.get(&(c.0 + a, c.1 + b)) {
                sum = (sum.0 + x.0, sum.1 + x.1, sum.2 + x.2);
            }
        }
        sum
    };
    let best = days
        .keys()
        .map(|c| (around(*c), *c))
        .max_by_key(|(s, c)| (s.0, *c))?
        .0;
    // (a handful of days says nothing about where home is)
    (best.0 >= 8).then_some((best.1 / best.0 as f64, best.2 / best.0 as f64))
}

impl Homes {
    fn of(photos: &[Photo]) -> Self {
        let cell = |at: (f64, f64)| ((at.0 * 4.0).floor() as i32, (at.1 * 4.0).floor() as i32);
        // (each day counts once for a place, however many photos it has)
        let mut seen: HashSet<(NaiveDate, Cell)> = HashSet::new();
        let mut quarters: HashMap<i32, HashMap<Cell, (usize, f64, f64)>> = HashMap::new();
        for p in photos {
            let Some(at) = p.at else { continue };
            if seen.insert((p.day, cell(at))) {
                let q = quarters.entry(quarter(p.day)).or_default();
                let c = q.entry(cell(at)).or_default();
                *c = (c.0 + 1, c.1 + at.0, c.2 + at.1);
            }
        }
        let sum = |of: &mut dyn Iterator<Item = i32>| {
            let mut all: HashMap<Cell, (usize, f64, f64)> = HashMap::new();
            for (c, x) in of.filter_map(|q| quarters.get(&q)).flatten() {
                let a = all.entry(*c).or_default();
                *a = (a.0 + x.0, a.1 + x.1, a.2 + x.2);
            }
            middle(&all)
        };
        let by = quarters
            .keys()
            .filter_map(|q| Some((*q, sum(&mut (q - 2..=q + 2))?)))
            .collect();
        let all = sum(&mut quarters.keys().copied());
        Homes { by, all }
    }

    /// None: it isn't known where home was.
    fn away(&self, p: &Photo) -> Option<bool> {
        let home = self.by.get(&quarter(p.day)).copied().or(self.all)?;
        Some(km(home, p.at?) > AWAY_KM)
    }
}

fn quarter(d: NaiveDate) -> i32 {
    d.year() * 4 + d.month0() as i32 / 3
}

/// All of them, for albums: a weekend too, and as soon as it's over.
pub fn all_trips(photos: &[Photo], today: NaiveDate) -> Vec<Memory> {
    trips_of(photos, &Homes::of(photos), today, 1, 2)
}

/// The latest first.
fn trips(photos: &[Photo], homes: &Homes, today: NaiveDate) -> Vec<Memory> {
    // (over for two weeks: it's a memory by then)
    trips_of(photos, homes, today, 2, 14)
}

/// Those of so many nights or more, that ended so many days ago or more.
fn trips_of(
    photos: &[Photo],
    homes: &Homes,
    today: NaiveDate,
    nights: i64,
    ago: i64,
) -> Vec<Memory> {
    // each day: photos away, and at home
    let mut days: BTreeMap<NaiveDate, (usize, usize)> = BTreeMap::new();
    for p in photos {
        if let Some(away) = homes.away(p) {
            let d = days.entry(p.day).or_default();
            if away { d.0 += 1 } else { d.1 += 1 }
        }
    }
    let mut runs: Vec<(NaiveDate, NaiveDate)> = Vec::new();
    let mut going = false;
    for (day, (away, home)) in days {
        if away <= home {
            going = false;
            continue;
        }
        match runs.last_mut() {
            Some(r) if going && (day - r.1).num_days() <= PAUSE => r.1 = day,
            _ => runs.push((day, day)),
        }
        going = true;
    }
    runs.retain(|(a, b)| {
        (nights..LONGEST).contains(&(*b - *a).num_days()) && (today - *b).num_days() >= ago
    });
    let mut of: Vec<Vec<&Photo>> = vec![Vec::new(); runs.len()];
    for p in photos {
        let i = runs.partition_point(|r| r.1 < p.day);
        if runs.get(i).is_some_and(|r| r.0 <= p.day) && homes.away(p) != Some(false) {
            of[i].push(p);
        }
    }
    let mut out: Vec<Memory> = runs
        .into_iter()
        .zip(of)
        .filter(|(_, of)| of.len() >= LEAST)
        .filter_map(|((a, b), of)| {
            Some(Memory {
                what: What::Trip(whereabouts(&of)?, a, b),
                items: of.iter().map(|p| p.id).collect(),
            })
        })
        .collect();
    out.reverse();
    out
}

/// What a trip's place is called: the town most of it was in, else the region, the country, or
/// the two countries.
fn whereabouts(of: &[&Photo]) -> Option<String> {
    let names: Vec<Vec<&str>> = of
        .iter()
        .filter(|p| !p.place.is_empty())
        .map(|p| p.place.split(", ").collect())
        .collect();
    type Part<'a> = &'a dyn Fn(&[&str]) -> Option<String>;
    let most = |part: Part| {
        let mut n: HashMap<String, usize> = HashMap::new();
        for name in names.iter().filter_map(|v| part(v)) {
            *n.entry(name).or_default() += 1;
        }
        let mut n: Vec<_> = n.into_iter().collect();
        n.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        n
    };
    let parts: [Part; 3] = [
        &|v| (v.len() > 2).then(|| v[0].to_string()),
        &|v| (v.len() > 1).then(|| v[v.len() - 2].to_string()),
        &|v| v.last().map(|c| c.to_string()),
    ];
    for part in parts {
        if let Some((name, n)) = most(part).into_iter().next()
            && n * 10 >= names.len() * 6
        {
            return Some(name);
        }
    }
    let two: Vec<String> = most(parts[2]).into_iter().take(2).map(|c| c.0).collect();
    (!two.is_empty()).then(|| two.join(", "))
}

/// Whether it was at this time of the year, a week more or less, in an earlier year.
fn in_season(what: &What, today: NaiveDate) -> bool {
    let What::Trip(_, a, b) = what else {
        return false;
    };
    (a.year()..=b.year() + 1).any(|y| {
        let same = today
            .with_year(y)
            .or_else(|| NaiveDate::from_ymd_opt(y, 2, 28));
        y < today.year()
            && same.is_some_and(|d| (*a - d).num_days() <= 7 && (d - *b).num_days() <= 7)
    })
}

/// Of each year up to so many: what you love, else spread over the year. In the order given.
fn some_of_each(of: &[&Photo], each: usize) -> Vec<i64> {
    let mut years: BTreeMap<i32, Vec<&Photo>> = BTreeMap::new();
    for p in of {
        years.entry(p.day.year()).or_default().push(p);
    }
    let mut keep: HashSet<i64> = HashSet::new();
    for v in years.values() {
        let (loved, others): (Vec<&Photo>, Vec<&Photo>) = v.iter().partition(|p| p.loved);
        for (from, room) in [(&loved, each), (&others, each.saturating_sub(loved.len()))] {
            let n = room.min(from.len());
            keep.extend((0..n).map(|i| from[i * from.len() / n].id));
        }
    }
    of.iter()
        .map(|p| p.id)
        .filter(|i| keep.contains(i))
        .collect()
}

fn years_of(of: &[&Photo]) -> (usize, i32, i32) {
    let years: HashSet<i32> = of.iter().map(|p| p.day.year()).collect();
    let first = years.iter().min().copied().unwrap_or_default();
    let last = years.iter().max().copied().unwrap_or_default();
    (years.len(), first, last)
}

/// Those with a name, seen in three years or more.
fn named(photos: &[Photo], people: &[(&str, &HashSet<i64>)]) -> Vec<Memory> {
    let mut out: Vec<Memory> = Vec::new();
    for (name, items) in people.iter().filter(|p| !p.0.is_empty()) {
        let of: Vec<&Photo> = photos.iter().filter(|p| items.contains(&p.id)).collect();
        let (years, first, last) = years_of(&of);
        if years >= 3 && of.len() >= LEAST {
            out.push(Memory {
                what: What::Person(name.to_string(), first, last),
                items: some_of_each(&of, 8),
            });
        }
    }
    out.sort_by(|a, b| format!("{:?}", a.what).cmp(&format!("{:?}", b.what)));
    out
}

/// Towns away from home with photos of three years or more.
fn again(photos: &[Photo], homes: &Homes) -> Vec<Memory> {
    let mut towns: BTreeMap<&str, Vec<&Photo>> = BTreeMap::new();
    for p in photos {
        if p.place.split(", ").count() > 2 && homes.away(p) == Some(true) {
            towns.entry(p.place).or_default().push(p);
        }
    }
    let memory = |(place, of): (&str, Vec<&Photo>)| {
        let (years, first, last) = years_of(&of);
        (years >= 3 && of.len() >= LEAST).then(|| Memory {
            what: What::Again(
                place.split(", ").next().unwrap_or_default().to_string(),
                first,
                last,
            ),
            items: some_of_each(&of, 12),
        })
    };
    towns.into_iter().filter_map(memory).collect()
}

/// Days of earlier years with six times as many photos as an ordinary one, and thirty at least.
fn big_days(photos: &[Photo], on_trips: &HashSet<i64>, today: NaiveDate) -> Vec<Memory> {
    let mut days: BTreeMap<NaiveDate, Vec<&Photo>> = BTreeMap::new();
    for p in photos {
        days.entry(p.day).or_default().push(p);
    }
    let mut sizes: Vec<usize> = days.values().map(Vec::len).collect();
    sizes.sort_unstable();
    let usual = sizes.get(sizes.len() / 2).copied().unwrap_or(0);
    let mut out: Vec<Memory> = days
        .into_iter()
        .filter(|(d, of)| {
            d.year() < today.year()
                && of.len() >= (usual * 6).max(30)
                && !on_trips.contains(&of[0].id)
        })
        .map(|(d, of)| Memory {
            what: What::BigDay(d, whereabouts(&of).unwrap_or_default()),
            items: of.iter().map(|p| p.id).collect(),
        })
        .collect();
    // (the biggest are the ones: a hundred of them would hardly be big days)
    out.sort_by_key(|m| std::cmp::Reverse(m.items.len()));
    out.truncate(40);
    out
}

/// This month in earlier years, two or more of them.
fn month(photos: &[Photo], today: NaiveDate) -> Option<Memory> {
    let of: Vec<&Photo> = photos
        .iter()
        .filter(|p| p.day.month() == today.month() && p.day.year() < today.year())
        .collect();
    (years_of(&of).0 >= 2 && of.len() >= LEAST).then(|| Memory {
        what: What::Month(today.month0()),
        items: some_of_each(&of, 10),
    })
}

/// What you love of each earlier year (and of this one, once it's nearly over).
fn best(photos: &[Photo], today: NaiveDate) -> Vec<Memory> {
    let mut years: BTreeMap<i32, Vec<i64>> = BTreeMap::new();
    let over = |y: i32| y < today.year() || (today.month() == 12 && today.day() >= 15);
    for p in photos.iter().filter(|p| p.loved && over(p.day.year())) {
        years.entry(p.day.year()).or_default().push(p.id);
    }
    years.retain(|_, v| v.len() >= 6);
    years
        .into_iter()
        .rev()
        .map(|(y, items)| Memory {
            what: What::Best(y),
            items,
        })
        .collect()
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
        let years = |m: Memory| match m.what {
            What::Years(y) => (y, m.items),
            w => panic!("{w:?}"),
        };
        (m.into_iter().map(years).collect(), exact)
    }

    const HOME: (f64, f64) = (47.62, -122.37);
    const PARIS: (f64, f64) = (48.86, 2.35);
    const SEATTLE: &str = "Seattle, Washington, United States";

    /// Photos of some days, from `from` on: how many a day, and where.
    fn taken(
        out: &mut Vec<Photo<'static>>,
        from: NaiveDate,
        days: u64,
        each: usize,
        at: Option<(f64, f64)>,
        place: &'static str,
    ) {
        for n in 0..days {
            for _ in 0..each {
                out.push(Photo {
                    id: out.len() as i64,
                    day: from + Days::new(n),
                    dated: true,
                    at,
                    place,
                    loved: false,
                });
            }
        }
    }

    fn sorted(mut v: Vec<Photo<'static>>) -> Vec<Photo<'static>> {
        v.sort_by_key(|p| std::cmp::Reverse((p.day, p.id)));
        v
    }

    fn found(v: &[Photo], today: NaiveDate) -> Vec<What> {
        let t = trips(v, &Homes::of(v), today);
        t.into_iter().map(|m| m.what).collect()
    }

    #[test]
    fn trips_are_days_in_a_row_away_from_home() {
        let mut v = Vec::new();
        for m in 1..=12 {
            taken(&mut v, d(2024, m, 1), 3, 2, Some(HOME), SEATTLE);
        }
        // a week in Paris, with a day without a place in it, and photos from a camera without any
        taken(
            &mut v,
            d(2024, 6, 10),
            3,
            4,
            Some(PARIS),
            "Paris, Ile-de-France, France",
        );
        taken(&mut v, d(2024, 6, 13), 1, 2, None, "");
        taken(
            &mut v,
            d(2024, 6, 14),
            3,
            4,
            Some(PARIS),
            "Paris, Ile-de-France, France",
        );
        // a day out, and two photos: neither is one
        taken(
            &mut v,
            d(2024, 9, 10),
            1,
            40,
            Some((45.52, -122.68)),
            "Portland, Oregon, United States",
        );
        taken(
            &mut v,
            d(2024, 10, 10),
            3,
            1,
            Some(PARIS),
            "Paris, Ile-de-France, France",
        );
        let v = sorted(v);
        let paris = What::Trip("Paris".into(), d(2024, 6, 10), d(2024, 6, 16));
        assert_eq!(found(&v, d(2026, 1, 5)), std::slice::from_ref(&paris));
        let t = &trips(&v, &Homes::of(&v), d(2026, 1, 5))[0];
        assert_eq!(t.items.len(), 26, "those without a place too");
        assert_eq!(found(&v, d(2024, 6, 20)), [], "hardly back yet");
        assert!(in_season(&paris, d(2026, 6, 5)) && in_season(&paris, d(2026, 6, 20)));
        assert!(!in_season(&paris, d(2026, 8, 5)) && !in_season(&paris, d(2024, 6, 12)));
        assert_eq!(
            all_trips(&v, d(2024, 6, 20)).len(),
            1,
            "but its album can be made"
        );
        assert_eq!(all_trips(&v, d(2024, 6, 17)), [], "maybe it isn't over");
        // nothing says where home is
        assert_eq!(found(&v[v.len() - 4..], d(2026, 1, 5)), []);
        assert_eq!(more(&[], &[], d(2026, 1, 5)), []);
    }

    #[test]
    fn moving_house_isnt_a_trip() {
        let mut v = Vec::new();
        for y in [2015, 2016, 2017] {
            for m in 1..=12 {
                taken(
                    &mut v,
                    d(y, m, 3),
                    4,
                    3,
                    Some(PARIS),
                    "Paris, Ile-de-France, France",
                );
            }
        }
        for y in [2018, 2019, 2020, 2021] {
            for m in 1..=12 {
                taken(&mut v, d(y, m, 3), 4, 3, Some(HOME), SEATTLE);
            }
        }
        // back for a visit
        taken(
            &mut v,
            d(2020, 7, 10),
            8,
            5,
            Some(PARIS),
            "Paris, Ile-de-France, France",
        );
        let v = sorted(v);
        assert_eq!(
            found(&v, d(2026, 1, 5)),
            [What::Trip("Paris".into(), d(2020, 7, 10), d(2020, 7, 17))]
        );
    }

    #[test]
    fn a_trip_is_called_after_what_most_of_it_was() {
        let name = |places: &[&'static str]| {
            let mut v = Vec::new();
            for p in places {
                taken(&mut v, d(2024, 1, 1), 1, 1, Some(PARIS), p);
            }
            whereabouts(&v.iter().collect::<Vec<_>>())
        };
        let (a, b, c) = (
            "Banff, Alberta, Canada",
            "Jasper, Alberta, Canada",
            "Tofino, British Columbia, Canada",
        );
        assert_eq!(name(&[a, a, b]).unwrap(), "Banff");
        assert_eq!(name(&[a, b]).unwrap(), "Alberta");
        assert_eq!(name(&[a, b, c, c]).unwrap(), "Canada");
        assert_eq!(
            name(&[
                a,
                c,
                "Oslo, Oslo County, Norway",
                "Bergen, Vestland, Norway"
            ])
            .unwrap(),
            "Canada, Norway"
        );
        assert_eq!(name(&[""]), None);
    }

    #[test]
    fn people_places_big_days_months_and_favourites() {
        let mut v = Vec::new();
        for y in 2020..=2025 {
            for m in 1..=12 {
                taken(&mut v, d(y, m, 2), 4, 1, Some(HOME), SEATTLE);
            }
            taken(
                &mut v,
                d(y, 8, 20),
                1,
                5,
                Some(PARIS),
                "Paris, Ile-de-France, France",
            );
        }
        taken(&mut v, d(2023, 3, 12), 1, 60, Some(HOME), SEATTLE);
        for p in v
            .iter_mut()
            .filter(|p| p.day.year() == 2022 && p.day.month() < 4)
        {
            p.loved = true;
        }
        let v = sorted(v);
        let ann: HashSet<i64> = v
            .iter()
            .filter(|p| p.day.month() == 5)
            .map(|p| p.id)
            .collect();
        let few: HashSet<i64> = ann.iter().take(3).copied().collect();
        let today = d(2026, 5, 9);
        let all = more(&v, &[("Ann", &ann), ("Bob", &few), ("", &ann)], today);
        let has = |w: What| all.iter().any(|m| m.what == w);
        assert!(has(What::Person("Ann".into(), 2020, 2025)));
        assert!(has(What::Again("Paris".into(), 2020, 2025)));
        assert!(has(What::BigDay(d(2023, 3, 12), "Seattle".into())));
        assert!(has(What::Month(4)) && has(What::Best(2022)));
        assert_eq!(all.len(), 5, "{all:?}");
        assert_eq!(
            more(&v, &[("Ann", &ann)], today).len(),
            5,
            "the same all day"
        );
        let next = more(&v, &[("Ann", &ann)], today + Days::new(1));
        assert_ne!(next[0], all[0], "others come first tomorrow");
        // not when the photo doesn't say when it was taken
        let undated: Vec<Photo> = v.iter().map(|p| Photo { dated: false, ..*p }).collect();
        assert_eq!(more(&undated, &[("Ann", &ann)], today), []);
    }

    #[test]
    #[ignore = "how long a big library takes"]
    fn many_photos() {
        let mut v = Vec::new();
        for n in 0..5000 {
            let away = n % 40 > 33;
            let (at, place) = if away {
                (
                    (PARIS.0 + f64::from(n % 7), PARIS.1),
                    "Paris, Ile-de-France, France",
                )
            } else {
                (HOME, SEATTLE)
            };
            taken(
                &mut v,
                d(2010, 1, 1) + Days::new(n as u64),
                1,
                12,
                Some(at),
                place,
            );
        }
        let v = sorted(v);
        let t = std::time::Instant::now();
        let n = more(&v, &[], d(2026, 5, 9)).len();
        println!("{} photos: {n} memories in {:?}", v.len(), t.elapsed());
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
