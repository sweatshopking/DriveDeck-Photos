// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What kind of photo it is: one of a few categories, suggested by what's in it (engine/content.rs)
//! or by its name. Only a suggestion: what you say counts.

use drivedeck_core::tr;
use std::sync::LazyLock;

use super::content::{LONG, alike};
use super::faces::one_long;

// (the number of each category is kept with your choices: never another one for the same number)
pub const DOCUMENTS: u8 = 8;
pub const SCREENSHOTS: u8 = 9;
/// In the order they're offered. 0 is none of them.
pub const ALL: [u8; 10] = [1, 2, 3, 4, 5, 6, 7, 10, 8, 9];

pub fn name(n: u8) -> String {
    match n {
        1 => tr!("People"),
        2 => tr!("Animals"),
        3 => tr!("Food"),
        4 => tr!("Plants"),
        5 => tr!("Landscapes"),
        6 => tr!("Buildings"),
        7 => tr!("Vehicles"),
        8 => tr!("Documents"),
        9 => tr!("Screenshots"),
        10 => tr!("Art"),
        _ => tr!("No category"),
    }
}

/// What each looks like, in the words the model knows best. category.bin has the row of each of them,
/// so the files for reading words aren't needed: made again by the test at the end when these change.
const LOOKS: &[(u8, &[&str])] = &[
    (
        1,
        &[
            "a photo of a person",
            "a portrait of a person",
            "a group of people",
            "a photo of a child",
            "a selfie",
        ],
    ),
    (
        2,
        &[
            "a photo of an animal",
            "a photo of a dog",
            "a photo of a cat",
            "a photo of a bird",
            "a horse, cow or sheep",
            "a wild animal",
        ],
    ),
    (
        3,
        &[
            "a photo of food",
            "a meal on a plate",
            "a cake or dessert",
            "fruit and vegetables",
            "a drink in a glass or cup",
        ],
    ),
    (
        4,
        &[
            "a close-up of a flower",
            "a photo of a plant",
            "a vase with flowers",
            "leaves of a plant",
        ],
    ),
    (
        5,
        &[
            "a landscape photo",
            "mountains",
            "a beach and the sea",
            "a sunset sky",
            "a forest",
            "a field under the sky",
        ],
    ),
    (
        6,
        &[
            "a photo of a building",
            "a city street",
            "the skyline of a city",
            "a church or tower",
            "a house from outside",
        ],
    ),
    (
        7,
        &[
            "a photo of a car",
            "a motorcycle",
            "a train",
            "an airplane",
            "a bus or truck",
            "a boat",
            "a bicycle",
        ],
    ),
    (
        8,
        &[
            "a document with text",
            "a photo of a receipt",
            "a letter on paper",
            "a page of a book",
            "a form",
            "handwritten notes",
        ],
    ),
    (
        9,
        &[
            "a screenshot of a phone",
            "a screenshot of a computer screen",
            "a screenshot of a website",
            "a screenshot of a chat",
        ],
    ),
    (
        10,
        &[
            "a painting",
            "a drawing",
            "a cartoon illustration",
            "a sculpture",
        ],
    ),
    (
        0,
        &[
            "a room in a house",
            "a kitchen",
            "a bathroom",
            "furniture",
            "an object on a table",
            "a blurry photo",
            "a sport event",
        ],
    ),
];

static ROWS: LazyLock<Vec<(u8, Vec<f32>)>> = LazyLock::new(|| {
    let of = LOOKS
        .iter()
        .flat_map(|(n, all)| std::iter::repeat_n(*n, all.len()));
    let rows = include_bytes!("category.bin").chunks_exact(LONG);
    let long = |r: &[u8]| one_long(r.iter().map(|b| f32::from(*b as i8)).collect());
    of.zip(rows.map(long)).collect()
});

/// What a photo is, by its row of numbers as it's kept. 0: nothing that's sure enough.
pub fn suggest(kept: &[u8]) -> u8 {
    let mut best = [0f32; ALL.len() + 1];
    for (n, row) in ROWS.iter() {
        let b = &mut best[usize::from(*n)];
        *b = b.max(alike(row, kept));
    }
    let most = |but: usize| {
        (0..best.len())
            .filter(|i| *i != but)
            .fold(0, |a, b| if best[b] > best[a] || a == but { b } else { a })
    };
    let first = most(usize::MAX);
    let sure = best[first] >= 0.06 && best[first] - best[most(first)] >= 0.004;
    if sure { first as u8 } else { 0 }
}

