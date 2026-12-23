// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a place is called, worked out on this computer: the town, its region and country, and the
//! beaches, parks and landmarks close by, from GeoNames' list (CC BY 4.0). Towns and suburbs are
//! in the app; the whole world's list is a file of its own, read a piece at a time when it's there.
//! tools/make-places.py makes both and describes the format.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

static TOWNS: &[u8] = include_bytes!("../data/places.ddp");

const MAGIC: &[u8] = b"DDPLACE1";
/// A town further than this isn't where the photo was taken; its region and country still are.
const TOWN_KM: f64 = 30.0;
const REGION_KM: f64 = 150.0;
/// The big town a suburb or village belongs to, for search ("Cairns" finds Trinity Beach).
const CITY_KM: f64 = 25.0;
const CITY_THOUSANDS: u32 = 20;

/// What a spot is called.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    /// "Trinity Beach, Queensland, Australia".
    pub town: String,
    /// "Trinity Beach, Smithfield Conservation Park": what's close by, nearest first.
    pub near: String,
    /// Every name it can be found by.
    pub words: String,
}

struct Spot {
    kind: u8,
    name: String,
    lat: f64,
    lon: f64,
    region: Option<u32>,
    country: String,
    thousands: u32,
}

enum Source {
    Inside(&'static [u8]),
    File(File),
}

impl Source {
    fn read(&self, at: u64, len: usize) -> Option<Vec<u8>> {
        match self {
            Source::Inside(b) => {
                let at = usize::try_from(at).ok()?;
                b.get(at..at.checked_add(len)?).map(<[u8]>::to_vec)
            }
            Source::File(f) => {
                if at.checked_add(len as u64)? > f.metadata().ok()?.len() {
                    return None;
                }
                let mut b = vec![0; len];
                f.read_exact_at(&mut b, at).ok()?;
                Some(b)
            }
        }
    }
}

/// A list, open for looking up. Not shared between threads: each opens its own.
pub struct Places {
    source: Source,
    made: u32,
    per_degree: f64,
    countries: HashMap<String, String>,
    regions: HashMap<u32, String>,
    /// (row, column) of each cell, sorted, and where its block is.
    cells: Vec<((i16, i16), u64, u32)>,
    blocks: u64,
    kept: HashMap<(i16, i16), Rc<Vec<Spot>>>,
}

fn unpack(z: &[u8]) -> Option<String> {
    let mut s = String::new();
    // (no cell comes near this: a broken file must not fill the memory)
    flate2::read::ZlibDecoder::new(z)
        .take(64 << 20)
        .read_to_string(&mut s)
        .ok()?;
    Some(s)
}

/// Kilometres between two places close to each other.
pub fn km(a: (f64, f64), b: (f64, f64)) -> f64 {
    let mut dlon = (a.1 - b.1).abs();
    if dlon > 180.0 {
        dlon = 360.0 - dlon;
    }
    let x = dlon * ((a.0 + b.0) / 2.0).to_radians().cos();
    (x * x + (a.0 - b.0).powi(2)).sqrt() * 111.2
}

/// How close something has to be to say the photo was taken there: the list has one point for
/// each, and a beach or a park is wider than a lighthouse.
fn reach(kind: u8) -> f64 {
    match kind {
        b'L' => 0.3,
        b'K' => 1.5,
        b'N' => 1.2,
        _ => 0.0,
    }
}

/// Where the whole world's list is kept.
pub fn world_file() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/places-world.ddp")
}

impl Places {
    /// The whole world's list when it's there, else the app's own.
    pub fn open() -> Option<Self> {
        Self::from_file(&world_file()).or_else(Self::towns)
    }

    pub fn from_file(file: &Path) -> Option<Self> {
        Self::load(Source::File(File::open(file).ok()?))
    }

    pub fn towns() -> Option<Self> {
        Self::load(Source::Inside(TOWNS))
    }

