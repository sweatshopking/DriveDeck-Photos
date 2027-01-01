// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos in the languages it speaks: its own texts (po/, looked up with `tr!`), and dates, times
//! and counts the way each language writes them.

use chrono::{Datelike, Timelike, Weekday};
use drivedeck_core::{i18n, tr};

macro_rules! po {
    ($($l:literal),+) => {
        &[$(($l, include_str!(concat!("../po/", $l, "/LC_MESSAGES/drivedeck-photos.po")))),+]
    };
}
const TEXTS: &[(&str, &str)] = po!(
    "cs", "de", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt_BR", "ru", "sv", "tr", "uk", "zh_CN"
);

/// Before the first text is asked for.
pub fn start() {
    i18n::also_from(TEXTS);
}

/// Once the window is made, before it's shown: its own texts.
pub fn window() {
    if let Err(e) = slint::select_bundled_translation(i18n::language()) {
        crate::note!("The window stays in English: {e}");
    }
}

/// `month0`: 0 is January.
pub fn month(month0: u32) -> String {
    match month0 % 12 {
        0 => tr!("January"),
        1 => tr!("February"),
        2 => tr!("March"),
        3 => tr!("April"),
        4 => tr!("May"),
        5 => tr!("June"),
        6 => tr!("July"),
        7 => tr!("August"),
        8 => tr!("September"),
        9 => tr!("October"),
        10 => tr!("November"),
        _ => tr!("December"),
    }
}

/// "Jan".
fn short(month0: u32) -> String {
    match month0 % 12 {
        0 => tr!("Jan"),
        1 => tr!("Feb"),
        2 => tr!("Mar"),
        3 => tr!("Apr"),
        // (with a dot to tell it from the long one)
        4 => match tr!("May.") {
            t if t == "May." => "May".into(),
            t => t,
        },
        5 => tr!("Jun"),
        6 => tr!("Jul"),
        7 => tr!("Aug"),
        8 => tr!("Sep"),
        9 => tr!("Oct"),
        10 => tr!("Nov"),
        _ => tr!("Dec"),
    }
}

fn weekday(d: Weekday) -> String {
    match d {
        Weekday::Mon => tr!("Mon"),
        Weekday::Tue => tr!("Tue"),
        Weekday::Wed => tr!("Wed"),
        Weekday::Thu => tr!("Thu"),
        Weekday::Fri => tr!("Fri"),
        Weekday::Sat => tr!("Sat"),
        Weekday::Sun => tr!("Sun"),
    }
}

fn long_weekday(d: Weekday) -> String {
    match d {
        Weekday::Mon => tr!("Monday"),
        Weekday::Tue => tr!("Tuesday"),
        Weekday::Wed => tr!("Wednesday"),
        Weekday::Thu => tr!("Thursday"),
        Weekday::Fri => tr!("Friday"),
        Weekday::Sat => tr!("Saturday"),
        Weekday::Sun => tr!("Sunday"),
    }
}

/// "December 2026".
pub fn month_year(month0: u32, year: i32) -> String {
    tr!("{month} {y}")
        .replace("{month}", &month(month0))
        .replace("{y}", &year.to_string())
}

/// "Dec 2026".
pub fn short_month_year(month0: u32, year: i32) -> String {
    tr!("{m} {y}")
        .replace("{m}", &short(month0))
        .replace("{y}", &year.to_string())
}

/// "5 Dec".
pub fn day(d: &impl Datelike) -> String {
    tr!("{d} {m}")
        .replace("{d}", &d.day().to_string())
        .replace("{m}", &short(d.month0()))
}

/// "5 Dec 2026".
pub fn date(d: &impl Datelike) -> String {
    tr!("{d} {m} {y}")
        .replace("{d}", &d.day().to_string())
        .replace("{m}", &short(d.month0()))
        .replace("{y}", &d.year().to_string())
}

/// "Sat 5 Dec 2026", or without the year.
pub fn day_named(d: &impl Datelike, with_year: bool) -> String {
    tr!("{weekday} {date}")
        .replace("{weekday}", &weekday(d.weekday()))
        .replace("{date}", &if with_year { date(d) } else { day(d) })
}

