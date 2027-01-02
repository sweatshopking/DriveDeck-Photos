// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What came from iCloud already. icloudpd fetches whatever isn't there under its own name and size: one
//! that was deleted in Photos would come back, and one that was edited would come a second time. So it
//! copies into a folder of Photos' own. From there each photo goes to where the person wants them, and an
//! empty file of the same name and size stays in its place, which takes no room on the drive.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::Result;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::Known;
use crate::storage::files;

/// The date that says a file is only a place kept (one day in 1973, to the second).
const KEPT: Duration = Duration::from_secs(123_456_789);

/// The folder icloudpd copies into, for this account and where its photos go.
pub fn folder(k: &Known) -> PathBuf {
    let which = format!("{}\0{}", k.who, k.folder.to_string_lossy());
    let name: String = Sha256::digest(which.as_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    drivedeck_core::core::data_home()
        .join("drivedeck-photos/icloud")
        .join(name)
}

fn all_in(dir: &Path) -> impl Iterator<Item = (PathBuf, std::fs::Metadata)> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| Some((e.path().to_path_buf(), e.metadata().ok()?)))
}

fn only_kept(m: &std::fs::Metadata) -> bool {
    m.modified().is_ok_and(|t| {
        t.duration_since(UNIX_EPOCH)
            .is_ok_and(|t| t.as_secs() == KEPT.as_secs())
    })
}

/// A file as long as another, with nothing in it: it takes no room.
fn hold(at: &Path, long: u64) -> Result<()> {
    let f = std::fs::File::create(at)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::IO::DeviceIoControl;
        use windows_sys::Win32::System::Ioctl::FSCTL_SET_SPARSE;
        let (none, mut n) = (std::ptr::null(), 0);
        let out = std::ptr::null_mut();
        // SAFETY: an open file, and nothing goes in or out but the count
        let ok = unsafe {
            DeviceIoControl(
                f.as_raw_handle(),
                FSCTL_SET_SPARSE,
                none,
                0,
                out,
                0,
                &mut n,
                std::ptr::null_mut(),
            )
        };
        // (without that it would take as much room as the photo)
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
    }
    f.set_len(long)?;
    f.set_modified(SystemTime::UNIX_EPOCH + KEPT)
}

/// Brings one photo to where it goes, and keeps its place here.
fn bring(here: &Path, rel: &Path, to: &Path, long: u64) -> Result<()> {
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(std::io::ErrorKind::InvalidInput)?;
    let dir = to.join(rel.parent().unwrap_or(Path::new("")));
    std::fs::create_dir_all(&dir)?;
    // (made first: then it's only given its name)
    let held = here.with_file_name(format!(".~{}.held", std::process::id()));
    let holds = hold(&held, long);
    let done = (|| {
        // (the very same one is there: copied by a Photos that didn't keep places yet)
        if files::same_content(here, &dir.join(name)).unwrap_or(false) {
            return std::fs::remove_file(here);
        }
        files::place(here, &dir, name).map(|_| ())
    })();
    match (done, holds) {
        (Ok(()), Ok(())) => std::fs::rename(&held, here),
        // (it's brought, and that's what counts; it may come once more)
        (Ok(()), Err(e)) => {
            let _ = std::fs::remove_file(&held);
            crate::note!("iCloud: a photo's place couldn't be kept: {}", e.kind());
            Ok(())
        }
        (Err(e), _) => {
            let _ = std::fs::remove_file(&held);
            Err(e)
        }
    }
}

/// Brings what icloudpd has copied. While it still runs, only what was here at the last look too:
/// it gives a file its date a moment after its name.
#[derive(Default)]
pub struct Bringing {
    seen: HashSet<PathBuf>,
}

impl Bringing {
    pub fn bring(&mut self, from: &Path, to: &Path, ended: bool) -> Result<()> {
        let mut problem = Ok(());
        let mut seen = HashSet::new();
        for (file, m) in all_in(from) {
            let part = file.extension().is_some_and(|e| e == "part" || e == "held");
            if part || only_kept(&m) {
                continue;
            }
            if !ended && !self.seen.contains(&file) {
                seen.insert(file);
                continue;
            }
            let rel = file.strip_prefix(from).unwrap_or(&file).to_path_buf();
            if let Err(e) = bring(&file, &rel, to, m.len()) {
                // (it stays here, and is tried again at the next look)
                problem = Err(e);
                seen.insert(file);
            }
        }
        self.seen = seen;
        problem
    }
}