    fn load(source: Source) -> Option<Self> {
        let head = source.read(0, 24)?;
        if &head[..8] != MAGIC {
            return None;
        }
        let n = |i: usize| u32::from_le_bytes(head[i..i + 4].try_into().unwrap());
        let (made, per_degree, names, count) = (n(8), n(12), n(16), n(20));
        if !(1..=100).contains(&per_degree) || names > 16 << 20 || count > 10_000_000 {
            return None;
        }
        let (mut countries, mut regions) = (HashMap::new(), HashMap::new());
        for l in unpack(&source.read(24, names as usize)?)?.lines() {
            let mut f = l.split('\t');
            match (f.next(), f.next(), f.next()) {
                (Some("C"), Some(c), Some(n)) => {
                    countries.insert(c.to_string(), n.to_string());
                }
                (Some("R"), Some(i), Some(n)) => {
                    regions.insert(i.parse().ok()?, n.to_string());
                }
                _ => return None,
            }
        }
        let start = 24 + u64::from(names);
        let table = source.read(start, count as usize * 16)?;
        let cells = table
            .as_chunks::<16>()
            .0
            .iter()
            .map(|e| {
                (
                    (
                        i16::from_le_bytes([e[0], e[1]]),
                        i16::from_le_bytes([e[2], e[3]]),
                    ),
                    u64::from_le_bytes(e[4..12].try_into().unwrap()),
                    u32::from_le_bytes(e[12..16].try_into().unwrap()),
                )
            })
            .collect();
        Some(Places {
            source,
            made,
            per_degree: f64::from(per_degree),
            countries,
            regions,
            cells,
            blocks: start + u64::from(count) * 16,
            kept: HashMap::new(),
        })
    }

    /// Which list this is: names worked out with another one are worked out again.
    pub fn version(&self) -> i64 {
        i64::from(self.made) * 10 + i64::from(matches!(self.source, Source::File(_)))
    }

    fn cell(&mut self, key: (i16, i16)) -> Rc<Vec<Spot>> {
        if let Some(c) = self.kept.get(&key) {
            return c.clone();
        }
        let spots = self.read_cell(key).unwrap_or_default();
        if self.kept.len() >= 200 {
            self.kept.clear();
        }
        let spots = Rc::new(spots);
        self.kept.insert(key, spots.clone());
        spots
    }

    fn read_cell(&self, key: (i16, i16)) -> Option<Vec<Spot>> {
        let i = self.cells.binary_search_by_key(&key, |c| c.0).ok()?;
        let (_, at, len) = self.cells[i];
        let text = unpack(
            &self
                .source
                .read(self.blocks.checked_add(at)?, len as usize)?,
        )?;
        let corner = (
            f64::from(key.0) / self.per_degree,
            f64::from(key.1) / self.per_degree,
        );
        let spot = |l: &str| {
            let mut f = l.split('\t');
            Some(Spot {
                kind: *f.next()?.as_bytes().first()?,
                name: f.next()?.to_string(),
                lat: corner.0 + f.next()?.parse::<f64>().ok()? / 1e4,
                lon: corner.1 + f.next()?.parse::<f64>().ok()? / 1e4,
                region: f.next()?.parse().ok(),
                country: f.next()?.to_string(),
                thousands: f.next()?.parse().unwrap_or(0),
            })
        };
        Some(text.lines().filter_map(spot).collect())
    }

