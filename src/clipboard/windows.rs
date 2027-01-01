// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The clipboard on Windows. (What's dropped on the window comes with its events.)
//!
//! What was copied last is what's there in the end, whoever copied it: each copy only takes its place when nothing newer came in
//! between, here or in another program. Windows counts every change of the clipboard, and that's asked while it's held open, so that
//! nobody can come in between the question and the answer.

use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use windows_sys::Win32::Foundation::{GlobalFree, HGLOBAL, POINT};
use windows_sys::Win32::Graphics::Gdi::{BI_BITFIELDS, BITMAPV5HEADER, LCS_GM_IMAGES};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_DIBV5, CF_HDROP, CF_UNICODETEXT};
use windows_sys::Win32::UI::Shell::DROPFILES;

use super::{Content, Went};

/// How often something was copied here, and how often it got onto the clipboard.
static COPIED: AtomicU64 = AtomicU64::new(0);
static PLACED: AtomicU64 = AtomicU64::new(0);
/// Held by the one that's putting something there; what Windows' count was after the last one that did.
static TURN: Mutex<u32> = Mutex::new(0);

pub struct Clipboard {
    files: (Sender<Vec<PathBuf>>, Receiver<Vec<PathBuf>>),
}

impl Clipboard {
    pub fn new(_: &slint::Window) -> Option<Self> {
        Some(Self { files: channel() })
    }

    pub fn tend(&mut self) {}

    /// Files that `paste` asked for.
    pub fn came(&mut self) -> Option<Vec<PathBuf>> {
        self.files.1.try_recv().ok()
    }

    /// Asks for the files that were copied, if it's files. (On a thread of its own: another program may
    /// hold the clipboard, or take its time to say what's in it.)
    pub fn paste(&mut self) {
        let to = self.files.0.clone();
        std::thread::spawn(move || {
            if let Some(files) = files().filter(|f| !f.is_empty()) {
                let _ = to.send(files);
            }
        });
    }

    pub fn copy(&mut self, what: Content) {
        let now = Moment::now();
        std::thread::spawn(move || put(what, now));
    }
}

/// When something was copied: what was there then, here and in Windows' count.
#[derive(Clone, Copy)]
struct Moment {
    me: u64,
    placed: u64,
    count: u32,
}

impl Moment {
    fn now() -> Self {
        Self {
            me: COPIED.fetch_add(1, Ordering::SeqCst) + 1,
            placed: PLACED.load(Ordering::SeqCst),
            count: count(),
        }
    }

    fn newest(self) -> bool {
        COPIED.load(Ordering::SeqCst) == self.me
    }
}

fn count() -> u32 {
    // SAFETY: it only answers
    unsafe { GetClipboardSequenceNumber() }
}