/// Connected anew with a folder that has nothing in it: everything is wanted again.
pub fn start_over(k: &Known) {
    let empty = std::fs::read_dir(&k.folder).map_or(true, |mut d| d.next().is_none());
    if !empty {
        return;
    }
    for (file, m) in all_in(&folder(k)) {
        if only_kept(&m) {
            let _ = std::fs::remove_file(file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, rel: &str, what: &[u8]) {
        let at = dir.join(rel);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, what).unwrap();
    }

    fn long(p: PathBuf) -> u64 {
        std::fs::metadata(p).unwrap().len()
    }

    #[test]
    fn whats_deleted_or_edited_doesnt_come_again() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("iCloud Photos"));
        put(&from, "2026/01/IMG_1.JPG", b"one");
        put(&from, "2026/01/IMG_2.HEIC", &[7; 300_000]);
        put(&from, "2026/02/IMG_3.JPG.part", b"ha");
        let when = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        files::set_date(&from.join("2026/01/IMG_1.JPG"), when).unwrap();
        let mut b = Bringing::default();
        // (the first look only sees them)
        b.bring(&from, &to, false).unwrap();
        assert!(!to.exists());
        b.bring(&from, &to, false).unwrap();
        let one = to.join("2026/01/IMG_1.JPG");
        assert_eq!(std::fs::read(&one).unwrap(), b"one");
        assert_eq!(one.metadata().unwrap().modified().unwrap(), when);
        assert!(!to.join("2026/02").exists(), "only half there");
        // (to icloudpd they're there still: by name and size)
        assert_eq!(long(from.join("2026/01/IMG_1.JPG")), 3);
        assert_eq!(long(from.join("2026/01/IMG_2.HEIC")), 300_000);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::MetadataExt;
            let m = std::fs::metadata(from.join("2026/01/IMG_2.HEIC")).unwrap();
            assert!(m.blocks() * 512 < 100_000, "it takes room");
        }
        // deleted and edited: nothing of it is undone
        std::fs::remove_file(to.join("2026/01/IMG_2.HEIC")).unwrap();
        std::fs::write(&one, b"edited").unwrap();
        b.bring(&from, &to, true).unwrap();
        b.bring(&from, &to, true).unwrap();
        assert_eq!(std::fs::read(&one).unwrap(), b"edited");
        let left = std::fs::read_dir(to.join("2026/01")).unwrap().count();
        assert_eq!(left, 1);
    }

    #[test]
    fn nothing_thats_there_is_written_over() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("to"));
        put(&from, "a/1.JPG", b"new");
        put(&to, "a/1.JPG", b"mine, and another");
        put(&from, "a/2.JPG", b"same");
        put(&to, "a/2.JPG", b"same");
        Bringing::default().bring(&from, &to, true).unwrap();
        let read = |n: &str| std::fs::read(to.join("a").join(n)).unwrap();
        assert_eq!(read("1.JPG"), b"mine, and another");
        assert_eq!(read("1 (2).JPG"), b"new");
        assert_eq!(read("2.JPG"), b"same");
        assert_eq!(std::fs::read_dir(to.join("a")).unwrap().count(), 3);
        assert_eq!(long(from.join("a/2.JPG")), 4);
    }

    #[test]
    #[cfg(unix)]
    fn one_that_cant_be_brought_stays() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("to"));
        put(&from, "a/1.JPG", b"new");
        // (a file where the folder would go)
        put(d.path(), "to", b"");
        let mut b = Bringing::default();
        assert!(b.bring(&from, &to, true).is_err());
        assert_eq!(std::fs::read(from.join("a/1.JPG")).unwrap(), b"new");
        std::fs::remove_file(&to).unwrap();
        b.bring(&from, &to, true).unwrap();
        assert_eq!(std::fs::read(to.join("a/1.JPG")).unwrap(), b"new");
    }

    #[test]
    fn two_accounts_or_folders_dont_share_one() {
        let k = |who: &str, to: &str| Known {
            who: who.into(),
            folder: to.into(),
            ..Known::default()
        };
        let a = folder(&k("a@example.com", "/x"));
        assert_eq!(a, folder(&k("a@example.com", "/x")));
        assert!(a != folder(&k("b@example.com", "/x")) && a != folder(&k("a@example.com", "/y")));
        assert!(!a.to_string_lossy().contains("example"));
    }
}
