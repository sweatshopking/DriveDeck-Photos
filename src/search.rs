// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Search, all on this computer: names, folders, the account, places, dates in words, the camera, and
//! what kind of picture it is. Every word typed has to be found, in any order.

use chrono::{DateTime, TimeZone};

/// Everything one item can be found by, in small letters and without accents. `camera` is its maker, model and lens,
/// `places` the names of where it was taken.
pub fn text<Tz: TimeZone>(
    path: &str,
    account: &str,
    camera: &str,
    places: &str,
    when: &DateTime<Tz>,
    video: bool,
    hdr: bool,
) -> String
where
    Tz::Offset: std::fmt::Display,
{
    crate::places::plain(&format!(
        "{path}\n{account}\n{camera}\n{places}\n{}\n{}{}\n{}\n{}",
        when.format("%A %-d %B %Y %Y-%m-%d"),
        if video { "video" } else { "photo picture" },
        if hdr { " hdr" } else { "" },
        // (and in the language it's shown in)
        crate::words::for_search(&when.clone()),
        crate::words::kinds(video)
    ))
}

/// The words of what was typed.
pub fn words(query: &str) -> Vec<String> {
    // ("malaga" finds Málaga; "2026-12-15" stays together)
    query
        .split_whitespace()
        .map(|w| crate::places::plain(w).trim().to_string())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Whether every word is in the item's text.
pub fn matches(text: &str, words: &[String]) -> bool {
    words.iter().all(|w| {
        // ("photos" and "videos" find the same as "photo" and "video")
        let w = match w.as_str() {
            "photos" => "photo",
            "pictures" if !text.contains("pictures") => "picture",
            "videos" => "video",
            w => w,
        };
        text.contains(w)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_by_name_folder_date_camera_and_kind() {
        let when = DateTime::parse_from_rfc3339("2026-11-24T22:20:00+13:00").unwrap();
        let t = text(
            "Trips/North/Müller-04.jpg",
            "Work",
            "Google Pixel 9",
            "Trinity Beach\nQueensland\nAustralia",
            &when,
            false,
            true,
        );
        let found = |q: &str| matches(&t, &words(q));
        assert!(found("muller") && found("MÜLLER"), "accents don't matter");
        assert!(found("2026-11-24") && found("2026-11") && !found("2026-24"));
        for q in [
            "north",
            "MÜLLER",
            "work",
            "november 2026",
            "2026 nov",
            "tuesday",
            "2026-11",
            "pixel",
            "trinity beach",
            "australia 2026",
            "hdr photos",
            "  trips   pixel ",
            "",
        ] {
            assert!(found(q), "{q}");
        }
        for q in ["south", "october", "video", "north december", "canon"] {
            assert!(!found(q), "{q}");
        }
        let clip = text("a.mp4", "", "", "", &when, true, false);
        assert!(matches(&clip, &words("videos")) && !matches(&clip, &words("photos")));
    }
}
