// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What belongs together: an iPhone's Live Photo is a photo and a short video beside it; a burst is
//! many shots of one moment; and a camera can keep a photo both as RAW and as JPEG.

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
            // (where only the day is known, the time is made up: WhatsApp counts both from 0 each day)
            _ if p.only_day || v.only_day => (p.modified - v.modified).abs() <= 10,
            _ => (p.when - v.when).abs() <= 10,
        };
        if same && taken.insert(v.id) {
            out.insert(p.id, v.id);
        }
    }
    out
}

/// Shots that are shown as one. The first is the one to show, unless you say another.
#[derive(Debug, Clone, PartialEq)]
pub struct Stack {
    pub items: Vec<i64>,
    /// The same photo as RAW and as JPEG; else a burst.
    pub raw: bool,
}

/// The camera's RAW beside its JPEG: the RAW of each photo that has one.
pub fn raws(items: &[Item]) -> HashMap<i64, i64> {
    let photos = || items.iter().rev().filter(|i| !i.video);
    let mut done = std::collections::HashSet::new();
    let raw = |i: &Item| crate::engine::file_types::is_raw(std::path::Path::new(&i.path));
    let mut raws: HashMap<(&str, &str, String), &Item> = HashMap::new();
    for i in photos().filter(|i| raw(i)) {
        let (folder, stem) = name_of(&i.path);
        raws.insert((&i.account, folder, stem), i);
    }
    let mut with_raw: HashMap<i64, i64> = HashMap::new();
    if !raws.is_empty() {
        for i in photos().filter(|i| !raw(i)) {
            let (folder, stem) = name_of(&i.path);
            let r = raws.get(&(i.account.as_str(), folder, stem));
            // (one that doesn't say when it was taken: the name will do)
            let together = |r: &&&Item| !(r.dated && i.dated) || (r.when - i.when).abs() <= 2;
            if let Some(r) = r.filter(together)
                && done.insert(r.id)
            {
                with_raw.insert(i.id, r.id);
            }
        }
    }
    with_raw
}

/// `items`: newest first, without the Live Photos' videos.
pub fn stacks(items: &[Item]) -> Vec<Stack> {
    let mut out = Vec::new();
    let mut done = std::collections::HashSet::new();
    let photos = || items.iter().rev().filter(|i| !i.video);
    let with_raw = raws(items);
    done.extend(with_raw.values());
    let and_raw = |i: &Item| [Some(i.id), with_raw.get(&i.id).copied()];
    // bursts that say they are one
    let mut named: HashMap<(&str, &str, &str), Vec<&Item>> = HashMap::new();
    for i in photos().filter(|i| !done.contains(&i.id)) {
        if let Some(b) = &i.burst {
            let key = (i.account.as_str(), name_of(&i.path).0, b.as_str());
            named.entry(key).or_default().push(i);
        }
    }
    let mut bursts: Vec<Vec<&Item>> = named.into_values().collect();
    // and shots by one camera into one folder, no more than a second apart: three or more, so two
    // tries at the same thing stay two photos
    let mut run: Vec<&Item> = Vec::new();
    let alone = photos().filter(|i| !done.contains(&i.id) && i.burst.is_none());
    for i in alone.filter(|i| i.dated && i.model.is_some()) {
        let goes_on = run.last().is_some_and(|l| {
            i.when - l.when <= 1
                && i.model == l.model
                && i.account == l.account
                && name_of(&i.path).0 == name_of(&l.path).0
        });
        if !goes_on {
            let was = std::mem::take(&mut run);
            if was.len() > 2 {
                bursts.push(was);
            }
        }
        run.push(i);
    }
    if run.len() > 2 {
        bursts.push(run);
    }
    for b in bursts.into_iter().filter(|b| b.len() > 1) {
        done.extend(b.iter().map(|i| i.id));
        out.push(Stack {
            items: b.into_iter().flat_map(and_raw).flatten().collect(),
            raw: false,
        });
    }
    for i in photos().filter(|i| !done.contains(&i.id)) {
        if let Some(r) = with_raw.get(&i.id) {
            out.push(Stack {
                items: vec![i.id, *r],
                raw: true,
            });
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
        // two of WhatsApp with the same number: the time in "when" is made up
        let sent = |id: i64, path: &str, video: bool, modified: i64| Item {
            only_day: true,
            dated: true,
            seconds: video.then_some(3.0),
            video,
            modified,
            ..item(id, path, 43_203)
        };
        let photo = sent(1, "20230501-WA0003.jpg", false, 100);
        let film = |modified| sent(2, "20230501-WA0003.mp4", true, modified);
        assert!(live(&[photo.clone(), film(5000)]).is_empty());
        assert_eq!(live(&[photo, film(102)]).len(), 1, "as before");
    }

    #[test]
    fn bursts_and_raws_are_stacks() {
        let shot = |id: i64, path: &str, when: i64, burst: Option<&str>| Item {
            burst: burst.map(str::to_string),
            model: Some("Cam".into()),
            dated: true,
            ..item(id, path, when)
        };
        let mut all = vec![
            // says so
            shot(1, "a.jpg", 100, Some("b")),
            shot(2, "b.jpg", 103, Some("b")),
            // quick ones; and the last of them a while later
            shot(3, "c.jpg", 200, None),
            shot(4, "d.jpg", 200, None),
            shot(5, "e.jpg", 201, None),
            shot(6, "f.jpg", 209, None),
            // only two
            shot(7, "g.jpg", 300, None),
            shot(8, "h.jpg", 301, None),
            // RAW and JPEG
            shot(9, "i.JPG", 400, None),
            shot(10, "i.dng", 400, None),
            // a RAW by itself, and one from another day
            shot(11, "j.dng", 500, None),
            shot(12, "k.jpg", 600, None),
            shot(13, "k.dng", 90_000, None),
        ];
        // copied all at once, with no time of their own: no burst
        for id in 20..26 {
            all.push(Item {
                model: Some("Cam".into()),
                ..item(id, &format!("{id}.jpg"), 700)
            });
        }
        all.sort_by_key(|i| std::cmp::Reverse((i.when, i.id)));
        let mut s = stacks(&all);
        s.sort_by_key(|s| s.items[0]);
        let is: Vec<(Vec<i64>, bool)> = s.into_iter().map(|s| (s.items, s.raw)).collect();
        assert_eq!(
            is,
            [
                (vec![1, 2], false),
                (vec![3, 4, 5], false),
                (vec![9, 10], true)
            ]
        );
        // the shots of a burst, each with its RAW
        let all: Vec<Item> = (0..3)
            .rev()
            .flat_map(|n| {
                [
                    shot(n * 2 + 1, &format!("{n}.dng"), 100, None),
                    shot(n * 2, &format!("{n}.jpg"), 100, None),
                ]
            })
            .collect();
        assert_eq!(stacks(&all).len(), 1);
        assert_eq!(stacks(&all)[0].items, [0, 1, 2, 3, 4, 5]);
    }
}
