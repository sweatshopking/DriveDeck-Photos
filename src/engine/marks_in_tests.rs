// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use crate::engine::iptc::tests as older;

fn picture(ext: &str) -> Vec<u8> {
    let img = image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([x as u8 * 4, y as u8 * 5, 9]));
    let mut out = std::io::Cursor::new(Vec::new());
    let kind = image::ImageFormat::from_extension(ext).unwrap();
    img.write_to(&mut out, kind).unwrap();
    out.into_inner()
}

/// A JPEG with these parts first.
fn jpeg(extra: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let plain = picture("jpg");
    let mut out = plain[..2].to_vec();
    for (kind, inside) in extra {
        out.extend([0xff, *kind]);
        out.extend((inside.len() as u16 + 2).to_be_bytes());
        out.extend(inside);
    }
    out.extend(&plain[2..]);
    out
}

/// A PNG with this XMP.
fn png(head: &[u8], xmp: &str) -> Vec<u8> {
    let plain = picture("png");
    let chunk = [b"iTXt", XMP_PNG, head, xmp.as_bytes()].concat();
    let long = (chunk.len() as u32 - 4).to_be_bytes();
    let sum = place_in::check(&chunk).to_be_bytes();
    [&plain[..33], &long, &chunk, &sum, &plain[33..]].concat()
}

fn xmp(text: &str) -> (u8, Vec<u8>) {
    (0xe1, [XMP, text.as_bytes()].concat())
}

fn say(stars: Option<u8>, tags: &[(&str, bool)]) -> Say {
    let tags = tags.iter().map(|t| (t.0.to_string(), t.1)).collect();
    Say { stars, tags }
}

/// What any part of Photos reads in it.
fn read(b: &[u8]) -> (u8, Vec<String>) {
    let d = tempfile::tempdir().unwrap();
    let png = b.starts_with(PNG);
    let p = d.path().join(if png { "p.png" } else { "p.jpg" });
    std::fs::write(&p, b).unwrap();
    let m = metadata::from_path(&p).unwrap();
    assert_eq!((m.stars, m.tags.clone()), metadata::marks(b));
    (m.stars.unwrap_or(0), m.tags)
}

fn pixels(b: &[u8]) -> image::RgbImage {
    image::load_from_memory(b).unwrap().into_rgb8()
}

fn has(b: &[u8], what: &str) -> bool {
    b.windows(what.len()).any(|w| w == what.as_bytes())
}

/// (A Description with these things in it.)
fn notes(names: &str, says: &str, inside: &str) -> String {
    format!(
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Other app 1.2"> <rdf:RDF xmlns:rdf="{RDF}"> <rdf:Description rdf:about="uuid:7" {names} {says}>{inside}</rdf:Description> </rdf:RDF> </x:xmpmeta>      <?xpacket end="w"?>"#
    )
}

#[test]
fn put_in_changed_and_taken_out_with_the_picture_untouched() {
    for ext in ["jpg", "png"] {
        let plain = picture(ext);
        let shown = pixels(&plain);
        let mut now = plain.clone();
        let mut step = |s: Say, stars: u8, tags: &[&str]| {
            now = with_marks(&now, &s).unwrap();
            assert_eq!(
                read(&now),
                (stars, tags.iter().map(|t| t.to_string()).collect())
            );
            assert_eq!(pixels(&now), shown, "{ext}");
            now.len()
        };
        step(say(Some(4), &[]), 4, &[]);
        step(say(None, &[("Beach", true)]), 4, &["Beach"]);
        let odd = "Zoë & <Åse> \"d'Or\" 海 🐎";
        step(say(Some(2), &[(odd, true)]), 2, &["Beach", odd]);
        step(say(None, &[("beach", true)]), 2, &["Beach", odd]);
        step(say(None, &[("BEACH", false), (odd, false)]), 2, &[]);
        let once = step(say(Some(0), &[]), 0, &[]);
        // (however often: it doesn't grow)
        for _ in 0..5 {
            step(say(Some(5), &[("Sea", true)]), 5, &["Sea"]);
            assert_eq!(step(say(Some(0), &[("Sea", false)]), 0, &[]), once);
        }
    }
}

