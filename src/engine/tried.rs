// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Which file was being opened when Photos ended all at once. A library that's loaded (mpv's, and what it uses itself) can end the
//! whole app over one file, and nothing here can catch that. The same file would be next again at every start. So there's a note of
//! each while it's open. One that's still there afterwards is of a file that may have ended Photos. Once can be chance: the
//! computer went off, or it was another file's fault. After the second time it's left alone until it changes, or until there's another
//! version of Photos.

use sha2::{Digest, Sha256};
use std::fs::{File, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

pub struct Notes {
    dir: PathBuf,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    open: Vec<PathBuf>,
    closing: bool,
}

/// The file is open. The note goes when this does.
pub struct Trying<'a> {
    notes: &'a Notes,
    /// (None: nowhere to keep it, or it's open elsewhere too, where there's a note already)
    note: Option<(PathBuf, File)>,
}

impl Notes {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            now: Mutex::default(),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Before a file is opened. None: it ended Photos twice, or Photos is closing.
    pub fn begin(&self, file: &Path) -> Option<Trying<'_>> {
        let mut now = self.now();
        if now.closing {
            return None;
        }
        let at = self.dir.join(name(file));
        let without = Some(Trying {
            notes: self,
            note: None,
        });
        let _ = std::fs::create_dir_all(&self.dir);
        let how = File::options()
            .read(true)
            .write(true)
            .truncate(false)
            .create(true)
            .open(&at);
        let Ok(mut note) = how else {
            return without;
        };
        // (whoever has it open holds it, and the system lets go of it however that one ends)
        match note.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock | TryLockError::Error(_)) => return without,
        }
        // (a line for each time; reading them leads to the end, where the next one goes)
        let mut before = String::new();
        let _ = note.read_to_string(&mut before);
        if before.lines().count() > 1 {
            crate::note!(
                "Photos ended twice while this was open, so it's left alone: {}",
                crate::log::own(file.display())
            );
            return None;
        }
        // (for whoever looks for the one that did it)
        let _ = writeln!(note, "{}", file.display().to_string().replace('\n', " "));
        now.open.push(at.clone());
        Some(Trying {
            notes: self,
            note: Some((at, note)),
        })
    }

    /// Photos is closing as it should: what's still open didn't end it.
    pub fn leave(&self) {
        let mut now = self.now();
        now.closing = true;
        for note in now.open.drain(..) {
            let _ = std::fs::remove_file(note);
        }
    }
}

impl Drop for Trying<'_> {
    fn drop(&mut self) {
        let Some((at, note)) = self.note.take() else {
            return;
        };
        let mut now = self.notes.now();
        now.open.retain(|p| *p != at);
        // (emptied first: somebody may be about to look into it)
        let _ = note.set_len(0);
        let _ = std::fs::remove_file(at);
    }
}

/// Another one for a file that changed, and for each version of Photos.
fn name(file: &Path) -> String {
    let about = std::fs::metadata(file).ok();
    let changed = about.as_ref().and_then(|m| m.modified().ok());
    let mut h = Sha256::new();
    h.update(env!("CARGO_PKG_VERSION"));
    h.update(format!("\0{changed:?}\0{:?}\0", about.map(|m| m.len())));
    h.update(file.as_os_str().as_encoded_bytes());
    format!("{:x}", h.finalize())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// What a crash leaves: another process opens `file`, and ends in the middle of it.
    pub(crate) fn crash_over(notes: &Path, file: &Path) {
        let end = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "engine::tried::tests::ends_in_the_middle"])
            .env("DDP_TEST_NOTES", notes)
            .env("DDP_TEST_FILE", file)
            .output()
            .unwrap();
        assert!(!end.status.success(), "it was to crash");
    }

    /// (only does something when `crash_over` starts it)
    #[test]
    fn ends_in_the_middle() {
        let var = |n| std::env::var_os(n).map(PathBuf::from);
        if let (Some(notes), Some(file)) = (var("DDP_TEST_NOTES"), var("DDP_TEST_FILE")) {
            let notes = Notes::new(notes);
            let _open = notes.begin(&file);
            std::process::abort();
        }
    }

    fn two(d: &Path) -> (Notes, PathBuf, PathBuf) {
        let (a, b) = (d.join("a.mp4"), d.join("b.mp4"));
        std::fs::write(&a, "one").unwrap();
        std::fs::write(&b, "two").unwrap();
        (Notes::new(d.join("notes")), a, b)
    }

    #[test]
    fn a_file_that_ended_photos_is_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let (notes, a, b) = two(d.path());
        // (once: it could have been the computer going off. It went well then: that's forgotten)
        crash_over(&notes.dir, &a);
        assert!(notes.begin(&a).is_some(), "tried once more");
        crash_over(&notes.dir, &a);
        crash_over(&notes.dir, &a);
        assert!(notes.begin(&a).is_none(), "it ended Photos twice");
        assert!(notes.begin(&a).is_none(), "still so the next time");
        assert!(notes.begin(&b).is_some(), "the others are fine");
        std::fs::write(&a, "another film").unwrap();
        assert!(notes.begin(&a).is_some(), "it changed: tried again");
    }

    #[test]
    fn one_that_went_well_is_opened_again() {
        let d = tempfile::tempdir().unwrap();
        let (notes, a, _) = two(d.path());
        drop(notes.begin(&a).expect("the first time"));
        assert!(notes.begin(&a).is_some());
        let left = std::fs::read_dir(&notes.dir).map_or(0, |d| d.count());
        assert_eq!(left, 0, "no notes left");
    }

    #[test]
    fn one_thats_open_elsewhere_ended_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (notes, a, _) = two(d.path());
        let first = notes.begin(&a);
        assert!(notes.begin(&a).is_some(), "in this window");
        let other = Notes::new(notes.dir.clone());
        assert!(other.begin(&a).is_some(), "in another");
        drop(first);
        assert!(notes.begin(&a).is_some());
    }

    #[test]
    fn closing_in_the_middle_is_no_crash() {
        let d = tempfile::tempdir().unwrap();
        let (notes, a, b) = two(d.path());
        // (what's open when the app ends is never put away)
        std::mem::forget(notes.begin(&a));
        notes.leave();
        assert!(notes.begin(&b).is_none(), "nothing new while it closes");
        let left = std::fs::read_dir(&notes.dir).map_or(0, |d| d.count());
        assert_eq!(left, 0, "no notes left");
    }

    #[test]
    fn without_a_place_for_notes_files_still_open() {
        let d = tempfile::tempdir().unwrap();
        let (_, a, _) = two(d.path());
        assert!(Notes::new(a.join("no folder")).begin(&a).is_some());
    }
}