    /// Everything within `far` km, nearest first.
    fn around(&mut self, at: (f64, f64), far: f64, visit: &mut dyn FnMut(f64, &Spot)) {
        let n = self.per_degree;
        let up = far / 111.2;
        // (near the poles every column is close: whole rows there)
        let side = (up / at.0.to_radians().cos().max(0.01)).min(180.0);
        let columns = (360.0 * n) as i32;
        let (c0, c1) = (
            ((at.1 - side) * n).floor() as i32,
            ((at.1 + side) * n).floor() as i32,
        );
        for row in ((at.0 - up) * n).floor() as i32..=((at.0 + up) * n).floor() as i32 {
            for col in c0..=c1.min(c0 + columns - 1) {
                // (over the date line and on)
                let col = (col + columns / 2).rem_euclid(columns) - columns / 2;
                let (Ok(row), Ok(col)) = (i16::try_from(row), i16::try_from(col)) else {
                    continue;
                };
                for s in self.cell((row, col)).iter() {
                    let d = km(at, (s.lat, s.lon));
                    if d <= far {
                        visit(d, s);
                    }
                }
            }
        }
    }

    /// Every town within `far` km: its name, where it is, and its people in thousands.
    pub fn towns_near(&mut self, lat: f64, lon: f64, far: f64) -> Vec<(String, f64, f64, u32)> {
        let mut out = Vec::new();
        self.around((lat, lon), far, &mut |_, s| {
            if s.kind == b'P' {
                out.push((s.name.clone(), s.lat, s.lon, s.thousands));
            }
        });
        out
    }

    /// What it's called there. None far out at sea, or without real coordinates.
    pub fn name(&mut self, lat: f64, lon: f64) -> Option<Place> {
        if !lat.is_finite() || !lon.is_finite() || lat.abs() > 90.0 || lon.abs() > 180.0 {
            return None;
        }
        let at = (lat, lon);
        struct Near {
            km: f64,
            name: String,
            region: Option<u32>,
            country: String,
        }
        let near = |km: f64, s: &Spot| Near {
            km,
            name: s.name.clone(),
            region: s.region,
            country: s.country.clone(),
        };
        let mut town: Option<Near> = None;
        let mut city: Option<(u32, String)> = None;
        let mut close: Vec<(f64, String)> = Vec::new();
        self.around(at, TOWN_KM, &mut |d, s| {
            if s.kind == b'P' {
                if town.as_ref().is_none_or(|t| d < t.km) {
                    town = Some(near(d, s));
                }
                if d <= CITY_KM
                    && s.thousands >= CITY_THOUSANDS
                    && city.as_ref().is_none_or(|c| s.thousands > c.0)
                {
                    city = Some((s.thousands, s.name.clone()));
                }
            } else if d <= reach(s.kind) {
                close.push((d, s.name.clone()));
            }
        });
        let in_town = town.is_some();
        if town.is_none() {
            self.around(at, REGION_KM, &mut |d, s| {
                if s.kind == b'P' && town.as_ref().is_none_or(|t| d < t.km) {
                    town = Some(near(d, s));
                }
            });
        }
        let town = town?;
        let region = town.region.and_then(|r| self.regions.get(&r)).cloned();
        let country = self.countries.get(&town.country).cloned();
        let mut parts: Vec<String> = Vec::new();
        let own = in_town.then(|| town.name.clone());
        // (Singapore, Singapore: once is enough)
        for p in [own, region, country].into_iter().flatten() {
            if !parts.contains(&p) {
                parts.push(p);
            }
        }
        close.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut names: Vec<String> = Vec::new();
        for (_, n) in close {
            if !names.contains(&n) {
                names.push(n);
            }
        }
        let mut words = parts.clone();
        words.extend(city.map(|c| c.1).filter(|c| !parts.contains(c)));
        words.extend(names.iter().cloned());
        // (the town is on its own line already)
        let near: Vec<String> = names
            .into_iter()
            .filter(|n| Some(n) != parts.first())
            .take(3)
            .collect();
        Some(Place {
            town: parts.join(", "),
            near: near.join(", "),
            words: words.join("\n"),
        })
    }
}

