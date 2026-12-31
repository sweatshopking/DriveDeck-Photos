// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The clipboard on Windows. (What's dropped on the window comes with its events.)

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use super::Content;

/// How often something was copied: a picture that's only ready after something newer was copied
/// doesn't take its place.
static COPIED: AtomicU64 = AtomicU64::new(0);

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
        let me = COPIED.fetch_add(1, Ordering::SeqCst) + 1;
        std::thread::spawn(move || put(what, || COPIED.load(Ordering::SeqCst) == me));
    }
}

/// Another program may have it just then: tried for a while.
fn patiently<T>(mut what: impl FnMut() -> Result<T, arboard::Error>) -> Option<T> {
    for _ in 0..20 {
        match what() {
            Ok(t) => return Some(t),
            Err(arboard::Error::ContentNotAvailable) => return None,
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    None
}

fn files() -> Option<Vec<PathBuf>> {
    patiently(|| arboard::Clipboard::new()?.get().file_list())
}

/// `newest`: nothing else was copied since.
fn put(what: Content, newest: impl Fn() -> bool) -> Option<()> {
    match what {
        Content::Text(t) => patiently(|| arboard::Clipboard::new()?.set_text(t.as_str())),
        Content::Files(f) => {
            let f: Vec<PathBuf> = f.iter().map(|f| crate::storage::real(f)).collect();
            patiently(|| arboard::Clipboard::new()?.set().file_list(&f))
        }
        Content::Picture(later) => {
            let png = later.get()?;
            let img = image::load_from_memory(&png).ok()?.into_rgba8();
            if !newest() {
                return None;
            }
            let (width, height) = (img.width() as usize, img.height() as usize);
            let bytes = std::borrow::Cow::Borrowed(img.as_raw().as_slice());
            patiently(|| {
                arboard::Clipboard::new()?.set_image(arboard::ImageData {
                    width,
                    height,
                    bytes: bytes.clone(),
                })
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the clipboard of whoever runs it, so only when it's asked for:
    /// `tools/windows/test.sh what_is_copied -- --ignored`.
    #[test]
    #[ignore = "uses the clipboard"]
    fn what_is_copied_can_be_pasted() {
        let newest = || true;
        put(Content::Text("Zoë 日本".into()), newest).unwrap();
        let text = patiently(|| arboard::Clipboard::new()?.get_text()).unwrap();
        assert_eq!(text, "Zoë 日本");
        assert!(files().is_none(), "it's text");

        let d = tempfile::tempdir().unwrap();
        let some: Vec<PathBuf> = ["a.jpg", "Zoë 日本.jpg"].map(|n| d.path().join(n)).into();
        for f in &some {
            std::fs::write(f, b"x").unwrap();
        }
        put(Content::Files(some.clone()), newest).unwrap();
        let real: Vec<PathBuf> = some.iter().map(|f| crate::storage::real(f)).collect();
        assert_eq!(files().unwrap(), real);

        let img = image::RgbImage::from_fn(300, 200, |x, _| image::Rgb([(x % 256) as u8, 7, 9]));
        let mut png = std::io::Cursor::new(Vec::new());
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let later = std::sync::Arc::new(super::super::Later::default());
        later.set(Some(png.into_inner()));
        // (something else was copied while it was made ready: that stays)
        assert!(put(Content::Picture(later.clone()), || false).is_none());
        assert_eq!(files().unwrap(), real);
        put(Content::Picture(later), newest).unwrap();
        let back = patiently(|| arboard::Clipboard::new()?.get_image()).unwrap();
        assert_eq!((back.width, back.height), (300, 200));
        assert_eq!(back.bytes[4 * 299..4 * 300], [43, 7, 9, 255]);
        put(Content::Text(String::new()), newest);
    }
}
