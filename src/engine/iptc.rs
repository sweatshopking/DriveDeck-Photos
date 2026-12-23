// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The older way to write words in a photo (IPTC-IIM, from 1991): older programs, scanners, and
//! picture agencies sort photos with it. Newer ones write XMP, which `motion` reads. In a JPEG it's
//! in Photoshop's own part, in a TIFF or RAW it's a note by itself.

use exif::{Context, Exif, In, Tag, Value};

/// In a TIFF: the words themselves, or all of Photoshop's part.
const ITS_OWN: Tag = Tag(Context::Tiff, 33723);
const PHOTOSHOP: Tag = Tag(Context::Tiff, 34377);

/// The words a photo is sorted under, each once. `file`: all of it, or its first part.
pub fn tags(file: &[u8], notes: Option<&Exif>) -> Vec<String> {
    let of = |tag| notes.and_then(|e| bytes(e, tag)).unwrap_or_default();
    let photoshop = |b: &[u8]| listed(resource(b, 0x0404).unwrap_or_default());
    let mut found = photoshop(&in_jpeg(file));
    if found.is_empty() {
        found = listed(&of(ITS_OWN));
    }
    if found.is_empty() {
        found = photoshop(&of(PHOTOSHOP));
    }
    found
}

/// Photoshop's part of a JPEG, put together again when it's in more than one piece.
fn in_jpeg(file: &[u8]) -> Vec<u8> {
    const NAME: &[u8] = b"Photoshop 3.0\0";
    let (mut out, mut at) = (Vec::new(), 2);
    if !file.starts_with(&[0xff, 0xd8]) {
        return out;
    }
    while let Some(&[0xff, kind, a, b]) = file.get(at..at + 4) {
        // (the picture itself starts here)
        if kind == 0xda || kind == 0xd9 {
            break;
        }
        // (filled up with 0xff)
        if kind == 0xff {
            at += 1;
            continue;
        }
        let long = usize::from(u16::from_be_bytes([a, b]));
        if long < 2 {
            break;
        }
        // (cut off where what was read ends: as much of it as there is)
        let end = (at + 2 + long).min(file.len());
        if kind == 0xed
            && let Some(more) = file[at + 4..end].strip_prefix(NAME)
        {
            out.extend(more);
        }
        at += 2 + long;
    }
    out
}

/// One of the things in Photoshop's part, by its number.
fn resource(mut all: &[u8], wanted: u16) -> Option<&[u8]> {
    loop {
        let rest = all.strip_prefix(b"8BIM")?;
        let id = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?);
        // (a name, with its length before it; both fill an even number of bytes)
        let name = (usize::from(*rest.get(2)?) + 2) & !1;
        let rest = rest.get(2 + name..)?;
        let long = u32::from_be_bytes(rest.get(..4)?.try_into().ok()?) as usize;
        let rest = &rest[4..];
        if id == wanted {
            return Some(&rest[..long.min(rest.len())]);
        }
        all = rest.get(long.checked_add(long & 1)?..)?;
    }
}

/// The keywords (2:25) in a list of notes.
fn listed(mut all: &[u8]) -> Vec<String> {
    let (mut utf8, mut found) = (false, Vec::new());
    while let Some(&[0x1c, record, set, a, b]) = all.get(..5) {
        let (mut long, mut from) = (usize::from(u16::from_be_bytes([a, b])), 5);
        // (a very long one: how long is in as many bytes after this)
        if long & 0x8000 != 0 {
            let n = long & 0x7fff;
            let Some(size) = all.get(5..5 + n).filter(|_| (1..=4).contains(&n)) else {
                break;
            };
            long = size.iter().fold(0, |l, b| l << 8 | usize::from(*b));
            from += n;
        }
        let Some(value) = all.get(from..from + long) else {
            break;
        };
        match (record, set) {
            (1, 90) => utf8 = value == b"\x1b%G",
            (2, 25) => found.push(value),
            _ => {}
        }
        all = &all[from + long..];
    }
    let mut out: Vec<String> = Vec::new();
    for t in found {
        let t = text(t, utf8);
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if !t.is_empty() && t.len() < 200 && !out.contains(&t) && out.len() < 200 {
            out.push(t);
        }
    }
    out
}

/// Few say which letters they use: it's what it reads as, else what Windows used in the west.
fn text(b: &[u8], utf8: bool) -> String {
    const UPPER: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    let words = match std::str::from_utf8(b) {
        Ok(t) => t.to_string(),
        Err(_) if utf8 => String::from_utf8_lossy(b).into_owned(),
        Err(_) => b
            .iter()
            .map(|b| match b {
                0x80..=0x9f => UPPER[usize::from(b - 0x80)],
                b => char::from(*b),
            })
            .collect(),
    };
    words.replace(
        |c: char| c.is_control() || c == char::REPLACEMENT_CHARACTER,
        " ",
    )
}