/// A town found by its name.
#[derive(Debug, Clone, PartialEq)]
pub struct Town {
    /// "Cairns, Queensland, Australia".
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// Small letters, and the usual accents gone: "malaga" finds Málaga.
pub(crate) fn plain(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à'..='å' | 'ā' | 'ă' | 'ą' | 'ạ' | 'ả' | 'ấ'..='ặ' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'ď' | 'đ' => 'd',
            'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' | 'ẹ'..='ệ' => 'e',
            'ğ' => 'g',
            'ì'..='ï' | 'ī' | 'ı' | 'ỉ' | 'ị' => 'i',
            'ł' => 'l',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò'..='ö' | 'ø' | 'ō' | 'ő' | 'ơ' | 'ọ'..='ợ' => 'o',
            'ř' => 'r',
            'ś' | 'ş' | 'š' | 'ș' => 's',
            'ť' | 'ţ' | 'ț' => 't',
            'ù'..='ü' | 'ū' | 'ů' | 'ű' | 'ư' | 'ụ'..='ự' => 'u',
            'ý' | 'ÿ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            '-' | '’' | '\'' | ',' => ' ',
            c => c,
        })
        // (letters written as one with a mark after it)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .collect()
}

/// The towns whose name starts with what's typed, the biggest first; more words say which one
/// ("paris texas"). Looks through the app's whole list: not on the window's thread.
pub fn find(typed: &str, most: usize) -> Vec<Town> {
    let typed = plain(typed);
    let words: Vec<&str> = typed.split_whitespace().collect();
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let Some(list) = Places::towns() else {
        return Vec::new();
    };
    let mut found: Vec<(bool, u32, Town)> = Vec::new();
    for (key, ..) in &list.cells {
        for s in list.read_cell(*key).unwrap_or_default() {
            if s.kind != b'P' {
                continue;
            }
            let name = plain(&s.name);
            if !name.split_whitespace().any(|w| w.starts_with(first)) {
                continue;
            }
            let mut parts = vec![s.name.clone()];
            for p in [
                s.region.and_then(|r| list.regions.get(&r)),
                list.countries.get(&s.country),
            ]
            .into_iter()
            .flatten()
            {
                if !parts.contains(p) {
                    parts.push(p.clone());
                }
            }
            let shown = parts.join(", ");
            let all = plain(&shown);
            if !words
                .iter()
                .all(|w| all.split_whitespace().any(|a| a.starts_with(w)))
            {
                continue;
            }
            // (its very name first: "Nice", not Nicetown)
            let same = typed.trim() == name || all.starts_with(&format!("{} ", typed.trim()));
            let town = Town {
                name: shown,
                lat: s.lat,
                lon: s.lon,
            };
            found.push((same, s.thousands, town));
        }
    }
    found.sort_by(|a, b| {
        (b.0, b.1)
            .cmp(&(a.0, a.1))
            .then_with(|| a.2.name.cmp(&b.2.name))
    });
    let mut out: Vec<Town> = Vec::new();
    for (_, _, t) in found {
        if out.len() < most && !out.iter().any(|o| o.name == t.name) {
            out.push(t);
        }
    }
    out
}

/// Coordinates, as a map site gives them: "-16.92, 145.77", with N, S, E and W too.
pub fn typed_point(typed: &str) -> Option<(f64, f64)> {
    let t = typed.trim().replace(['°', '(', ')'], " ").to_uppercase();
    let parts: Vec<&str> = match t.split_once([',', ';']) {
        Some((a, b)) => vec![a.trim(), b.trim()],
        None => t.split_whitespace().collect(),
    };
    let [lat, lon] = parts[..] else { return None };
    let one = |s: &str, plus: char, minus: char, most: f64| {
        let n: f64 = s.trim_end_matches([plus, minus]).trim().parse().ok()?;
        let n = if s.ends_with(minus) { -n } else { n };
        (n.is_finite() && n.abs() <= most).then_some(n)
    };
    Some((one(lat, 'N', 'S', 90.0)?, one(lon, 'E', 'W', 180.0)?))
}

