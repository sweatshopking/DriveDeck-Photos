// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Motion photos: the few seconds of video phones keep inside a photo's own file (Google's and
//! Samsung's way), and the notes that say which photos belong together: a burst, or an iPhone's
//! Live Photo with the video beside it.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// No phone keeps more than this in a photo; a number that says so is damaged.
const MOST: u64 = 200 << 20;

/// The words of a file's XMP notes, found in the first part of it.
fn xmp(head: &[u8]) -> &[u8] {
    let find = |b: &[u8], w: &[u8]| b.windows(w.len()).position(|x| x == w);
    let Some(from) = find(head, b"<x:xmpmeta") else {
        return &[];
    };
    let to = find(&head[from..], b"</x:xmpmeta").unwrap_or(head.len() - from);
    &head[from..from + to]
}

/// `name="value"` or `<..name>value<`, wherever it stands in the notes.
fn value(words: &[u8], name: &str) -> Option<String> {
    let n = name.as_bytes();
    let mut from = 0;
    while let Some(i) = words[from..].windows(n.len()).position(|w| w == n) {
        let after = from + i + n.len();
        from = after;
        let end = match words.get(after) {
            Some(b'=') if matches!(words.get(after + 1), Some(b'"' | b'\'')) => words[after + 1],
            Some(b'>') => b'<',
            _ => continue,
        };
        let start = after + if end == b'<' { 1 } else { 2 };
        let long = words[start..].iter().take(200).position(|b| *b == end)?;
        let v = String::from_utf8_lossy(&words[start..start + long]);
        return Some(v.trim().to_string()).filter(|v| !v.is_empty());
    }
    None
}

/// What the notes in a photo's first part say.
#[derive(Debug, Default, PartialEq)]
pub struct Said {
    /// It has a video inside; and how long that is, from the end of the file.
    pub moves: bool,
    pub long: Option<u64>,
    /// Which burst it's of.
    pub burst: Option<String>,
    /// How many stars it has.
    pub stars: Option<u8>,
    /// The words it's sorted under.
    pub tags: Vec<String>,
}

pub fn said(head: &[u8]) -> Said {
    let words = xmp(head);
    if words.is_empty() {
        return Said::default();
    }
    let yes = |n| value(words, n).as_deref() == Some("1");
    let moves = yes(":MotionPhoto") || yes(":MicroVideo");
    Said {
        moves,
        long: moves
            .then(|| {
                value(words, ":MicroVideoOffset")
                    .or_else(|| in_list(words))
                    .and_then(|v| v.parse().ok())
            })
            .flatten(),
        burst: value(words, ":BurstID").or_else(|| value(words, ":BurstId")),
        stars: value(words, "xmp:Rating")
            .and_then(|v| v.parse::<f32>().ok())
            .map(|v| v as u8)
            .filter(|v| (1..=5).contains(v)),
        tags: tags(words),
    }
}

/// `<dc:subject><rdf:Bag><rdf:li>Beach</rdf:li>…`: the words a photo is sorted under.
fn tags(words: &[u8]) -> Vec<String> {
    let words = String::from_utf8_lossy(words);
    let Some((_, list)) = words.split_once("<dc:subject") else {
        return Vec::new();
    };
    let list = list.split("</dc:subject").next().unwrap_or("");
    let mut all: Vec<String> = Vec::new();
    for t in list.split("<rdf:li").skip(1) {
        let Some((_, t)) = t.split_once('>') else {
            continue;
        };
        let t = t.split('<').next().unwrap_or("");
        let t = [
            ("&lt;", "<"),
            ("&gt;", ">"),
            ("&quot;", "\""),
            ("&apos;", "'"),
            ("&amp;", "&"),
        ]
        .iter()
        .fold(t.to_string(), |t, (from, to)| t.replace(from, to));
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if !t.is_empty() && t.len() < 200 && !all.contains(&t) && all.len() < 200 {
            all.push(t);
        }
    }
    all
}

/// The length of the video in the list of what the file holds (`Container:Item`).
fn in_list(words: &[u8]) -> Option<String> {
    let words = String::from_utf8_lossy(words);
    words
        .split("<Container:Item")
        .skip(1)
        .find(|i| i.contains("\"MotionPhoto\"") || i.contains(">MotionPhoto<"))
        .and_then(|i| value(i.as_bytes(), "Item:Length"))
}

