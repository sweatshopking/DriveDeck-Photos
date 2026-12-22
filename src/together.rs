// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What belongs together: an iPhone's Live Photo is a photo and a short video beside it.

use std::collections::HashMap;

use crate::library::Item;

/// A path as folder, and name without its ending, in small letters.
fn name_of(path: &str) -> (&str, String) {
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = name.rsplit_once('.').map_or(name, |n| n.0);
    (folder, stem.to_lowercase())
}

/// The videos that are the moving part of a photo: which photo (its number), and which video.
pub fn live(items: &[Item]) -> HashMap<i64, i64> {
    // (a Live Photo's is three seconds; by their names alone, a longer one is a video of its own)
    let short = |i: &&Item| i.video && i.seconds.is_some_and(|s| s <= 4.0);
    let mut by_name: HashMap<(&str, &str, String), &Item> = HashMap::new();
    let mut by_pair: HashMap<(&str, &str, &str), &Item> = HashMap::new();
    for v in items.iter().filter(|i| i.video) {
        let (folder, stem) = name_of(&v.path);
        if let Some(p) = &v.pair {
            by_pair.insert((&v.account, folder, p), v);
        }
        if short(&v) {
            by_name.insert((&v.account, folder, stem), v);
        }
    }
    let mut out = HashMap::new();
    if by_name.is_empty() && by_pair.is_empty() {
        return out;
    }
    let mut taken = std::collections::HashSet::new();
    let photos = || items.iter().filter(|i| !i.video && !i.moves);
    // (the ones that say so themselves first)
    for p in photos() {
        let (folder, _) = name_of(&p.path);
        if let Some(pair) = &p.pair
            && let Some(v) = by_pair.get(&(p.account.as_str(), folder, pair.as_str()))
            && taken.insert(v.id)
        {
            out.insert(p.id, v.id);
        }
    }
    for p in photos() {
        if out.contains_key(&p.id) {
            continue;
        }
        let (folder, stem) = name_of(&p.path);
        let Some(v) = by_name.get(&(p.account.as_str(), folder, stem)) else {
            continue;
        };
        // (a camera that counts its photos and videos apart can have both of the same name)
        let same = match (&p.pair, &v.pair) {
            (Some(a), Some(b)) => a == b,
            _ => (p.when - v.when).abs() <= 10,
        };
        if same && taken.insert(v.id) {
            out.insert(p.id, v.id);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: i64, path: &str, when: i64) -> Item {
        let video = path.ends_with(".MOV") || path.ends_with(".mp4");
        Item {
            id,
            account: "a".into(),
            path: path.into(),
            video,
            when,
            seconds: video.then_some(2.9),
            ..Item::default()
        }
    }

    #[test]
    fn a_live_photo_has_its_video() {
        let mut all = vec![
            item(1, "x/IMG_1.HEIC", 100),
            item(2, "x/IMG_1.MOV", 102),
            // the same name in another folder, or taken at another time: two things
            item(3, "y/IMG_1.MOV", 102),
            item(4, "x/IMG_2.JPG", 100),
            item(5, "x/IMG_2.MOV", 900),
            // renamed, but both say the same
            item(6, "x/Beach.HEIC", 100),
            item(7, "x/IMG_3.MOV", 5000),
            // a long one
            item(8, "x/IMG_4.JPG", 100),
            item(9, "x/IMG_4.mp4", 100),
        ];
        all[5].pair = Some("p".into());
        all[6].pair = Some("p".into());
        all[8].seconds = Some(20.0);
        assert_eq!(live(&all), HashMap::from([(1, 2), (6, 7)]));
        // two photos of one video (one was made from the other): it's the first one's
        all.push(item(10, "x/IMG_1.JPG", 100));
        assert_eq!(live(&all).len(), 2);
        // they say they're of different ones
        all[0].pair = Some("q".into());
        all[1].pair = Some("r".into());
        all.pop();
        assert_eq!(live(&all), HashMap::from([(6, 7)]));
    }
}