/// Screenshots are called so, in the language of the computer or phone that made them.
pub fn is_screenshot(path: &str) -> bool {
    const SAY: [&str; 17] = [
        "screenshot",
        "screen shot",
        "screen_shot",
        "screencapture",
        "bildschirmfoto",
        "capture d’écran",
        "capture d'écran",
        "captura de pantalla",
        "captura de tela",
        "schermafbeelding",
        "schermata",
        "skärmbild",
        "zrzut ekranu",
        "снимок экрана",
        "スクリーンショット",
        "截图",
        "截屏",
    ];
    let low = path.to_lowercase();
    let (folders, name) = low.rsplit_once('/').unwrap_or(("", &low));
    SAY.iter().any(|s| name.contains(s))
        || folders
            .split('/')
            .any(|f| f == "screenshots" || f == "bildschirmfotos")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::content;

    #[test]
    fn a_phrase_is_what_it_says() {
        let all: usize = LOOKS.iter().map(|l| l.1.len()).sum();
        assert_eq!(include_bytes!("category.bin").len(), all * LONG);
        // (as if a photo was just what the words say)
        for ((n, row), i) in ROWS.iter().zip(0..) {
            let said = suggest(&content::small(row));
            assert!(said == *n || said == 0, "{i}: {n} {said}");
        }
        let sure = ROWS
            .iter()
            .filter(|r| suggest(&content::small(&r.1)) == r.0);
        assert!(sure.count() > all * 9 / 10);
        assert_eq!(suggest(&[]), 0);
        for n in ALL {
            assert_ne!(name(n), name(0));
        }
    }

    #[test]
    fn screenshots_are_told_by_name() {
        for yes in [
            "Pictures/Screenshot_20260101.png",
            "Bildschirmfoto vom 2026.png",
            "DCIM/Screenshots/a.png",
            "Capture d’écran 1.png",
        ] {
            assert!(is_screenshot(yes), "{yes}");
        }
        for no in [
            "Screen door.jpg",
            "Trips/IMG_1.jpg",
            "My screenshots of 2020 trip/a.jpg",
        ] {
            assert!(!is_screenshot(no), "{no}");
        }
    }

    /// DDP_CONTENT: the folder with the model; DDP_PHOTOS: a folder of photos; DDP_OUT: where the
    /// numbers go.
    #[test]
    #[ignore = "needs 755 MB of files"]
    fn writes_what_it_sees() {
        let dir = |n: &str| std::path::PathBuf::from(std::env::var(n).unwrap());
        let (model, out) = (dir("DDP_CONTENT"), dir("DDP_OUT"));
        let raw = |v: &[f32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
        let reads = content::Reads::open(&model).unwrap();
        let (mut rows, mut list) = (Vec::new(), String::new());
        for (n, all) in LOOKS {
            for p in *all {
                rows.extend(content::small(&reads.read(p).unwrap()));
                list.push_str(&format!("{n}\t{p}\n"));
            }
        }
        std::fs::write(out.join("category.bin"), rows).unwrap();
        std::fs::write(out.join("phrases.txt"), list).unwrap();
        if std::env::var_os("DDP_PHOTOS").is_none() {
            return;
        }
        let mut files: Vec<_> = (std::fs::read_dir(dir("DDP_PHOTOS")).unwrap())
            .map(|f| f.unwrap().path())
            .collect();
        files.sort();
        let looks = content::Looks::open(&model).unwrap();
        let next = std::sync::atomic::AtomicUsize::new(0);
        let done = std::sync::Mutex::new(std::collections::BTreeMap::new());
        std::thread::scope(|s| {
            for _ in 0..5 {
                s.spawn(|| {
                    loop {
                        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(f) = files.get(i) else { break };
                        let Ok(img) = image::open(f) else { continue };
                        let Some(r) = looks.look(&img.to_rgb8()) else {
                            continue;
                        };
                        let name = f.file_name().unwrap().to_str().unwrap().to_string();
                        done.lock().unwrap().insert(name, raw(&r));
                    }
                });
            }
        });
        let done = done.into_inner().unwrap();
        std::fs::write(
            out.join("photos.txt"),
            done.keys().cloned().collect::<Vec<_>>().join("\n"),
        )
        .unwrap();
        std::fs::write(
            out.join("photos.bin"),
            done.into_values().flatten().collect::<Vec<u8>>(),
        )
        .unwrap();
    }
}