/// Photos taken within about 100 metres of each other share one spot, and its names.
pub fn spot(lat: f64, lon: f64) -> (i32, i32) {
    ((lat * 1000.0).round() as i32, (lon * 1000.0).round() as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_big_one_comes_first() {
        for (typed, first) in [
            ("Perth", "Perth, Western Australia, Australia"),
            ("Hobart", "Hobart, Tasmania, Australia"),
            ("paris", "Paris, Île-de-France, France"),
        ] {
            let all: Vec<String> = find(typed, 8).into_iter().map(|t| t.name).collect();
            assert_eq!(all[0], first, "{all:?}");
        }
    }

    #[test]
    fn towns_are_found_by_name_the_biggest_first() {
        let t = std::time::Instant::now();
        let one = |q: &str| {
            find(q, 8)
                .into_iter()
                .next()
                .map(|t| t.name)
                .unwrap_or_default()
        };
        assert_eq!(one("cairns"), "Cairns, Queensland, Australia");
        assert_eq!(one("Paris"), "Paris, Île-de-France, France");
        assert_eq!(one("paris, texas"), "Paris, Texas, United States");
        assert!(one("malaga").starts_with("Málaga"));
        assert!(one("Nice").ends_with("France"));
        assert!(find("  ", 8).is_empty() && find("zzqqx", 8).is_empty());
        println!("each: {:?}", t.elapsed() / 7);
    }

    #[test]
    fn coordinates_can_be_typed() {
        assert_eq!(typed_point("-16.92, 145.77"), Some((-16.92, 145.77)));
        assert!(typed_point("16.92° S 145.77° E").is_none());
        assert_eq!(typed_point("16.92° S, 145.77° E"), Some((-16.92, 145.77)));
        assert_eq!(typed_point("-43.5 172.6"), Some((-43.5, 172.6)));
        for bad in ["", "cairns", "95, 10", "1, 2, 3", "nan, 1", "1984"] {
            assert_eq!(typed_point(bad), None, "{bad}");
        }
    }

    #[test]
    fn names_towns_suburbs_and_their_city() {
        let mut p = Places::towns().unwrap();
        let t = p.name(-16.789, 145.697).unwrap();
        assert_eq!(t.town, "Trinity Beach, Queensland, Australia");
        assert!(t.words.contains("Cairns"), "the city it's part of: {t:?}");
        let t = p.name(48.8583, 2.2945).unwrap();
        assert!(
            t.town.ends_with("France") && t.words.contains("Paris"),
            "{t:?}"
        );
        let t = p.name(1.29, 103.85).unwrap();
        assert_eq!(t.town.matches("Singapore").count(), 1, "{t:?}");
        // over the date line, at the pole, out at sea, nonsense
        assert!(p.name(-16.8, -179.99).unwrap().town.contains("Fiji"));
        assert_eq!(p.name(-90.0, 0.0), None);
        assert_eq!(p.name(-40.0, -120.0), None);
        assert_eq!(p.name(f64::NAN, 0.0), None);
        assert_eq!(p.name(95.0, 0.0), None);
    }

    #[test]
    fn a_broken_list_is_refused_not_trusted() {
        let f = std::env::temp_dir().join(format!("ddp-places-{}", std::process::id()));
        for bytes in [&b"junk"[..], &TOWNS[..20], &TOWNS[..5000], &[0u8; 64][..]] {
            std::fs::write(&f, bytes).unwrap();
            assert!(Places::from_file(&f).is_none());
        }
        // cut short in the blocks: what's left still answers, the rest just isn't known
        std::fs::write(&f, &TOWNS[..TOWNS.len() / 2]).unwrap();
        let mut p = Places::from_file(&f).unwrap();
        let _ = p.name(64.1, -21.9);
        std::fs::remove_file(&f).unwrap();
    }

    #[test]
    fn spots_group_what_is_close() {
        assert_eq!(spot(-16.92012, 145.77014), spot(-16.92043, 145.76981));
        assert_ne!(spot(-16.920, 145.770), spot(-16.922, 145.770));
    }
}