/// "5 Dec 2026", "28 Nov – 5 Dec 2026", "28 Dec 2025 – 5 Jan 2026".
pub fn span(from: &impl Datelike, to: &impl Datelike) -> String {
    let end = date(to);
    if (from.year(), from.ordinal()) == (to.year(), to.ordinal()) {
        end
    } else if from.year() != to.year() {
        format!("{} – {end}", date(from))
    } else if from.month() == to.month() && i18n::language() == "en" {
        format!("{}–{end}", from.day())
    } else if matches!(i18n::language(), "ja" | "ko" | "zh_CN") {
        // (the year comes first there)
        format!("{} – {}", date(from), day(to))
    } else {
        format!("{} – {end}", day(from))
    }
}

/// "3:05 PM", or "15:05" where that's how it's written.
pub fn time(t: &impl Timelike) -> String {
    if i18n::language() == "en" {
        let (pm, h) = t.hour12();
        return format!("{h}:{:02} {}", t.minute(), if pm { "PM" } else { "AM" });
    }
    format!("{}:{:02}", t.hour(), t.minute())
}

/// All capitals. (Turkish has two kinds of i.)
pub fn caps(s: &str) -> String {
    if i18n::language() == "tr" {
        s.replace('i', "İ").to_uppercase()
    } else {
        s.to_uppercase()
    }
}

/// What a day can be found by besides English, for the search: its names in this language.
pub fn for_search(d: &impl Datelike) -> String {
    if i18n::language() == "en" {
        return String::new();
    }
    format!(
        "{} {} {} {}",
        long_weekday(d.weekday()),
        month(d.month0()),
        short(d.month0()),
        date(d)
    )
}

/// Words to find photos (or videos) by, in this language.
pub fn kinds(video: bool) -> String {
    let all = if video {
        tr!("video videos (all the words someone may type to find videos)")
    } else {
        tr!("photo photos picture pictures (all the words someone may type to find photos)")
    };
    all.split(" (").next().unwrap_or_default().to_string()
}

/// "1 photo", "1,204 photos".
pub fn photos(n: usize) -> String {
    tr!("{} photo" | "{} photos" % n, grouped(n))
}

pub fn videos(n: usize) -> String {
    tr!("{} video" | "{} videos" % n, grouped(n))
}