#[test]
fn what_it_says_already_changes_nothing() {
    for ext in ["jpg", "png"] {
        let plain = picture(ext);
        for s in [
            say(Some(0), &[]),
            say(None, &[]),
            say(None, &[("x", false)]),
        ] {
            assert_eq!(with_marks(&plain, &s).unwrap(), plain);
        }
        let now = with_marks(&plain, &say(Some(3), &[("Sea", true)])).unwrap();
        assert_eq!(
            with_marks(&now, &say(Some(3), &[("sea", true)])).unwrap(),
            now
        );
    }
}

#[test]
fn other_apps_notes_stay_as_they_are_written() {
    let names = concat!(
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" "#,
        r#"xmlns:MicrosoftPhoto="http://ns.microsoft.com/photo/1.0/" xmlns:digiKam="http://www.digikam.org/ns/1.0/" "#,
        r#"xmlns:lr="http://ns.adobe.com/lightroom/1.0/" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/""#
    );
    let says = r#"xmp:Rating='2' MicrosoftPhoto:Rating="25" xmp:CreatorTool="A &amp; B" crs:Exposure="+0.5""#;
    let inside = concat!(
        r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Rating of a beach</rdf:li></rdf:Alt></dc:title>"#,
        "\n  <dc:subject>\n <rdf:Bag>\n <rdf:li>Trips</rdf:li>\n <rdf:li>Norway</rdf:li> </rdf:Bag>\n </dc:subject>",
        r#"<digiKam:TagsList><rdf:Seq><rdf:li>Trips/Norway</rdf:li><rdf:li>Trips</rdf:li></rdf:Seq></digiKam:TagsList>"#,
        r#"<lr:hierarchicalSubject><rdf:Bag><rdf:li>Trips|Norway</rdf:li></rdf:Bag></lr:hierarchicalSubject>"#,
    );
    let text = notes(names, says, inside);
    for file in [jpeg(&[xmp(&text)]), png(&[0; 4], &text)] {
        assert_eq!(read(&file).0, 2);
        let new = with_marks(&file, &say(Some(5), &[("Norway", false), ("Sea", true)])).unwrap();
        assert_eq!(read(&new), (5, vec!["Trips".into(), "Sea".into()]));
        for stays in [
            r#"xmp:CreatorTool="A &amp; B" crs:Exposure="+0.5""#,
            r#"<rdf:li xml:lang="x-default">Rating of a beach</rdf:li>"#,
            "x:xmptk=\"Other app 1.2\"",
            r#"rdf:about="uuid:7""#,
        ] {
            assert!(has(&new, stays), "{stays}");
        }
        // (the same in all the places it was)
        assert!(has(&new, "xmp:Rating='5' MicrosoftPhoto:Rating=\"99\""));
        assert!(has(
            &new,
            "<rdf:Seq><rdf:li>Trips</rdf:li><rdf:li>Sea</rdf:li></rdf:Seq>"
        ));
        assert!(!has(&new, "Norway"));
        // (and back: byte for byte but for where the list had spaces)
        let back = with_marks(&new, &say(Some(2), &[("Sea", false)])).unwrap();
        assert_eq!(read(&back), (2, vec!["Trips".into()]));
    }
    // (stars as an element)
    let text = notes(names, "", "<xmp:Rating>3</xmp:Rating>");
    let new = with_marks(&jpeg(&[xmp(&text)]), &say(Some(1), &[])).unwrap();
    assert!(read(&new).0 == 1 && has(&new, "<xmp:Rating>1</xmp:Rating>"));
    // (an empty list, and tags under another name for the same thing)
    let text = notes(names, "", "<dc:subject><rdf:Bag/></dc:subject>");
    let new = with_marks(&jpeg(&[xmp(&text)]), &say(None, &[("Sea", true)])).unwrap();
    assert_eq!(read(&new).1, ["Sea"]);
}

