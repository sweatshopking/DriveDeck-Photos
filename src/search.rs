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
    words.iter().all(|w| has(text, w))
}

/// Whether a word is in it.
pub fn has(text: &str, word: &str) -> bool {
    // ("photos" and "videos" find the same as "photo" and "video")
    let w = match word {
        "photos" => "photo",
        "pictures" if !text.contains("pictures") => "picture",
        "videos" => "video",
        w => w,
    };
    text.contains(w)
}

/// Whether a photo has this word written in it. Short ones count where a word begins ("art" isn't in
/// "cart"); long ones anywhere, as the space before one is easily missed.
pub fn reads(written: &str, word: &str) -> bool {
    if word.chars().count() > 4 || word.starts_with(crate::receipt::unspaced) {
        return written.contains(word);
    }
    written.match_indices(word).any(|(at, _)| {
        let before = written[..at].chars().next_back();
        // (a number goes on: "12" isn't in "2012", but it is in "$12")
        !before.is_some_and(char::is_alphanumeric)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whats_written_is_found_where_words_begin() {
        let t = "caution\nwet floor $12\nallyear round\n本日休業";
        for w in ["caution", "wet", "flo", "12", "year r", "休業", "allyear"] {
            assert!(reads(t, w), "{w}");
        }
        for w in ["et", "2", "oor", "year", "aution x", "犬"] {
            assert!(!reads(t, w), "{w}");
        }
        assert!(reads("spaceislost", "island") == false && reads("spaceislost", "islost"));
    }

    #[test]
    fn finds_by_name_folder_date_camera_and_kind() {
        let when = DateTime::parse_from_rfc3339("2026-11-24T22:20:00+02:00").unwrap();
        let t = text(
            "Trips/North/Müller-04.jpg",
            "Work",
            "Google Pixel 9",
            "Medina\nWashington\nUnited States",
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
            "medina",
            "washington 2026",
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