fn files() -> Option<Vec<PathBuf>> {
    // (another program may have it just then: tried for a while)
    for _ in 0..20 {
        match arboard::Clipboard::new().and_then(|mut c| c.get().file_list()) {
            Ok(f) => return Some(f),
            Err(arboard::Error::ContentNotAvailable) => return None,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    None
}

fn put(what: Content, then: Moment) -> Went {
    match what {
        Content::Text(t) => place(text(&t), then),
        Content::Files(f) => place(list(&f), then),
        Content::Picture(later) => {
            let went = match later.get() {
                Some(png) => place(picture(&png), then),
                None => Went::Failed,
            };
            later.say(went);
            went
        }
    }
}

/// Memory as the clipboard takes it.
struct Block(HGLOBAL);

impl Drop for Block {
    fn drop(&mut self) {
        // SAFETY: it's still ours: what Windows took is forgotten (`place`)
        unsafe { GlobalFree(self.0) };
    }
}

impl Block {
    /// `fill` writes all of it. None: there isn't that much memory, or it couldn't be filled.
    fn of(size: usize, fill: impl FnOnce(&mut [u8]) -> Option<()>) -> Option<Self> {
        // SAFETY: as much as was asked for, held in place while it's written, and by nobody else
        unsafe {
            let b = GlobalAlloc(GMEM_MOVEABLE, size);
            if b.is_null() {
                return None;
            }
            let b = Self(b);
            let at = GlobalLock(b.0).cast::<u8>();
            if at.is_null() {
                return None;
            }
            at.write_bytes(0, size);
            let filled = fill(std::slice::from_raw_parts_mut(at, size));
            GlobalUnlock(b.0);
            filled.map(|()| b)
        }
    }

    fn with(bytes: &[u8]) -> Option<Self> {
        Self::of(bytes.len(), |to| {
            to.copy_from_slice(bytes);
            Some(())
        })
    }
}

/// One thing in the ways that other programs ask for it, the best first.
type Ways = Vec<(u32, Block)>;

fn bytes(wide: &[u16]) -> Vec<u8> {
    wide.iter().flat_map(|c| c.to_le_bytes()).collect()
}

fn text(t: &str) -> Option<Ways> {
    let wide: Vec<u16> = t.encode_utf16().chain([0]).collect();
    Some(vec![(CF_UNICODETEXT.into(), Block::with(&bytes(&wide))?)])
}

fn list(files: &[PathBuf]) -> Option<Ways> {
    let mut wide: Vec<u16> = Vec::new();
    for f in files.iter().filter(|f| f.exists()) {
        wide.extend(crate::storage::real(f).as_os_str().encode_wide());
        wide.push(0);
    }
    if wide.is_empty() {
        return None;
    }
    wide.push(0);
    let head = DROPFILES {
        pFiles: size_of::<DROPFILES>() as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: 0,
        fWide: 1,
    };
    let names = bytes(&wide);
    let block = Block::of(size_of::<DROPFILES>() + names.len(), |to| {
        let (h, n) = to.split_at_mut(size_of::<DROPFILES>());
        // SAFETY: plain numbers, and just as much room as they take
        unsafe { h.as_mut_ptr().cast::<DROPFILES>().write_unaligned(head) };
        n.copy_from_slice(&names);
        Some(())
    })?;
    Some(vec![(CF_HDROP.into(), block)])
}

/// As PNG, and as the kind of picture every older program takes. The pixels go over row by row: there's never a second copy of them all,
/// and no limit but the memory there is.
fn picture(png: &[u8]) -> Option<Ways> {
    let name: Vec<u16> = "PNG\0".encode_utf16().collect();
    // SAFETY: a text that ends in a zero
    let kind = unsafe { RegisterClipboardFormatW(name.as_ptr()) };
    if kind == 0 {
        return None;
    }
    let most = png::Limits { bytes: usize::MAX };
    let mut from = png::Decoder::new_with_limits(std::io::Cursor::new(png), most)
        .read_info()
        .ok()?;
    let (w, h) = (from.info().width as usize, from.info().height as usize);
    let each = match from.output_color_type() {
        (png::ColorType::Rgb, png::BitDepth::Eight) => 3,
        (png::ColorType::Rgba, png::BitDepth::Eight) => 4,
        _ => return None,
    };
    let size = w.checked_mul(4)?.checked_mul(h)?;
    let head = BITMAPV5HEADER {
        bV5Size: size_of::<BITMAPV5HEADER>() as u32,
        bV5Width: i32::try_from(w).ok()?,
        // (the last row first: Word takes no other)
        bV5Height: i32::try_from(h).ok()?,
        bV5Planes: 1,
        bV5BitCount: 32,
        bV5Compression: BI_BITFIELDS,
        bV5SizeImage: u32::try_from(size).ok()?,
        bV5RedMask: 0x00ff_0000,
        bV5GreenMask: 0x0000_ff00,
        bV5BlueMask: 0x0000_00ff,
        bV5AlphaMask: 0xff00_0000,
        // ("sRGB")
        bV5CSType: 0x7352_4742,
        bV5Intent: LCS_GM_IMAGES as u32,
        // SAFETY: plain numbers, for which 0 is fine
        ..unsafe { std::mem::zeroed() }
    };
    let pixels = Block::of(size_of::<BITMAPV5HEADER>() + size, |to| {
        let (start, rows) = to.split_at_mut(size_of::<BITMAPV5HEADER>());
        // SAFETY: as in `list`
        unsafe {
            start
                .as_mut_ptr()
                .cast::<BITMAPV5HEADER>()
                .write_unaligned(head)
        };
        for to in rows.chunks_exact_mut(w * 4).rev() {
            let row = from.next_row().ok()??;
            for (p, to) in row.data().chunks_exact(each).zip(to.as_chunks_mut::<4>().0) {
                *to = [p[2], p[1], p[0], *p.get(3).unwrap_or(&255)];
            }
        }
        Some(())
    })?;
    Some(vec![(kind, Block::with(png)?), (CF_DIBV5.into(), pixels)])
}

/// Puts it there, unless something newer was copied since `then`.
fn place(what: Option<Ways>, then: Moment) -> Went {
    // (one after the other: what was copied before may still be on its way)
    let mut last = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    if !then.newest() {
        return Went::Newer;
    }
    let Some(what) = what else {
        return Went::Failed;
    };
    // (what Photos itself put there since was copied before this)
    let ours = PLACED.load(Ordering::SeqCst) != then.placed;
    let before = if ours { *last } else { then.count };
    // (another program may have it just then: tried for a while)
    for _ in 0..40 {
        if !then.newest() {
            return Went::Newer;
        }
        // SAFETY: it's closed again, by the thread that opened it; Windows owns what it took, and the rest stays ours
        unsafe {
            if OpenClipboard(std::ptr::null_mut()) == 0 {
                std::thread::sleep(Duration::from_millis(25));
                continue;
            }
            if count() != before {
                CloseClipboard();
                return Went::Replaced;
            }
            let mut all = EmptyClipboard() != 0;
            for (kind, block) in what {
                all = all && !SetClipboardData(kind, block.0).is_null();
                if all {
                    std::mem::forget(block);
                }
            }
            CloseClipboard();
            PLACED.fetch_add(1, Ordering::SeqCst);
            *last = count();
            return if all { Went::Copied } else { Went::Failed };
        }
    }
    Went::Failed
}

#[cfg(test)]
mod tests {
    use super::super::Later;
    use super::*;
    use std::sync::Arc;
    use windows_sys::Win32::UI::WindowsAndMessaging::CreateWindowExW;

    /// There's one clipboard for all of them, and it's that of whoever runs them. So only when it's asked for:
    /// `tools/windows/test.sh clipboard -- --ignored`.
    static ONE: Mutex<()> = Mutex::new(());

    fn mine() -> std::sync::MutexGuard<'static, ()> {
        ONE.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn pasted() -> String {
        arboard::Clipboard::new().unwrap().get_text().unwrap()
    }

    /// As another program does it.
    fn elsewhere(t: &str) {
        arboard::Clipboard::new().unwrap().set_text(t).unwrap();
    }

    fn png(w: u32, h: u32) -> Arc<Later> {
        use image::ImageEncoder;
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        let img = image::RgbImage::from_fn(w, h, |x, y| {
            image::Rgb([(x % 256) as u8, (y % 256) as u8, 9])
        });
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub)
            .write_image(&img, w, h, image::ExtendedColorType::Rgb8)
            .unwrap();
        let later = Arc::new(Later::default());
        later.set(Some(out));
        later
    }

    #[test]
    #[ignore = "uses the clipboard"]
    fn what_is_copied_can_be_pasted() {
        let _mine = mine();
        assert_eq!(
            put(Content::Text("Zoë 日本".into()), Moment::now()),
            Went::Copied
        );
        assert_eq!(pasted(), "Zoë 日本");
        assert!(files().is_none(), "it's text");

        let later = png(300, 200);
        assert_eq!(
            put(Content::Picture(later.clone()), Moment::now()),
            Went::Copied
        );
        assert_eq!(later.went(), Went::Copied);
        let back = arboard::Clipboard::new().unwrap().get_image().unwrap();
        assert_eq!((back.width, back.height), (300, 200));
        assert_eq!(back.bytes[4 * 299..4 * 300], [43, 0, 9, 255]);

        let d = tempfile::tempdir().unwrap();
        let some: Vec<PathBuf> = ["a.jpg", "Zoë 日本.jpg"].map(|n| d.path().join(n)).into();
        for f in &some {
            std::fs::write(f, b"x").unwrap();
        }
        assert_eq!(
            put(Content::Files(some.clone()), Moment::now()),
            Went::Copied
        );
        let real: Vec<PathBuf> = some.iter().map(|f| crate::storage::real(f)).collect();
        assert_eq!(files().unwrap(), real);
        // (a program that prefers pictures doesn't get the one from before)
        assert!(arboard::Clipboard::new().unwrap().get_image().is_err());
        put(Content::Text(String::new()), Moment::now());
    }

    /// The same picture for the programs that don't take PNG.
    #[test]
    fn the_plain_picture_has_every_pixel_in_its_place() {
        let (w, h) = (3usize, 2usize);
        let ways = picture(&png(3, 2).get().unwrap()).unwrap();
        let (kind, b) = &ways[1];
        assert_eq!(*kind, u32::from(CF_DIBV5));
        // SAFETY: it's as long as its head and its pixels, and nobody else has it
        let all = unsafe {
            let at = GlobalLock(b.0).cast::<u8>();
            let all = std::slice::from_raw_parts(at, size_of::<BITMAPV5HEADER>() + w * h * 4);
            let all = all.to_vec();
            GlobalUnlock(b.0);
            all
        };
        let n = |at: usize| u32::from_le_bytes(all[at..at + 4].try_into().unwrap());
        assert_eq!((n(0), n(4), n(8), n(20)), (124, 3, 2, 24));
        // (the last row first, and blue before red)
        assert_eq!(all[124..132], [9, 1, 0, 255, 9, 1, 1, 255]);
        assert_eq!(all[124 + 12..124 + 16], [9, 0, 0, 255]);
        assert!(picture(b"no picture").is_none());
    }

    #[test]
    #[ignore = "uses the clipboard"]
    fn what_was_copied_later_stays() {
        let _mine = mine();
        // in another program, while a picture was made ready
        let then = Moment::now();
        elsewhere("theirs");
        let later = png(30, 20);
        put(Content::Picture(later.clone()), then);
        assert_eq!(later.went(), Went::Replaced);
        assert_eq!(pasted(), "theirs");
        // here: the older one comes too late
        let (first, second) = (Moment::now(), Moment::now());
        assert_eq!(put(Content::Text("second".into()), second), Went::Copied);
        assert_eq!(put(Content::Text("first".into()), first), Went::Newer);
        assert_eq!(pasted(), "second");
        // what Photos itself was just putting there when the next one was copied isn't in its way
        let (placed, count) = (PLACED.load(Ordering::SeqCst), count());
        assert_eq!(
            put(Content::Text("third".into()), Moment::now()),
            Went::Copied
        );
        let fourth = Moment {
            placed,
            count,
            ..Moment::now()
        };
        assert_eq!(put(Content::Text("fourth".into()), fourth), Went::Copied);
        assert_eq!(pasted(), "fourth");
        put(Content::Text(String::new()), Moment::now());
    }

    #[test]
    #[ignore = "uses the clipboard"]
    fn a_picture_that_isnt_taken_isnt_called_copied() {
        let _mine = mine();
        elsewhere("before");
        let later = Arc::new(Later::default());
        later.set(Some(b"no picture".to_vec()));
        put(Content::Picture(later.clone()), Moment::now());
        assert_eq!(later.went(), Went::Failed);
        assert_eq!(pasted(), "before", "and what was there is still there");
        // (another program holds it all the time: this one again, as `holds_it`)
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["clipboard::windows::tests::holds_it", "--exact"])
            .args(["--ignored", "--nocapture"])
            .env("DDP_HOLDS_IT", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let said = std::io::BufReader::new(other.stdout.take().unwrap());
        let mut said = std::io::BufRead::lines(said).map_while(Result::ok);
        assert!(said.any(|l| l.contains("it's held")));
        let later = png(30, 20);
        put(Content::Picture(later.clone()), Moment::now());
        assert_eq!(later.went(), Went::Failed);
        drop(other.stdin.take());
        other.wait().unwrap();
    }

    /// Not a test of its own: the other program in the one above.
    #[test]
    #[ignore = "only for the test above"]
    fn holds_it() {
        if std::env::var_os("DDP_HOLDS_IT").is_none() {
            return;
        }
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let (none, name) = (std::ptr::null_mut(), class.as_ptr());
        // SAFETY: a window that's never shown, and the clipboard is closed again by the same thread
        unsafe {
            let w = CreateWindowExW(
                0,
                name,
                name,
                0,
                0,
                0,
                1,
                1,
                none,
                none,
                none,
                std::ptr::null(),
            );
            assert!(!w.is_null() && OpenClipboard(w) != 0);
            println!("\nit's held");
            let _ = std::io::read_to_string(std::io::stdin());
            CloseClipboard();
        }
    }

    /// 200 megapixels, as the largest phones take them.
    #[test]
    #[ignore = "uses the clipboard, and 2 GB of memory"]
    fn a_very_large_picture_is_copied_too() {
        let _mine = mine();
        let later = png(16_320, 12_240);
        put(Content::Picture(later.clone()), Moment::now());
        assert_eq!(later.went(), Went::Copied);
        put(Content::Text(String::new()), Moment::now());
    }
}