#[test]
fn what_isnt_understood_is_left_alone() {
    let fails = |file: &[u8]| {
        for s in [say(Some(4), &[]), say(None, &[("Sea", true)])] {
            assert!(with_marks(file, &s).is_err());
        }
    };
    let good = notes(r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/""#, "", "");
    fails(b"");
    fails(b"not a picture");
    fails(&[0xff, 0xd8, 0xff, 0xe1, 0xff]);
    // not all of it is here yet
    for ext in ["jpg", "png"] {
        let all = picture(ext);
        fails(&all[..all.len() - 20]);
        fails(&all[..all.len() - 12]);
    }
    // packed notes
    fails(&png(&[1, 0, 0, 0], &good));
    // broken ones, or none of this kind
    fails(&jpeg(&[xmp(&good.replace("</rdf:RDF>", ""))]));
    fails(&jpeg(&[xmp("<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"/>")]));
    fails(&jpeg(&[(0xe1, [XMP, &[0xff, 0xfe, 0x41, 0]].concat())]));
    // twice, or more of them elsewhere that say something about it
    fails(&jpeg(&[xmp(&good), xmp(&good)]));
    let more = [XMP_MORE, b"0123 <x xmp:Rating=\"3\"/>"].concat();
    fails(&jpeg(&[xmp(&good), (0xe1, more)]));
    // (elsewhere, and about something else: fine)
    let more = [XMP_MORE, b"0123 <GDepth:Data>AAAA"].concat();
    let new = with_marks(&jpeg(&[xmp(&good), (0xe1, more)]), &say(Some(4), &[])).unwrap();
    assert!(read(&new).0 == 4 && has(&new, "GDepth:Data"));
    // no room left in that part of the file
    let full = notes(
        r#"xmlns:a="a:b""#,
        &format!("a:b=\"{}\"", "x".repeat(65_100)),
        "",
    );
    fails(&jpeg(&[xmp(&full)]));
}

/// The camera's notes, in both byte orders, with these in the main list.
fn camera(big: bool, all: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let s = |v: u16| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let l = |v: u32| {
        if big {
            v.to_be_bytes()
        } else {
            v.to_le_bytes()
        }
    };
    let mut out = [if big { *b"MM\0\x2a" } else { *b"II\x2a\0" }, l(8)].concat();
    out.extend(s(all.len() as u16));
    let mut behind: Vec<u8> = Vec::new();
    let from = 8 + 2 + all.len() * 12 + 4;
    for (tag, kind, v) in all {
        let one = if *kind == 3 {
            2
        } else if *kind == 4 {
            4
        } else {
            1
        };
        out.extend([s(*tag), s(*kind)].concat());
        out.extend(l((v.len() / one) as u32));
        if v.len() <= 4 {
            out.extend(v);
            out.extend(vec![0; 4 - v.len()]);
        } else {
            out.extend(l((from + behind.len()) as u32));
            behind.extend(v);
        }
    }
    out.extend([0; 4]);
    out.extend(behind);
    out
}

#[test]
fn windows_own_notes_say_the_same() {
    for big in [true, false] {
        let s = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
            .to_vec()
        };
        let wide = |t: &str| {
            t.encode_utf16()
                .chain([0])
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let notes = camera(
            big,
            &[
                (0x010f, 2, b"TestCam\0".to_vec()),
                (STARS, 3, s(3)),
                (PERCENT, 3, s(50)),
                (KEYWORDS, 1, wide("Beach;Harbour")),
            ],
        );
        let file = jpeg(&[(0xe1, [EXIF, &notes].concat())]);
        assert_eq!(read(&file), (3, vec![]), "Windows' tags aren't read");
        let new = with_marks(&file, &say(Some(5), &[("Sea", true)])).unwrap();
        assert_eq!(read(&new), (5, vec!["Sea".into()]));
        // (tags there that Photos doesn't show stay; there's no room for one more)
        assert!(has(&new, "TestCam\0") && has(&new, "B\0e\0a\0c\0h\0;\0H\0a\0r\0"));
        let new = with_marks(&new, &say(None, &[("Beach", true)])).unwrap();
        let new = with_marks(&new, &say(None, &[("beach", false)])).unwrap();
        assert!(!has(&new, "B\0e\0a\0c\0h\0") && has(&new, "H\0a\0r\0b\0o\0u\0r\0\0\0"));
        let new = with_marks(&new, &say(None, &[("Sun", true)])).unwrap();
        assert!(has(&new, "r\0;\0S\0u\0n\0\0\0"));
        // (none: not what it was before)
        let none = with_marks(&new, &say(Some(0), &[])).unwrap();
        assert_eq!(read(&none).0, 0);
        // (a length of its own for the number: it's left alone)
        let odd = camera(big, &[(STARS, 1, vec![3])]);
        let file = jpeg(&[(0xe1, [EXIF, &odd].concat())]);
        assert!(with_marks(&file, &say(Some(4), &[])).is_err());
        assert!(with_marks(&file, &say(None, &[("Sea", true)])).is_ok());
    }
}

#[test]
fn what_photos_doesnt_show_of_other_apps_tags_stays() {
    let long = "A very long keyword that somebody wrote once, longer than the older way allows";
    let keys = [
        older::note(2, 25, b"Sea"),
        older::note(2, 25, b"Only here"),
        older::note(2, 25, &long.as_bytes()[..64]),
        older::note(2, 25, b"Tom's"),
    ]
    .concat();
    let names = r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:digiKam="http://www.digikam.org/ns/1.0/""#;
    let inside = format!(
        "<dc:subject><rdf:Bag><rdf:li>Sea</rdf:li><rdf:li>DC</rdf:li><rdf:li>AC/DC</rdf:li><rdf:li>{long}</rdf:li><rdf:li>Tom&#39;s</rdf:li></rdf:Bag></dc:subject>\
         <digiKam:TagsList><rdf:Seq><rdf:li>Music/DC</rdf:li><rdf:li>AC/DC</rdf:li><rdf:li>Places/Sea</rdf:li></rdf:Seq></digiKam:TagsList>"
    );
    let file = jpeg(&[xmp(&notes(names, "", &inside)), (0xed, older::part(&keys))]);
    let old = |b: &[u8]| {
        let p = find(b, Kind::Older).unwrap().unwrap();
        read(&jpeg(&[(0xed, b[p.inside].to_vec())])).1
    };
    // one more, and one less: the others stay in every place
    let new = with_marks(&file, &say(None, &[("Sky", true), ("Sea", false)])).unwrap();
    assert_eq!(old(&new), ["Only here", &long[..64], "Tom's", "Sky"]);
    assert!(has(&new, "Tom&#39;s") && !has(&new, "Places/Sea"));
    // "DC" isn't "AC/DC", and one with that letter in it isn't put where it would be two
    let new = with_marks(&new, &say(None, &[("DC", false), ("Rock/Pop", true)])).unwrap();
    assert!(has(
        &new,
        "<rdf:Seq><rdf:li>AC/DC</rdf:li><rdf:li>Sky</rdf:li></rdf:Seq>"
    ));
    assert!(read(&new).1.contains(&"Rock/Pop".to_string()));
    let new = with_marks(&new, &say(None, &[("AC/DC", false), (long, false)])).unwrap();
    assert!(!has(&new, "AC/DC") && old(&new) == ["Only here", "Tom's", "Sky", "Rock/Pop"]);
}

#[test]
fn older_keywords_go_along_and_never_come_back() {
    let note = older::note;
    let list = |more: &[u8]| {
        [
            note(2, 5, b"A title"),
            note(2, 25, b"Beach"),
            note(2, 25, b"Caf\xe9"),
            note(2, 80, b"Somebody"),
            more.to_vec(),
        ]
        .concat()
    };
    let file = jpeg(&[
        (0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0".to_vec()),
        (0xed, older::part(&list(b""))),
    ]);
    assert_eq!(read(&file).1, ["Beach", "Café"]);
    // stars alone don't touch them
    let new = with_marks(&file, &say(Some(4), &[])).unwrap();
    assert!(
        read(&new) == (4, vec!["Beach".into(), "Café".into()])
            && has(&new, "Caf\u{e9}".replace('é', "").as_str())
    );
    // one more: they're all where the new one goes, too
    let new = with_marks(&file, &say(None, &[("Sea", true), ("Åse", true)])).unwrap();
    assert_eq!(read(&new).1, ["Beach", "Café", "Sea", "Åse"]);
    let kept = |b: &[u8]| {
        let p = find(b, Kind::Older).unwrap().unwrap();
        let only = jpeg(&[(0xed, b[p.inside].to_vec())]);
        read(&only).1
    };
    // (what can't be written with its letters isn't in the older ones)
    assert_eq!(kept(&new), ["Beach", "Café", "Sea"]);
    for stays in ["A title", "Somebody"] {
        assert!(has(&new, stays));
    }
    // and all taken away: gone from both
    let gone = ["beach", "café", "sea", "åse"].map(|t| (t, false));
    let none = with_marks(&new, &say(None, &gone)).unwrap();
    assert!(read(&none).1.is_empty() && kept(&none).is_empty() && has(&none, "A title"));
    // (from a photo that only had the older ones)
    let none = with_marks(&file, &say(None, &gone)).unwrap();
    assert!(read(&none).1.is_empty() && has(&none, "Somebody"));
    // in two pieces, or with a note that's too long to take apart: left alone
    let whole = older::part(&list(b""));
    let (a, b) = whole.split_at(40);
    let b = [iptc::NAME, b].concat();
    let two = jpeg(&[(0xed, a.to_vec()), (0xed, b)]);
    assert!(with_marks(&two, &say(None, &[("beach", false)])).is_err());
    let long = [&[0x1c, 2, 120, 0x80, 2, 0, 3][..], b"abc"].concat();
    let long = jpeg(&[(0xed, older::part(&list(&long)))]);
    assert!(with_marks(&long, &say(None, &[("beach", false)])).is_err());
}

/// Ultra HDR: a second picture behind the first, which an index finds. `first`: the index is before
/// the notes.
fn two_pictures(first: bool, extra: &[(u8, Vec<u8>)]) -> (Vec<u8>, Vec<u8>) {
    let layer = jpeg(&[xmp("<hdrgm:Version=\"1.0\"/> hdr-gain-map")]);
    let long = MPF.len() + 8 + 2 + 3 * 12 + 4 + 2 * 16;
    let make = |index: Vec<u8>| {
        let mut all = vec![(0xe2, index)];
        if first {
            all.extend(extra.to_vec());
        } else {
            all.splice(0..0, extra.to_vec());
        }
        jpeg(&all)
    };
    let main = make(vec![0; long]);
    let at = main
        .windows(long)
        .position(|w| w.iter().all(|b| *b == 0))
        .unwrap()
        + MPF.len();
    let mut i = [MPF, b"MM\0\x2a\0\0\0\x08\0\x03"].concat();
    for (tag, kind, count, v) in [
        (0xb000u16, 7u16, 4u32, *b"0100"),
        (0xb001, 4, 1, 2u32.to_be_bytes()),
        (0xb002, 7, 32, 50u32.to_be_bytes()),
    ] {
        i.extend(
            [
                &tag.to_be_bytes()[..],
                &kind.to_be_bytes(),
                &count.to_be_bytes(),
                &v,
            ]
            .concat(),
        );
    }
    i.extend([0; 4]);
    for (size, at) in [(main.len(), 0), (layer.len(), main.len() - at)] {
        i.extend(
            [0x30000u32, size as u32, at as u32, 0]
                .iter()
                .flat_map(|v| v.to_be_bytes()),
        );
    }
    (make(i), layer)
}

#[test]
fn the_hdr_layer_and_a_video_behind_it_are_still_found() {
    let text = notes(
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:GCamera="http://ns.google.com/photos/1.0/camera/""#,
        r#"xmp:Rating="1" GCamera:MicroVideo="1" GCamera:MicroVideoOffset="2000""#,
        "",
    );
    for first in [true, false] {
        for had in [vec![], vec![xmp(&text)]] {
            let (mut file, layer) = two_pictures(first, &had);
            file.extend(&layer);
            let video = [&b"\0\0\0\x18ftypmp42"[..], &[7; 1988]].concat();
            file.extend(&video);
            let gain = |b: &[u8]| crate::engine::save::gain_map(b).map(<[u8]>::to_vec);
            assert_eq!(gain(&file).as_ref(), Some(&layer));
            let mut now = file.clone();
            // (longer, and shorter again)
            for s in [
                say(Some(5), &[("A long name for a tag", true)]),
                say(None, &[("A long name for a tag", false)]),
                say(Some(0), &[]),
            ] {
                now = with_marks(&now, &s).unwrap();
                assert_eq!(gain(&now).as_ref(), Some(&layer), "{first}");
                assert!(now.ends_with(&video));
                assert_eq!(motion::said(&now).long, motion::said(&file).long);
            }
        }
    }
}

#[test]
fn any_other_change_is_noticed() {
    let text = notes(
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/""#,
        r#"xmp:Rating="1" xmp:Label="Red""#,
        "",
    );
    let camera = camera(
        true,
        &[(0x010f, 2, b"TestCam\0".to_vec()), (STARS, 3, vec![0, 1])],
    );
    let keys = older::part(&[older::note(2, 5, b"Title"), older::note(2, 25, b"Sea")].concat());
    let files = [
        jpeg(&[
            (0xe1, [EXIF, &camera].concat()),
            xmp(&text),
            (0xed, keys),
            (0xe2, b"ICC_PROFILE\0".to_vec()),
        ]),
        png(&[0; 4], &text),
    ];
    for file in files {
        let want = How {
            new: Marks {
                stars: 4,
                tags: metadata::marks(&file).1,
            },
            stars: true,
            gone: vec![],
            more: vec![],
        };
        let good = with_marks(&file, &say(Some(4), &[])).unwrap();
        assert!(only_that_changed(&file, &good, &want).is_some());
        // (whichever byte it is)
        let missed: Vec<usize> = (0..good.len())
            .filter(|n| {
                let mut bad = good.clone();
                bad[*n] ^= 0x10;
                only_that_changed(&file, &bad, &want).is_some()
            })
            .collect();
        // (what's between the notes' own tags, or says how they're packed, isn't compared)
        let all = parts(&good).unwrap().0;
        let notes = all
            .iter()
            .find(|p| p.kind == Kind::Xmp)
            .unwrap()
            .all
            .clone();
        let old = all
            .iter()
            .find(|p| p.kind == Kind::Older)
            .map_or(0..0, |p| p.all.clone());
        assert!(
            missed.iter().all(|n| notes.contains(n) || old.contains(n)),
            "{missed:?}"
        );
        for short in 1..40 {
            assert!(only_that_changed(&file, &good[..good.len() - short], &want).is_none());
        }
    }
}

#[test]
fn damaged_files_are_no_trouble() {
    let text = notes(
        r#"xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/""#,
        r#"xmp:Rating="1""#,
        "<dc:subject><rdf:Bag><rdf:li>Sea</rdf:li></rdf:Bag></dc:subject>",
    );
    let camera = camera(
        false,
        &[
            (STARS, 3, vec![1, 0]),
            (KEYWORDS, 1, b"S\0e\0a\0\0\0".to_vec()),
        ],
    );
    let keys = older::part(&older::note(2, 25, b"Sea"));
    let whole = jpeg(&[(0xe1, [EXIF, &camera].concat()), xmp(&text), (0xed, keys)]);
    let (two, layer) = two_pictures(true, &[xmp(&text)]);
    for whole in [whole, [two, layer].concat(), png(&[0; 4], &text)] {
        let until = parts(&whole).unwrap().1.min(whole.len() - 1).min(1400);
        for n in 0..until {
            let s = say(Some((n % 6) as u8), &[("sea", n % 2 == 0), ("More", true)]);
            let _ = with_marks(&whole[..n], &s);
            for v in [0, 0x1c, 0x7f, 0x80, 0xff, b'<', b'"'] {
                let mut b = whole.clone();
                b[n] = v;
                if let Ok(new) = with_marks(&b, &s) {
                    // (whatever came out has the same picture)
                    let end = |f: &[u8]| parts(f).map(|p| f[p.1..].to_vec());
                    assert_eq!(end(&b), end(&new));
                }
            }
        }
    }
}