/// "12 photos · 1 video": only those there are.
pub fn photos_and_videos(p: usize, v: usize) -> String {
    [(p > 0).then(|| photos(p)), (v > 0).then(|| videos(v))]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The same in capitals, over a day or a month.
pub fn counted(p: u64, v: u64) -> String {
    caps(&photos_and_videos(p as usize, v as usize))
}

/// 12345 -> "12,345", or with the mark this language has for it.
pub fn grouped(n: usize) -> String {
    let mark = match i18n::language() {
        "de" | "es" | "it" | "nl" | "pt_BR" | "tr" => '.',
        "cs" | "fr" | "pl" | "ru" | "sv" | "uk" => '\u{a0}',
        _ => ',',
    };
    let d = n.to_string();
    let mut out = String::new();
    for (i, c) in d.chars().enumerate() {
        if i > 0 && (d.len() - i).is_multiple_of(3) {
            out.push(mark);
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, NaiveTime};

    /// The places filled in later: "{} of {}" is the same as "{0} of {1}".
    fn spots(text: &str, counted: bool) -> Vec<String> {
        let mut next = 0..;
        let mut all: Vec<String> = text
            .split('{')
            .skip(1)
            .filter_map(|t| t.split_once('}'))
            .map(|(name, _)| match name {
                "" => next.next().map_or(String::new(), |n: i32| n.to_string()),
                name => name.to_string(),
            })
            // (a form for one number may leave the number out)
            .filter(|n| !counted || n != "n")
            .collect();
        all.sort();
        all
    }

    /// New or changed text is translated in the same change (tools/texts.py collects it).
    #[test]
    fn every_language_has_every_text() {
        let all = i18n::po::parse(include_str!("../po/drivedeck-photos.pot")).unwrap();
        assert!(all.len() > 500);
        let mut wrong = Vec::new();
        for (language, text) in TEXTS {
            let has: std::collections::HashMap<_, _> = i18n::po::parse(text)
                .unwrap()
                .into_iter()
                .map(|e| (e.id.clone(), e))
                .collect();
            for id in all.iter().filter(|e| !e.id.is_empty()) {
                let forms: Vec<String> = match has.get(&id.id) {
                    Some(e) if id.plural.is_some() => {
                        e.plural_translations.iter().map(|f| f.1.clone()).collect()
                    }
                    Some(e) => e.translation.iter().cloned().collect(),
                    None => Vec::new(),
                };
                let counted = id.plural.is_some();
                let want = match *language {
                    _ if !counted => 1,
                    "ja" | "ko" | "zh_CN" => 1,
                    "cs" | "pl" | "ru" | "uk" => 3,
                    _ => 2,
                };
                let same =
                    |t: &String| !t.is_empty() && spots(t, counted) == spots(&id.id, counted);
                if forms.len() != want || !forms.iter().all(same) {
                    wrong.push(format!("{language}: {}", id.id));
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// Every text in the code is in the list the translators get.
    #[test]
    fn the_list_has_every_text() {
        let all: std::collections::HashSet<String> =
            i18n::po::parse(include_str!("../po/drivedeck-photos.pot"))
                .unwrap()
                .into_iter()
                .map(|e| e.id)
                .collect();
        let mut missing = Vec::new();
        let mut look = vec![std::path::PathBuf::from("src"), "ui".into()];
        while let Some(at) = look.pop() {
            if at.is_dir() {
                look.extend(std::fs::read_dir(at).unwrap().map(|e| e.unwrap().path()));
                continue;
            }
            let ext = at.extension().and_then(|e| e.to_str()).unwrap_or("");
            let (call, code) = match ext {
                "rs" => ("tr!(", std::fs::read_to_string(&at).unwrap()),
                "slint" => ("@tr(", std::fs::read_to_string(&at).unwrap()),
                _ => continue,
            };
            let code = code.split("\n#[cfg(test)]\nmod tests {").next().unwrap();
            for t in code.split(call).skip(1) {
                let Some(t) = t.trim_start().strip_prefix('"') else {
                    continue;
                };
                let end = t
                    .char_indices()
                    .scan(false, |esc, (i, c)| {
                        let stop = c == '"' && !*esc;
                        *esc = c == '\\' && !*esc;
                        Some((i, stop))
                    })
                    .find(|(_, stop)| *stop)
                    .unwrap()
                    .0;
                let text = t[..end].replace("\\n", "\n").replace("\\\"", "\"");
                let text = text.replace("\\\\", "\\");
                if !all.contains(&text) {
                    missing.push(text);
                }
            }
        }
        assert!(missing.is_empty(), "run tools/texts.py: {missing:?}");
    }

    #[test]
    fn dates_in_english() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let (a, b) = (d(2026, 5, 9), d(2026, 12, 5));
        assert_eq!(month_year(11, 2026), "December 2026");
        assert_eq!(short_month_year(4, 2026), "May 2026");
        assert_eq!((day(&a), date(&b)), ("9 May".into(), "5 Dec 2026".into()));
        assert_eq!(day_named(&b, false), "Sat 5 Dec");
        assert_eq!(span(&a, &b), "9 May – 5 Dec 2026");
        assert_eq!(span(&d(2026, 12, 1), &b), "1–5 Dec 2026");
        assert_eq!(span(&d(2025, 12, 1), &b), "1 Dec 2025 – 5 Dec 2026");
        assert_eq!(span(&b, &b), "5 Dec 2026");
        let t = |h, m| time(&NaiveTime::from_hms_opt(h, m, 0).unwrap());
        assert_eq!((t(0, 5), t(15, 7)), ("12:05 AM".into(), "3:07 PM".into()));
        assert_eq!(
            (photos(1), videos(1204)),
            ("1 photo".into(), "1,204 videos".into())
        );
        assert_eq!(counted(2, 1), "2 PHOTOS · 1 VIDEO");
    }
}
