// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why a photo or a video in HEVC couldn't be opened. On Windows only: there Photos brings no decoder for it and hands it to Windows' own
//! (packaging/windows-libs/hevc/mfdec_hevc.c, for HEIC photos and for videos), and that one says which of these it is. On Linux the
//! system's own libraries never say any of them.

use drivedeck_core::tr;
use std::cell::Cell;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// Windows has no decoder for it yet: it can be got from Microsoft's Store.
    Missing,
    /// Windows has one that gave up, and the file is of a kind Microsoft doesn't say it takes. Only then is it Windows' doing.
    Refused,
    /// It went wrong, though Microsoft says it takes this kind: a damaged file, or a fault of ours.
    Failed,
}

/// What a line of the libraries' says of it, if it's about this at all.
pub fn of(line: &str) -> Option<Why> {
    [
        ("HEVC-MISSING:", Why::Missing),
        ("HEVC-REFUSED:", Why::Refused),
        ("HEVC-FAILED:", Why::Failed),
    ]
    .into_iter()
    .find_map(|(word, why)| line.contains(word).then_some(why))
}

thread_local! {
    static LAST: Cell<Option<Why>> = const { Cell::new(None) };
}

/// Kept for whoever asked for the photo, on the thread it was read on.
pub fn note(why: Option<Why>) {
    LAST.set(why);
}

/// Why the last photo that was read on this thread couldn't be.
pub fn last() -> Option<Why> {
    LAST.get()
}

