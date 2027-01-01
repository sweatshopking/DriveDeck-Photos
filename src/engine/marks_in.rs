// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Writes stars and tags into a JPEG or PNG, where other apps look for them: in its XMP notes, and
//! in the older places too if the photo uses those already (or they'd say something else). As with
//! `place_in`, the picture isn't touched, not even decoded. The new file is taken apart again and
//! only used when nothing but the stars and tags differs; whatever isn't understood stays as it is,
//! and then only Photos knows them.

use drivedeck_core::tr;
use std::ops::Range;
use std::path::Path;

use super::save::{EXIF, MPF, Tiff};
use super::{iptc, metadata, motion, place_in};
use crate::library::marks::same;

const XMP: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const XMP_MORE: &[u8] = b"http://ns.adobe.com/xmp/extension/\0";
const XMP_PNG: &[u8] = b"XML:com.adobe.xmp\0";
const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

const RDF: &str = "http://www.w3.org/1999/02/22-rdf-syntax-ns#";
const BASIC: &str = "http://ns.adobe.com/xap/1.0/";
const WORDS: &str = "http://purl.org/dc/elements/1.1/";
const MICROSOFT: [&str; 2] = [
    "http://ns.microsoft.com/photo/1.0/",
    "http://ns.microsoft.com/photo/1.0",
];
/// Where some apps keep the same tags once more, and what's between the parts of "Trips/Norway"
/// there. Only looked after where they are already.
const LISTS: [(&str, &str, char); 6] = [
    ("http://www.digikam.org/ns/1.0/", "TagsList", '/'),
    (MICROSOFT[0], "LastKeywordXMP", '/'),
    (MICROSOFT[1], "LastKeywordXMP", '/'),
    (
        "http://ns.adobe.com/lightroom/1.0/",
        "hierarchicalSubject",
        '|',
    ),
    (
        "http://ns.iview-multimedia.com/mediapro/1.0/",
        "CatalogSets",
        '|',
    ),
    (WORDS, "subject", '\0'),
];

/// Windows' notes in the camera's: stars, the same in percent, and tags.
const STARS: u16 = 0x4746;
const PERCENT: u16 = 0x4749;
const KEYWORDS: u16 = 0x9c9e;

/// What a photo is to say. What isn't in here stays as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Say {
    /// 0: none.
    pub stars: Option<u8>,
    /// Each tag, and whether the photo has it.
    pub tags: Vec<(String, bool)>,
}

/// Can this kind of file hold them (as far as Photos writes them)?
pub fn can(path: &Path) -> bool {
    place_in::can(path)
}

/// The file with these in it. The very same bytes if it says so already.
pub fn with_marks(file: &[u8], say: &Say) -> Result<Vec<u8>, String> {
    let (stars, tags) = metadata::marks(file);
    let was = Marks {
        stars: stars.unwrap_or(0),
        tags,
    };
    let mut new = was.clone();
    if let Some(n) = say.stars {
        new.stars = n.min(5);
    }
    for (tag, on) in &say.tags {
        let there = new.tags.iter().any(|t| same(t, tag));
        if *on && !there {
            new.tags.push(tag.clone());
        } else if !on {
            new.tags.retain(|t| !same(t, tag));
        }
    }
    if new == was {
        return Ok(file.to_vec());
    }
    let apart = |a: &Marks, b: &Marks| -> Vec<String> {
        let other = |t: &&String| !b.tags.iter().any(|o| same(o, t));
        a.tags.iter().filter(other).cloned().collect()
    };
    let how = How {
        stars: was.stars != new.stars,
        gone: apart(&was, &new),
        more: apart(&new, &was),
        new,
    };
    write(file, &how)
        .filter(|out| only_that_changed(file, out, &how).is_some())
        .ok_or_else(|| tr!("This photo's notes can't be changed safely."))
}

#[derive(Debug, Clone, PartialEq)]
struct Marks {
    stars: u8,
    tags: Vec<String>,
}