/// Where in the file its video is: from, and how long. `long`: what the notes say. Older Samsung
/// phones write no notes, but a list at the end of the file.
fn place(f: &mut File, long: Option<u64>) -> Option<(u64, u64)> {
    let size = f.metadata().ok()?.len();
    let is_video = |f: &mut File, at: u64| {
        let mut b = [0u8; 8];
        f.seek(SeekFrom::Start(at)).is_ok() && f.read_exact(&mut b).is_ok() && &b[4..] == b"ftyp"
    };
    if let Some(at) = long.and_then(|l| size.checked_sub(l)).filter(|at| *at > 0)
        && is_video(f, at)
    {
        return Some((at, size - at));
    }
    if let Some(v) = samsung(f, size)
        && is_video(f, v.0)
    {
        return Some(v);
    }
    // (HEIC: in a box of its own after the picture)
    let mut at = 0;
    for _ in 0..64 {
        let mut h = [0u8; 16];
        f.seek(SeekFrom::Start(at)).ok()?;
        f.read_exact(&mut h[..8]).ok()?;
        let mut head = 8;
        let mut n = u64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]));
        if n == 1 {
            f.read_exact(&mut h[8..]).ok()?;
            n = u64::from_be_bytes(h[8..].try_into().ok()?);
            head = 16;
        }
        if at == 0 && &h[4..8] != b"ftyp" {
            return None;
        }
        let end = if n == 0 { size } else { at.checked_add(n)? };
        if n != 0 && n < head || end > size {
            return None;
        }
        if &h[4..8] == b"mpvd" && is_video(f, at + head) {
            return Some((at + head, end - at - head));
        }
        at = end;
    }
    None
}

/// Samsung's list: at the very end "SEFT", before it how long the list is.
fn samsung(f: &mut File, size: u64) -> Option<(u64, u64)> {
    let mut end = [0u8; 8];
    f.seek(SeekFrom::Start(size.checked_sub(8)?)).ok()?;
    f.read_exact(&mut end).ok()?;
    if &end[4..] != b"SEFT" {
        return None;
    }
    let long = u64::from(u32::from_le_bytes(end[..4].try_into().ok()?));
    let list = size.checked_sub(8 + long)?;
    if !(12..1 << 16).contains(&long) {
        return None;
    }
    let mut b = vec![0u8; long as usize];
    f.seek(SeekFrom::Start(list)).ok()?;
    f.read_exact(&mut b).ok()?;
    if !b.starts_with(b"SEFH") {
        return None;
    }
    let at = |b: &[u8], i: usize| Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?));
    for i in 0..at(&b, 8)?.min(200) as usize {
        let e = 12 + i * 12;
        // (what it is: 0x0a30, the motion photo's video)
        if b.get(e + 2..e + 4)? != [0x30, 0x0a] {
            continue;
        }
        let (back, n) = (u64::from(at(&b, e + 4)?), u64::from(at(&b, e + 8)?));
        let from = list.checked_sub(back)?;
        let mut h = [0u8; 8];
        f.seek(SeekFrom::Start(from)).ok()?;
        f.read_exact(&mut h).ok()?;
        let name = 8 + u64::from(at(&h, 4)?);
        return Some((from + name, n.checked_sub(name)?));
    }
    None
}

/// Whether there's a video in it that can be played.
pub fn has(file: &Path, said: &Said, old_samsung: bool) -> bool {
    // (looking takes a read or two more: only where there's reason to)
    (said.moves || old_samsung)
        && File::open(file)
            .ok()
            .and_then(|mut f| place(&mut f, said.long))
            .is_some_and(|(_, n)| n > 1000 && n < MOST)
}

/// The same for a file nothing is known of yet.
pub fn inside(file: &Path) -> bool {
    let mut head = Vec::new();
    File::open(file).is_ok_and(|f| f.take(256 * 1024).read_to_end(&mut head).is_ok())
        && has(file, &said(&head), true)
}

/// The video of a photo, as a file of its own that's gone once this is.
#[cfg(target_os = "linux")]
pub struct Short(File);

#[cfg(target_os = "linux")]
impl Short {
    /// (only in memory: a name that ends in nought; a new descriptor that's only this file's)
    fn new() -> Option<(Self, File)> {
        use std::os::fd::FromRawFd;
        // SAFETY: as said
        let f = unsafe {
            let fd = libc::memfd_create(c"motion".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return None;
            }
            File::from_raw_fd(fd)
        };
        Some((Short(f.try_clone().ok()?), f))
    }