/// What to say when it isn't that something is missing. Windows is only named as the cause when it was.
pub fn words(why: Why, video: bool) -> Option<String> {
    match (why, video) {
        (Why::Missing, _) => None,
        (Why::Refused, false) => Some(tr!(
            "Windows doesn't support this kind of HEIC photo. That's a limit of Windows' own decoder, not a fault in Photos. The file is as it was."
        )),
        (Why::Refused, true) => Some(tr!(
            "Windows doesn't support this kind of HEVC video. That's a limit of Windows' own decoder, not a fault in Photos. The file is as it was."
        )),
        (Why::Failed, _) => Some(tr!(
            "This should have opened, but it didn't. The file may be damaged. If another program opens it, it's a fault in Photos: please report it, at the end of Options."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_is_only_blamed_when_it_was_windows() {
        let said = "Decoder plugin generated an error: Unspecified: HEVC-REFUSED: Windows' decoder doesn't take this kind";
        assert_eq!(of(said), Some(Why::Refused));
        assert_eq!(
            of("HEVC-FAILED: decoding: 80004005 (4:2:0, 8 bits, 512x512)"),
            Some(Why::Failed)
        );
        assert_eq!(
            of("HEVC-MISSING: Windows has no decoder for HEVC"),
            Some(Why::Missing)
        );
        // (libheif's own words for what it can't do itself)
        assert_eq!(of("Unsupported feature: Unsupported codec"), None);
        for video in [false, true] {
            assert!(
                words(Why::Refused, video)
                    .unwrap()
                    .contains("not a fault in Photos")
            );
            let ours = words(Why::Failed, video).unwrap();
            assert!(!ours.contains("Windows") && ours.contains("report it"));
            assert!(
                words(Why::Missing, video).is_none(),
                "there's help for that"
            );
        }
    }
}

/// With the libraries that Photos brings along, and whatever this Windows has: on a PC with HEVC Video Extensions they have to open, and
/// on one without it has to say so. (`tools/windows/test.sh hevc`; the samples are made up, red on the left and blue on the right.)
#[cfg(all(test, windows))]
mod on_windows {
    use super::super::{heif, mpv, thumbs};
    use super::*;
    use crate::need::{self, Kind};
    use std::path::{Path, PathBuf};

    const VIDEO: &[u8] = include_bytes!("samples/t.hevc.mp4");
    /// Twice as many colours as Microsoft says its decoder takes (4:2:2).
    const VIDEO_422: &[u8] = include_bytes!("samples/t-422.hevc.mp4");
    const PHOTO_422: &[u8] = include_bytes!("samples/t-422.heic");

    fn there(d: &Path, name: &str, what: &[u8]) -> Option<PathBuf> {
        if !heif::there() || !mpv::there() {
            eprintln!("no libraries here: not tested");
            return None;
        }
        let f = d.join(name);
        std::fs::write(&f, what).unwrap();
        Some(f)
    }

    #[test]
    fn photos_and_videos_open_or_say_what_is_missing() {
        let d = tempfile::tempdir().unwrap();
        let Some(photo) = there(d.path(), "a.heic", include_bytes!("samples/t.heic")) else {
            return;
        };
        let video = there(d.path(), "a.mp4", VIDEO).unwrap();
        assert_eq!(need::works(Kind::Heic), need::works(Kind::Hevc));
        if need::works(Kind::Heic) {
            assert_eq!(thumbs::decode(&photo).unwrap().width(), 64);
            let img = mpv::still(&video, 512).expect("a picture of the video");
            assert_eq!(img.dimensions(), (128, 128));
            let (l, r) = (img.get_pixel(20, 60).0, img.get_pixel(110, 60).0);
            assert!(
                l[0] > 200 && l[2] < 60 && r[2] > 200 && r[0] < 60,
                "{l:?} {r:?}"
            );
            return;
        }
        eprintln!("this Windows has no decoder for HEVC");
        assert!(thumbs::decode(&photo).is_none());
        assert_eq!(last(), Some(Why::Missing));
        assert_eq!(mpv::still(&video, 512), Err(mpv::NoStill::NotNow));
        let h = need::help(Kind::Heic);
        assert!(h.command.is_empty() && (!h.store || h.text.contains("$0.99")));
    }

    #[test]
    fn a_kind_that_windows_doesnt_take_is_told_from_a_damaged_one() {
        let d = tempfile::tempdir().unwrap();
        let Some(photo) = there(d.path(), "a.heic", PHOTO_422) else {
            return;
        };
        let video = there(d.path(), "a.mp4", VIDEO_422).unwrap();
        if !need::works(Kind::Heic) {
            eprintln!("this Windows has no decoder for HEVC: not tested");
            return;
        }
        // (a newer one, or the graphics card, may take it after all)
        if thumbs::decode(&photo).is_none() {
            assert_eq!(last(), Some(Why::Refused));
            assert!(thumbs::why_not(&photo).contains("Windows"));
            assert_eq!(need::kind(&photo), Some(Kind::Heic));
        }
        if let Err(e) = mpv::still(&video, 512) {
            assert_eq!(e, mpv::NoStill::NotNow, "it isn't called broken");
        }
        // a photo that's cut off in the middle isn't Windows' doing
        let whole = include_bytes!("samples/t.heic");
        let mut bad = whole.to_vec();
        for b in &mut bad[whole.len() - 24..] {
            *b = 0xff;
        }
        std::fs::write(&photo, bad).unwrap();
        if thumbs::decode(&photo).is_none() {
            assert_ne!(last(), Some(Why::Refused));
        }
    }

    /// One that plays isn't told what's wrong with another, which is only looked at for its picture.
    #[test]
    fn a_video_only_hears_about_itself() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};
        let d = tempfile::tempdir().unwrap();
        let Some(other) = there(d.path(), "b.mp4", VIDEO_422) else {
            return;
        };
        // (the first one there is: FFmpeg's own lines go to that one)
        let first = mpv::Mpv::new(&[("ao", "null"), ("vo", "null")]).unwrap();
        let (stop, heard) = (Arc::new(AtomicBool::new(false)), Arc::new(Mutex::new(0)));
        let (player, end, count) = (first.clone(), stop.clone(), heard.clone());
        let ear = std::thread::spawn(move || {
            player.listen(end, |e| {
                if matches!(e, mpv::Event::Hevc(_)) {
                    *count.lock().unwrap() += 1;
                }
            });
        });
        let it = mpv::still(&other, 512);
        std::thread::sleep(std::time::Duration::from_millis(200));
        stop.store(true, Ordering::Release);
        first.wake();
        ear.join().unwrap();
        assert!(it.is_ok() || it == Err(mpv::NoStill::NotNow), "{it:?}");
        assert_eq!(*heard.lock().unwrap(), 0);
    }

    /// Every photo of a folder, with what came of it and how long it took, for a real PC: DDP_PHOTOS=C:\… and `--ignored --nocapture`.
    #[test]
    #[ignore = "needs a folder of photos"]
    fn a_folder_of_photos() {
        let folder = std::env::var_os("DDP_PHOTOS").expect("DDP_PHOTOS");
        for f in std::fs::read_dir(folder).unwrap().flatten() {
            let f = f.path();
            if need::kind(&f) != Some(Kind::Heic) {
                continue;
            }
            let before = std::fs::read(&f).unwrap();
            let from = std::time::Instant::now();
            let size = thumbs::decode(&f).map(|i| (i.width(), i.height()));
            let (took, why) = (from.elapsed(), last());
            let light = heif::with_gain_map(&f).is_some();
            println!(
                "{:?}: {size:?} {why:?}, {took:.1?}, light: {light}",
                f.file_name()
            );
            assert!(before == std::fs::read(&f).unwrap(), "never changed");
        }
    }
}