/// What's to change: other apps may have noted more than Photos shows, which stays.
struct How {
    /// As Photos reads it afterwards.
    new: Marks,
    /// The stars are others.
    stars: bool,
    gone: Vec<String>,
    more: Vec<String>,
}

impl How {
    fn tags(&self) -> bool {
        !self.gone.is_empty() || !self.more.is_empty()
    }

    fn all(&self) -> Vec<String> {
        [&self.gone[..], &self.more].concat()
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Exif,
    Xmp,
    /// Photoshop's part, which has the older keywords.
    Older,
    /// Where a second picture begins.
    Index,
    Other,
}

/// A part of the file: all of it, and what's in it.
struct Part {
    kind: Kind,
    all: Range<usize>,
    inside: Range<usize>,
}

/// The file's parts, and where the picture itself begins (for a PNG its end: the picture is some of
/// the parts there). None: it isn't whole, or there's something about it that isn't understood.
fn parts(file: &[u8]) -> Option<(Vec<Part>, usize)> {
    let mut out: Vec<Part> = Vec::new();
    let once = |out: &[Part], kind| !out.iter().any(|p| p.kind == kind);
    if file.starts_with(PNG) {
        let (mut i, mut whole) = (PNG.len(), false);
        while i < file.len() {
            let long = u32::from_be_bytes(file.get(i..i + 4)?.try_into().ok()?) as usize;
            let end = i.checked_add(long)?.checked_add(12)?;
            let name = file.get(i + 4..i + 8)?;
            let inside = i + 8..end - 4;
            let b = file.get(inside.clone())?;
            let kind = match name {
                b"eXIf" => Kind::Exif,
                b"iTXt" if b.starts_with(XMP_PNG) => Kind::Xmp,
                _ => Kind::Other,
            };
            file.get(i..end)?;
            if kind != Kind::Other && !once(&out, kind) {
                return None;
            }
            out.push(Part {
                kind,
                all: i..end,
                inside,
            });
            i = end;
            if name == b"IEND" {
                whole = true;
            }
        }
        return whole.then_some((out, file.len()));
    }
    if !file.starts_with(&[0xff, 0xd8]) {
        return None;
    }
    let mut i = 2;
    while let &[0xff, name] = file.get(i..i + 2)? {
        if name == 0xff {
            i += 1;
            continue;
        }
        if name == 0xda {
            // (it has an end: not one that's still being copied here)
            let end = file[i..].windows(2).any(|w| w == [0xff, 0xd9]);
            return end.then_some((out, i));
        }
        let long = usize::from(u16::from_be_bytes(file.get(i + 2..i + 4)?.try_into().ok()?));
        let inside = i + 4..i + 2 + long;
        let b = file.get(inside.clone())?;
        let kind = match name {
            0xe1 if b.starts_with(EXIF) => Kind::Exif,
            0xe1 if b.starts_with(XMP) => Kind::Xmp,
            // (what didn't fit in the notes: stars and tags in there would count too)
            0xe1 if b.starts_with(XMP_MORE) && says_any(b) => return None,
            0xed if b.starts_with(iptc::NAME) => Kind::Older,
            0xe2 if b.starts_with(MPF) => Kind::Index,
            _ => Kind::Other,
        };
        // (notes in two pieces aren't put together)
        if kind != Kind::Other && !once(&out, kind) {
            return None;
        }
        out.push(Part {
            kind,
            all: i..i + 2 + long,
            inside,
        });
        i += 2 + long;
    }
    None
}

fn says_any(b: &[u8]) -> bool {
    [&b"Rating"[..], b"subject", b"TagsList", b"LastKeyword"]
        .iter()
        .any(|w| b.windows(w.len()).any(|x| x == *w))
}

fn write(file: &[u8], how: &How) -> Option<Vec<u8>> {
    let mut out = file.to_vec();
    if let Some(p) = find(&out, Kind::Exif)? {
        let skip = exif_skip(&out);
        let notes = camera_notes(&out[p.inside.start + skip..p.inside.end], how)?;
        let inside = [&out[p.inside.start..p.inside.start + skip], &notes].concat();
        out = put(&out, p.all, Kind::Exif, &inside)?;
    }
    if how.tags()
        && let Some(p) = find(&out, Kind::Older)?
    {
        let inside = &out[p.inside.clone()][iptc::NAME.len()..];
        if let Some(b) = iptc::with_tags(inside, &how.gone, &how.more)? {
            out = put(&out, p.all, Kind::Older, &[iptc::NAME, &b].concat())?;
        }
    }
    let have = find(&out, Kind::Xmp)?;
    let (at, before, text) = match &have {
        Some(p) => {
            let b = &out[p.inside.clone()];
            let skip = xmp_skip(&out, b)?;
            let text = std::str::from_utf8(&b[skip..]).ok()?;
            (p.all.clone(), b[..skip].to_vec(), xmp_with(text, how)?)
        }
        None => {
            let (all, picture) = parts(&out)?;
            let png = out.starts_with(PNG);
            // (after the camera's notes, or else where those would be)
            let at = if png {
                let first = all.iter().find(|p| &out[p.all.start + 4..][..4] == b"IDAT");
                first?.all.start
            } else if let Some(p) = all.iter().find(|p| p.kind == Kind::Exif) {
                p.all.end
            } else {
                let jfif = all
                    .first()
                    .filter(|p| out[p.all.start + 1] == 0xe0 && p.all.start == 2);
                jfif.map_or(2, |p| p.all.end).min(picture)
            };
            let before = if png {
                [XMP_PNG, &[0; 4]].concat()
            } else {
                XMP.to_vec()
            };
            (at..at, before, xmp_with(EMPTY, how)?)
        }
    };
    put(
        &out,
        at,
        Kind::Xmp,
        &[&before[..], text.as_bytes()].concat(),
    )
}

/// The one of this kind, if there is one. None: the file isn't understood.
fn find(file: &[u8], kind: Kind) -> Option<Option<Part>> {
    Some(parts(file)?.0.into_iter().find(|p| p.kind == kind))
}

/// Puts a part in another's place (or between two, when that place is empty).
fn put(file: &[u8], at: Range<usize>, kind: Kind, inside: &[u8]) -> Option<Vec<u8>> {
    if file.starts_with(PNG) {
        let name = if kind == Kind::Exif { b"eXIf" } else { b"iTXt" };
        let chunk = [name, inside].concat();
        return Some(
            [
                &file[..at.start],
                &u32::try_from(inside.len()).ok()?.to_be_bytes(),
                &chunk,
                &place_in::check(&chunk).to_be_bytes(),
                &file[at.end..],
            ]
            .concat(),
        );
    }
    let name = if kind == Kind::Older { 0xed } else { 0xe1 };
    // (more than a part has room for: then not)
    let long = u16::try_from(inside.len() + 2).ok()?;
    let part = [&[0xff, name][..], &long.to_be_bytes(), inside].concat();
    let index = find(file, Kind::Index)?.map(|p| p.inside.start + MPF.len());
    place_in::with_part(file, (at.start, at.end), &part, index)
}

/// How far into their part the camera's notes start.
fn exif_skip(file: &[u8]) -> usize {
    if file.starts_with(PNG) { 0 } else { EXIF.len() }
}

/// The same for the XMP notes. None: they're packed.
fn xmp_skip(file: &[u8], inside: &[u8]) -> Option<usize> {
    if !file.starts_with(PNG) {
        return Some(XMP.len());
    }
    // (packed or not, how, then two names with a zero after each)
    let n = XMP_PNG.len();
    if *inside.get(n)? != 0 {
        return None;
    }
    let mut at = n + 2;
    for _ in 0..2 {
        at += inside.get(at..)?.iter().position(|b| *b == 0)? + 1;
    }
    Some(at)
}

// ---------------- the camera's notes ----------------

/// Where Windows' notes are in the camera's: which, and where they start and end.
fn windows(notes: &[u8]) -> Option<Vec<(u16, Range<usize>)>> {
    let t = Tiff::new(notes)?;
    let main = t.entries(t.long(4)? as usize);
    main.iter()
        .filter(|e| [STARS, PERCENT, KEYWORDS].contains(&e.tag))
        .map(|e| {
            let at = e.data..e.data.checked_add(e.bytes())?;
            notes.get(at.clone()).map(|_| (e.tag, at))
        })
        .collect()
}

/// Windows' own, changed in their place where they are: they'd count before the others, or say
/// what isn't true any more.
fn camera_notes(notes: &[u8], how: &How) -> Option<Vec<u8>> {
    let mut out = notes.to_vec();
    let Some(t) = Tiff::new(notes) else {
        return Some(out);
    };
    for (tag, at) in windows(notes)? {
        let to = &mut out[at];
        if tag == KEYWORDS {
            if how.tags() {
                let mut all = windows_tags(to);
                all.retain(|t| !how.gone.iter().any(|g| same(g, t)));
                for t in &how.more {
                    if !all.iter().any(|a| same(a, t)) {
                        all.push(t.clone());
                    }
                }
                put_windows_tags(to, &all);
            }
            continue;
        }
        if !how.stars {
            continue;
        }
        let n = match tag {
            STARS => u16::from(how.new.stars),
            _ => percent(how.new.stars),
        };
        match (to.len(), t.big) {
            (2, true) => to.copy_from_slice(&n.to_be_bytes()),
            (2, false) => to.copy_from_slice(&n.to_le_bytes()),
            (4, true) => to.copy_from_slice(&u32::from(n).to_be_bytes()),
            (4, false) => to.copy_from_slice(&u32::from(n).to_le_bytes()),
            _ => return None,
        }
    }
    Some(out)
}

/// "Beach;Harbour", in two bytes a letter and with a zero at the end.
fn windows_tags(b: &[u8]) -> Vec<String> {
    let two = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
    let all: Vec<u16> = two.take_while(|c| *c != 0).collect();
    let all = String::from_utf16_lossy(&all);
    let all = all.split(';').map(str::trim).filter(|t| !t.is_empty());
    all.map(str::to_string).collect()
}

/// As many of them as there's room for, the ones that were there first. (Windows itself goes by the
/// newer notes.)
fn put_windows_tags(room: &mut [u8], tags: &[String]) {
    let mut all: Vec<u8> = Vec::new();
    for t in tags {
        let sep = if all.is_empty() { "" } else { ";" };
        let one = sep.encode_utf16().chain(t.encode_utf16());
        let one: Vec<u8> = one.flat_map(u16::to_le_bytes).collect();
        if all.len() + one.len() + 2 <= room.len() {
            all.extend(one);
        }
    }
    room.fill(0);
    room[..all.len()].copy_from_slice(&all);
}

/// Stars as Windows counts them.
fn percent(stars: u8) -> u16 {
    [0, 1, 25, 50, 75, 99][usize::from(stars.min(5))]
}

// ---------------- the XMP notes ----------------

const EMPTY: &str = concat!(
    "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n",
    r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">"#,
    "</rdf:RDF></x:xmpmeta>\n<?xpacket end=\"w\"?>"
);

fn escaped(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// The last part of "Trips/Norway".
fn last(t: &str, between: char) -> &str {
    t.rsplit(between).next().unwrap_or(t).trim()
}

/// Does this line of a list stand for one of these? Not when all of it is a tag that `stays`.
fn is_one_of(these: &[String], line: &str, between: char, stays: &[String]) -> bool {
    let any = |t: &str| these.iter().any(|g| same(g, t));
    any(line) || any(last(line, between)) && !stays.iter().any(|s| same(s, line))
}

/// The notes' own list of things, and what's in it: descriptions, one after the other.
fn described<'a, 'i>(
    doc: &'a roxmltree::Document<'i>,
) -> Option<(roxmltree::Node<'a, 'i>, Vec<roxmltree::Node<'a, 'i>>)> {
    let rdf = doc.descendants().find(|n| n.has_tag_name((RDF, "RDF")))?;
    let all: Vec<_> = rdf.children().filter(|n| n.is_element()).collect();
    all.iter()
        .all(|n| n.has_tag_name((RDF, "Description")))
        .then_some((rdf, all))
}

fn is_rating(space: Option<&str>, name: &str) -> bool {
    name == "Rating" && space.is_some_and(|s| s == BASIC || MICROSOFT.contains(&s))
}

fn list_of(n: &roxmltree::Node) -> Option<char> {
    let name = n.tag_name();
    LISTS
        .iter()
        .find(|l| name.namespace() == Some(l.0) && name.name() == l.1)
        .map(|l| l.2)
}

fn xmp_with(text: &str, how: &How) -> Option<String> {
    let (new, stars) = (&how.new, how.stars);
    // (zeros or spaces may fill it up)
    let end = text.trim_end_matches('\0').len();
    let (text, rest) = text.split_at(end);
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).ok()?;
    let skip = text.len() - text.trim_start_matches('\u{feff}').len();
    let (rdf, all) = described(&doc)?;
    // (each place in the text, and what goes there)
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();

    let mut rated = false;
    let value = |space: Option<&str>| match space {
        Some(BASIC) => new.stars.to_string(),
        _ => percent(new.stars).to_string(),
    };
    let mut listed = false;
    for d in &all {
        for a in d.attributes() {
            if stars && is_rating(a.namespace(), a.name()) {
                rated |= a.namespace() == Some(BASIC);
                edits.push((a.range_value(), value(a.namespace())));
            }
            // (a list can't be written like that)
            if LISTS
                .iter()
                .any(|l| a.namespace() == Some(l.0) && a.name() == l.1)
            {
                return None;
            }
        }
        for e in d.children().filter(|e| e.is_element()) {
            let space = e.tag_name().namespace();
            if stars && is_rating(space, e.tag_name().name()) {
                let mut inside = e.children();
                let one = inside.next().filter(|t| t.is_text())?;
                if inside.next().is_some() {
                    return None;
                }
                rated |= space == Some(BASIC);
                edits.push((one.range(), value(space)));
            }
            if let Some(between) = list_of(&e).filter(|_| how.tags()) {
                // (tags that were only there the older way come along to where the new ones go)
                let first = between == '\0' && !listed;
                listed |= between == '\0';
                let add: &[String] = if first && empty(&e) {
                    &new.tags
                } else if first || between != '\0' {
                    &how.more
                } else {
                    &[]
                };
                list_edits(&doc, &e, between, how, add, &mut edits)?;
            }
        }
    }
    let mut own = String::new();
    if stars && !rated && new.stars > 0 {
        own.push_str(&format!(
            r#" xmlns:xmp="{BASIC}" xmp:Rating="{}""#,
            new.stars
        ));
    }
    let mut lists = String::new();
    if how.tags() && !listed && !new.tags.is_empty() {
        own.push_str(&format!(r#" xmlns:dc="{WORDS}""#));
        let all: String = (new.tags.iter())
            .map(|t| format!("<rdf:li>{}</rdf:li>", escaped(t)))
            .collect();
        lists = format!("<dc:subject><rdf:Bag>{all}</rdf:Bag></dc:subject>");
    }
    if !own.is_empty() {
        let (at, name) = closing(&doc, &rdf)?;
        if name != "rdf:RDF" {
            return None;
        }
        // (all descriptions are of the same thing, whatever it's called here)
        let about = all
            .iter()
            .find_map(|d| d.attributes().find(|a| a.name() == "about"))
            .map_or("", |a| &doc.input_text()[a.range_value()]);
        // (its quotes may have been the other ones)
        if about.contains('"') {
            return None;
        }
        edits.push((
            at..at,
            format!(r#"<rdf:Description rdf:about="{about}"{own}>{lists}</rdf:Description>"#),
        ));
    }
    edits.sort_by_key(|e| (e.0.start, e.0.end));
    let mut out = doc.input_text().to_string();
    for (at, with) in edits.into_iter().rev() {
        out.replace_range(at, &with);
    }
    Some([&text[..skip], &out, rest].concat())
}

/// Has a list nothing in it?
fn empty(list: &roxmltree::Node) -> bool {
    !list.descendants().any(|n| n.has_tag_name((RDF, "li")))
}

/// Where an element's closing tag starts, and its name as it's written. None: it has none (`<a/>`).
fn closing<'a>(doc: &'a roxmltree::Document, n: &roxmltree::Node) -> Option<(usize, &'a str)> {
    let all = n.range();
    let text = &doc.input_text()[all.clone()];
    if text.ends_with("/>") {
        return None;
    }
    let at = text.rfind("</")?;
    let name = text[at + 2..].trim_end_matches('>').trim();
    Some((all.start + at, name))
}

/// Takes tags out of a list and puts others in.
fn list_edits(
    doc: &roxmltree::Document,
    list: &roxmltree::Node,
    between: char,
    how: &How,
    more: &[String],
    edits: &mut Vec<(Range<usize>, String)>,
) -> Option<()> {
    let mut inside = list.children().filter(|n| n.is_element());
    let bag = inside.next()?;
    let known = ["Bag", "Seq", "Alt"].iter();
    if inside.next().is_some() || !known.into_iter().any(|k| bag.has_tag_name((RDF, *k))) {
        return None;
    }
    let mut have: Vec<&str> = Vec::new();
    for li in bag.children().filter(|n| n.is_element()) {
        // (something more than a word)
        if !li.has_tag_name((RDF, "li")) || li.children().any(|c| !c.is_text()) {
            return None;
        }
        let t = li.text().unwrap_or_default();
        let plain = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if is_one_of(&how.gone, &plain, between, &how.new.tags) {
            edits.push((li.range(), String::new()));
        } else {
            have.push(t);
        }
    }
    let new: String = more
        .iter()
        // (one with that letter in it would be two, one in the other)
        .filter(|t| !t.contains(between) && !have.iter().any(|h| same(h.trim(), t)))
        .map(|t| format!("<rdf:li>{}</rdf:li>", escaped(t)))
        .collect();
    if new.is_empty() {
        return Some(());
    }
    match closing(doc, &bag) {
        Some((at, _)) => edits.push((at..at, new)),
        None => {
            let name = bag.tag_name().name();
            edits.push((bag.range(), format!("<rdf:{name}>{new}</rdf:{name}>")));
        }
    }
    Some(())
}

// ---------------- is it still the same photo? ----------------

/// Takes both apart and compares them: every byte but the stars and tags is as it was, and they say
/// what they should, read as any photo is.
fn only_that_changed(old: &[u8], new: &[u8], how: &How) -> Option<()> {
    let (want, tags) = (&how.new, how.all());
    let yes = |b: bool| b.then_some(());
    let ((a, a_end), (b, b_end)) = (parts(old)?, parts(new)?);
    // the picture, and all the file has besides notes
    let rest = |file: &'_ [u8], all: &[Part]| -> Vec<Vec<u8>> {
        all.iter()
            .filter(|p| p.kind == Kind::Other)
            .map(|p| file[p.all.clone()].to_vec())
            .collect()
    };
    yes(rest(old, &a) == rest(new, &b) && old[a_end..] == new[b_end..])?;
    yes(old.starts_with(PNG) || a_end < old.len())?;
    // the other pictures in it
    let inside = |all: &[Part], file: &[u8], kind| {
        all.iter()
            .find(|p| p.kind == kind)
            .map(|p| file[p.inside.clone()].to_vec())
    };
    let second = |file: &[u8], all: &[Part]| -> Vec<Vec<u8>> {
        all.iter()
            .filter(|p| p.kind == Kind::Index)
            .flat_map(|p| super::save::pictures(file, p.inside.start + MPF.len()))
            .map(<[u8]>::to_vec)
            .collect()
    };
    yes(second(old, &a) == second(new, &b))?;
    let has_index = |all: &[Part]| all.iter().any(|p| p.kind == Kind::Index);
    yes(has_index(&a) == has_index(&b))?;
    // the camera's notes, but for Windows' own
    let notes = |all: &[Part], file: &[u8]| {
        let mut n = inside(all, file, Kind::Exif)?.split_off(exif_skip(file));
        // (of Windows' tags, those that were to change)
        let mut other = Vec::new();
        for (tag, at) in windows(&n).unwrap_or_default() {
            if tag == KEYWORDS {
                other = windows_tags(&n[at.clone()]);
                other.retain(|t| !tags.iter().any(|g| same(g, t)));
            }
            n[at].fill(0);
        }
        Some((n, other))
    };
    yes(notes(&a, old) == notes(&b, new))?;
    // (Windows' number of stars is the new one, or what it was)
    let number = |all: &[Part], file: &[u8]| {
        let n = inside(all, file, Kind::Exif)?.split_off(exif_skip(file));
        let big = Tiff::new(&n)?.big;
        let (_, at) = windows(&n)?.into_iter().find(|w| w.0 == STARS)?;
        let add = |sum: u32, b: &u8| sum << 8 | u32::from(*b);
        Some(match big {
            true => n[at].iter().fold(0, add),
            false => n[at].iter().rev().fold(0, add),
        })
    };
    let is = number(&b, new);
    yes(is.is_none_or(|n| n == u32::from(want.stars)) || is == number(&a, old))?;
    // Photoshop's part, but for the keywords
    let older = |all: &[Part], file: &[u8]| {
        let part = inside(all, file, Kind::Older)?;
        Some(iptc::but_tags(&part[iptc::NAME.len()..], &tags))
    };
    yes(older(&a, old) == older(&b, new))?;
    // the XMP notes, but for these
    let xmp = |all: &[Part], file: &[u8]| -> Option<Vec<String>> {
        let Some(part) = inside(all, file, Kind::Xmp) else {
            return Some(Vec::new());
        };
        let skip = xmp_skip(file, &part)?;
        but_marks(std::str::from_utf8(&part[skip..]).ok()?, how)
    };
    yes(xmp(&a, old)? == xmp(&b, new)?)?;
    let said = |file: &[u8]| motion::Said {
        stars: None,
        tags: Vec::new(),
        ..motion::said(file)
    };
    yes(said(old) == said(new))?;
    let (stars, mut is) = metadata::marks(new);
    let mut want_tags = want.tags.clone();
    is.sort();
    want_tags.sort();
    yes(stars.unwrap_or(0) == want.stars && is == want_tags)
}

/// Everything the notes say but the stars and those tags that were to change, as it's written.
fn but_marks(text: &str, how: &How) -> Option<Vec<String>> {
    let these = how.all();
    let text = text.trim_matches(|c| c == '\0' || c == '\u{feff}');
    let doc = roxmltree::Document::parse(text).ok()?;
    let mut out = Vec::new();
    for d in described(&doc)?.1 {
        for a in d.attributes() {
            if !is_rating(a.namespace(), a.name()) && a.name() != "about" {
                out.push(format!("{:?} {} {}", a.namespace(), a.name(), a.value()));
            }
        }
        for e in d.children().filter(|e| e.is_element()) {
            let name = e.tag_name();
            if let Some(between) = list_of(&e) {
                let line = |n: roxmltree::Node| {
                    let t = n.text().unwrap_or_default();
                    t.split_whitespace().collect::<Vec<_>>().join(" ")
                };
                let all = e.descendants().filter(|n| n.has_tag_name((RDF, "li")));
                out.extend(
                    all.map(line)
                        .filter(|l| !is_one_of(&these, l, between, &how.new.tags))
                        // (tags from the older places may have come along)
                        .filter(|l| between != '\0' || !how.new.tags.iter().any(|t| same(t, l)))
                        .map(|l| format!("{} {l}", name.name())),
                );
            } else if !is_rating(name.namespace(), name.name()) {
                out.push(text[e.range()].to_string());
            }
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "marks_in_tests.rs"]
mod tests;