    pub fn path(&self) -> std::path::PathBuf {
        use std::os::fd::AsRawFd;
        format!("/proc/self/fd/{}", self.0.as_raw_fd()).into()
    }
}

/// (Windows has no such files in memory: it's one among the temporary ones.)
#[cfg(windows)]
pub struct Short(std::path::PathBuf);

#[cfg(windows)]
impl Short {
    fn new() -> Option<(Self, File)> {
        let new = tempfile::Builder::new()
            .prefix("drivedeck-photos-")
            .suffix(".mp4")
            .tempfile();
        let (f, path) = new.ok()?.keep().ok()?;
        Some((Short(path), f))
    }

    pub fn path(&self) -> std::path::PathBuf {
        self.0.clone()
    }
}

#[cfg(windows)]
impl Drop for Short {
    fn drop(&mut self) {
        // (the player may have it open for a moment longer, and Windows keeps an open file)
        if std::fs::remove_file(&self.0).is_ok() {
            return;
        }
        let at = std::mem::take(&mut self.0);
        std::thread::spawn(move || {
            for _ in 0..40 {
                std::thread::sleep(std::time::Duration::from_millis(250));
                if std::fs::remove_file(&at).is_ok() || !at.exists() {
                    return;
                }
            }
        });
    }
}

/// The video inside a photo.
pub fn video(file: &Path) -> Option<Short> {
    let mut f = File::open(file).ok()?;
    let mut head = Vec::new();
    (&mut f).take(256 * 1024).read_to_end(&mut head).ok()?;
    let (at, n) = place(&mut f, said(&head).long).filter(|(_, n)| *n < MOST)?;
    let (short, mut out) = Short::new()?;
    f.seek(SeekFrom::Start(at)).ok()?;
    std::io::copy(&mut f.take(n), &mut out).ok()?;
    out.flush().ok()?;
    Some(short)
}