fn bytes(e: &Exif, tag: Tag) -> Option<Vec<u8>> {
    match &e.get_field(tag, In::PRIMARY)?.value {
        Value::Undefined(b, _) | Value::Byte(b) => Some(b.clone()),
        // (written as numbers, four bytes in each)
        Value::Long(n) if e.little_endian() => {
            Some(n.iter().flat_map(|n| n.to_le_bytes()).collect())
        }
        Value::Long(n) => Some(n.iter().flat_map(|n| n.to_be_bytes()).collect()),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn note(record: u8, set: u8, value: &[u8]) -> Vec<u8> {
        let long = (value.len() as u16).to_be_bytes();
        [&[0x1c, record, set][..], &long, value].concat()
    }

    fn eight_bim(id: u16, name: &[u8], inside: &[u8]) -> Vec<u8> {
        let mut out = [&b"8BIM"[..], &id.to_be_bytes(), &[name.len() as u8], name].concat();
        if name.len().is_multiple_of(2) {
            out.push(0);
        }
        out.extend((inside.len() as u32).to_be_bytes());
        out.extend(inside);
        if inside.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    /// Photoshop's part with these notes, as a JPEG has it.
    pub fn part(notes: &[u8]) -> Vec<u8> {
        let other = eight_bim(0x03ed, b"odd", &[1, 2, 3]);
        [
            &b"Photoshop 3.0\0"[..],
            &other,
            &eight_bim(0x0404, b"", notes),
        ]
        .concat()
    }

    fn jpeg(parts: &[(u8, &[u8])]) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        for (kind, inside) in parts {
            out.extend([0xff, *kind]);
            out.extend((inside.len() as u16 + 2).to_be_bytes());
            out.extend(*inside);
        }
        out.extend([0xff, 0xda, 0, 2, 1, 2, 3]);
        out
    }

    #[test]
    fn reads_the_words_older_programs_wrote() {
        let notes = [
            note(2, 0, &[0, 4]),
            note(2, 5, b"A title"),
            note(2, 25, b"Beach"),
            note(2, 25, b"Caf\xe9 \x96 bar"),
            note(2, 25, b" Beach "),
            note(2, 25, b""),
        ]
        .concat();
        let whole = part(&notes);
        let file = jpeg(&[(0xe0, b"JFIF"), (0xed, &whole)]);
        assert_eq!(tags(&file, None), ["Beach", "Café – bar"]);
        // (in two pieces, each with the name)
        let (a, b) = whole.split_at(40);
        let b = [&b"Photoshop 3.0\0"[..], b].concat();
        let file = jpeg(&[(0xed, a), (0xe1, b"Exif"), (0xed, &b)]);
        assert_eq!(tags(&file, None), ["Beach", "Café – bar"]);
    }

    #[test]
    fn says_which_letters_it_uses() {
        let zoe = "Zoë und Åse";
        let said = [note(1, 90, b"\x1b%G"), note(2, 25, zoe.as_bytes())].concat();
        assert_eq!(listed(&said), [zoe]);
        // (many write it so without saying)
        assert_eq!(listed(&note(2, 25, zoe.as_bytes())), [zoe]);
        // (cut in the middle of a letter at 64 bytes)
        let cut = [note(1, 90, b"\x1b%G"), note(2, 25, b"Zo\xc3")].concat();
        assert_eq!(listed(&cut), ["Zo"]);
    }

    #[test]
    fn a_tiff_has_them_as_bytes_or_as_numbers() {
        let mut notes = note(2, 25, b"Harbour");
        notes.resize(notes.len().next_multiple_of(4), 0);
        for kind in [7u16, 4] {
            let count = notes.len() as u32 / if kind == 4 { 4 } else { 1 };
            let mut t = b"II*\0\x08\0\0\0\x01\0".to_vec();
            t.extend(33723u16.to_le_bytes());
            t.extend(kind.to_le_bytes());
            t.extend(count.to_le_bytes());
            t.extend(26u32.to_le_bytes());
            t.extend(0u32.to_le_bytes());
            t.extend(&notes);
            let e = exif::Reader::new().read_raw(t.clone()).unwrap();
            assert_eq!(tags(&t, Some(&e)), ["Harbour"]);
        }
    }

    #[test]
    fn damaged_ones_are_no_trouble() {
        let whole = jpeg(&[(0xed, &part(&note(2, 25, b"Beach")))]);
        for n in 0..whole.len() {
            tags(&whole[..n], None);
            let mut b = whole.clone();
            for v in [0, 0x1c, 0x7f, 0x80, 0xff] {
                b[n] = v;
                tags(&b, None);
            }
        }
        for long in [[0x80, 0], [0x80, 5], [0xff, 0xff], [0x7f, 0xff]] {
            let b = [&[0x1c, 2, 25][..], &long, &[0xff; 9]].concat();
            assert!(listed(&b).is_empty());
        }
        // (a long one that's fine)
        let b = [&[0x1c, 2, 25, 0x80, 2, 0, 5][..], b"Beach"].concat();
        assert_eq!(listed(&b), ["Beach"]);
    }
}