/// What Apple's maker notes say: which burst a photo is of (11), and the name it shares with the
/// video of a Live Photo (17).
pub fn apple(note: &[u8]) -> (Option<String>, Option<String>) {
    let text = |tag: u16| -> Option<String> {
        let short = |at: usize| Some(u16::from_be_bytes(note.get(at..at + 2)?.try_into().ok()?));
        let long = |at: usize| {
            let v = u32::from_be_bytes(note.get(at..at + 4)?.try_into().ok()?);
            usize::try_from(v).ok()
        };
        for i in 0..usize::from(short(14)?) {
            let at = 16 + i * 12;
            // (2: text, of so many letters, kept elsewhere in the notes)
            if short(at)? == tag && short(at + 2)? == 2 {
                let (n, to) = (long(at + 4)?, long(at + 8)?);
                let t = note.get(to..to.checked_add(n.min(200))?)?;
                let t = String::from_utf8_lossy(t);
                let t = t.trim_matches(char::from(0)).trim();
                return (t.len() > 4).then(|| t.to_string());
            }
        }
        None
    };
    if !note.starts_with(b"Apple iOS\0") || note.get(12..14) != Some(b"MM") {
        return (None, None);
    }
    (text(11), text(17))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    const VIDEO: &[u8] = b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom and the rest of it";

    fn video_of(bytes: &[u8]) -> Option<Vec<u8>> {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("a.jpg");
        std::fs::write(&f, bytes).unwrap();
        let v = video(&f)?;
        let out = std::fs::read(v.path()).unwrap();
        #[cfg(windows)]
        {
            let at = v.path();
            drop(v);
            assert!(!at.exists(), "it's gone with it");
        }
        Some(out)
    }

    #[test]
    fn google_s_notes_old_and_new() {
        let old = format!(
            r#"<x:xmpmeta><rdf:Description GCamera:MicroVideo="1" GCamera:MicroVideoOffset="{}" xmp:Rating="4"/></x:xmpmeta>"#,
            VIDEO.len()
        );
        let new = format!(
            r#"<x:xmpmeta><rdf:Description GCamera:MotionPhoto="1" GCamera:BurstID="ab-12"><rdf:li><Container:Item Item:Mime="image/jpeg" Item:Semantic="Primary" Item:Length="0"/></rdf:li><rdf:li><Container:Item Item:Mime="video/mp4" Item:Semantic="MotionPhoto" Item:Length="{}"/></rdf:li></rdf:Description></x:xmpmeta>"#,
            VIDEO.len()
        );
        for words in [&old, &new] {
            let s = said(words.as_bytes());
            assert!(s.moves);
            assert_eq!(s.long, Some(VIDEO.len() as u64));
            let file = [b"\xff\xd8 ".as_slice(), words.as_bytes(), VIDEO].concat();
            assert_eq!(video_of(&file).as_deref(), Some(VIDEO));
        }
        assert_eq!(said(old.as_bytes()).stars, Some(4));
        assert_eq!(said(new.as_bytes()).burst.as_deref(), Some("ab-12"));
        let not = r#"<x:xmpmeta><a GCamera:MotionPhoto="0" xmp:Rating="0"/></x:xmpmeta>"#;
        assert_eq!(said(not.as_bytes()), Said::default());
        assert_eq!(said(b"no notes at all"), Said::default());
        let sorted = "<x:xmpmeta><dc:subject>\n<rdf:Bag><rdf:li>Beach</rdf:li>\n<rdf:li xml:lang='x'>Tom &amp; Zo\u{eb}</rdf:li><rdf:li/><rdf:li>Beach</rdf:li></rdf:Bag></dc:subject></x:xmpmeta>";
        assert_eq!(said(sorted.as_bytes()).tags, ["Beach", "Tom & Zo\u{eb}"]);
        // (says so, but the video was cut off by a messenger)
        assert_eq!(video_of(old.as_bytes()), None);
    }

    #[test]
    fn samsung_s_list_and_the_box_in_a_heic() {
        let name = b"MotionPhoto_Data";
        let mut file = b"\xff\xd8 a photo \xff\xd9".to_vec();
        let from = file.len();
        file.extend([0, 0, 0x30, 0x0a]);
        file.extend((name.len() as u32).to_le_bytes());
        file.extend(name);
        file.extend(VIDEO);
        let n = (file.len() - from) as u32;
        file.extend(b"SEFH");
        file.extend(106u32.to_le_bytes());
        file.extend(1u32.to_le_bytes());
        file.extend([0, 0, 0x30, 0x0a]);
        file.extend(n.to_le_bytes());
        file.extend(n.to_le_bytes());
        file.extend(24u32.to_le_bytes());
        file.extend(b"SEFT");
        assert_eq!(video_of(&file).as_deref(), Some(VIDEO));

        let boxed = |kind: &[u8], body: &[u8]| {
            let mut b = (body.len() as u32 + 8).to_be_bytes().to_vec();
            b.extend(kind);
            b.extend(body);
            b
        };
        let heic = [
            boxed(b"ftyp", b"heic"),
            boxed(b"mdat", b"picture"),
            boxed(b"mpvd", VIDEO),
        ]
        .concat();
        assert_eq!(video_of(&heic).as_deref(), Some(VIDEO));
        assert_eq!(video_of(&heic[..heic.len() - 3]), None);
        assert_eq!(video_of(b""), None);
    }

    /// An iPhone's notes with these names in them.
    pub(crate) fn apple_note(burst: &str, live: &str) -> Vec<u8> {
        let mut n = b"Apple iOS\0\0\x01MM".to_vec();
        n.extend(2u16.to_be_bytes());
        let mut at = 16 + 24;
        for (tag, t) in [(11u16, burst), (17, live)] {
            n.extend(tag.to_be_bytes());
            n.extend(2u16.to_be_bytes());
            n.extend((t.len() as u32 + 1).to_be_bytes());
            n.extend((at as u32).to_be_bytes());
            at += t.len() + 1;
        }
        for t in [burst, live] {
            n.extend(t.as_bytes());
            n.push(0);
        }
        n
    }

    #[test]
    fn apple_s_names() {
        let n = apple_note("burst-1", "live-1");
        let (b, l) = apple(&n);
        assert_eq!(b.as_deref(), Some("burst-1"));
        assert_eq!(l.as_deref(), Some("live-1"));
        for cut in 0..n.len() {
            let _ = apple(&n[..cut]);
        }
        assert_eq!(apple(b"Nikon"), (None, None));
    }
}
