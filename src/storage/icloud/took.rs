// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What came from iCloud already. icloudpd fetches whatever isn't there under its own name and size: one
//! that was deleted in Photos would come back, and one that was edited would come a second time. So it
//! copies into a folder of Photos' own. From there each photo goes to where the person wants them, and a
//! file of the same name and size with nothing in it stays in its place, which takes no room on the drive.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::engine::file_types;
use crate::storage::files;

/// The date such a file has (one day in 1973, to the second): then it needn't be read to know it.
const KEPT: Duration = Duration::from_secs(123_456_789);

/// One at a time: a check that ends, and iCloud that's taken off.
static ONE: Mutex<()> = Mutex::new(());

/// The folder icloudpd copies into, for photos that go to `to`. Whose they are doesn't count: an account
/// can be typed in more than one way.
pub fn folder(to: &Path) -> Result<PathBuf> {
    let to = to.canonicalize()?;
    let name: String = Sha256::digest(to.as_os_str().as_encoded_bytes())[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(drivedeck_core::core::data_home()
        .join("drivedeck-photos/icloud")
        .join(name))
}

fn all_in(dir: &Path) -> impl Iterator<Item = (PathBuf, std::fs::Metadata)> {
    walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| Some((e.path().to_path_buf(), e.metadata().ok()?)))
}

fn has_the_date(m: &std::fs::Metadata) -> bool {
    let since = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.is_some_and(|t| t.as_secs() == KEPT.as_secs())
}

/// Nothing at its beginning: no photo or video is like that.
fn blank(file: &Path, m: &std::fs::Metadata) -> bool {
    let mut first = [1; 32];
    let long = first.len().min(m.len() as usize);
    let read = std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut first[..long]));
    read.is_ok() && first[..long].iter().all(|b| *b == 0)
}

/// Is it only a place kept?
fn only_kept(file: &Path, m: &std::fs::Metadata) -> bool {
    has_the_date(m) || blank(file, m)
}

/// Something between a name and its file that isn't the photo itself.
fn unfinished(file: &Path) -> bool {
    file.extension()
        .is_some_and(|e| ["part", "held", "tmp"].iter().any(|x| e == *x))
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
        // (a drive that can't do that: it takes room there, and works all the same)
        // SAFETY: an open file, and nothing goes in or out but the count
        unsafe {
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
    }
    f.set_len(long)?;
    f.set_modified(SystemTime::UNIX_EPOCH + KEPT)
}

/// Is the very same one there, under its name or that with a number?
fn there(here: &Path, long: u64, dir: &Path, name: &str) -> bool {
    for n in 1..100 {
        let at = match n {
            1 => dir.join(name),
            n => dir.join(files::numbered(name, n)),
        };
        let Ok(m) = at.symlink_metadata() else {
            return false;
        };
        // (one that's only online isn't fetched to compare it: its name and size say enough)
        if m.len() == long
            && (files::is_online_only(&at) || files::same_content(here, &at).unwrap_or(false))
        {
            return true;
        }
    }
    false
}

/// Brings one photo to where it goes, and keeps its place here.
fn bring(here: &Path, rel: &Path, to: &Path, long: u64) -> Result<()> {
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    let dir = to.join(rel.parent().unwrap_or(Path::new("")));
    std::fs::create_dir_all(&dir)?;
    // (made first: then it's only given its name)
    let held = here.with_file_name(format!(".~{}.held", std::process::id()));
    let done = hold(&held, long).and_then(|()| {
        if there(here, long, &dir, name) {
            return Ok(());
        }
        let drive = |p: &Path| files::which(p).map(|w| w.0);
        if drive(here) == drive(&dir) {
            // (what's in it is on the disk before anything says that it came)
            // (Windows wants it open for writing; one that can't be is brought all the same)
            if let Ok(f) = std::fs::File::options().write(true).open(here) {
                f.sync_all()?;
            }
            // (under a second name, so that it's still here if Photos ends before its place is kept)
            let second = here.with_file_name(format!(".~{}.tmp", std::process::id()));
            let _ = std::fs::remove_file(&second);
            if std::fs::hard_link(here, &second).is_err() {
                return files::place(here, &dir, name).map(|_| ());
            }
            let placed = files::place(&second, &dir, name);
            if placed.is_err() {
                let _ = std::fs::remove_file(&second);
            }
            return placed.map(|_| ());
        }
        // (to another drive it's copied under a name of its own first: it's never half there)
        let mut from = std::fs::File::open(here)?;
        let near = files::written_from(&dir, &mut from)?;
        let placed = (|| {
            let m = from.metadata()?;
            files::set_date(&near, m.modified()?)?;
            if near.metadata()?.len() != m.len() {
                return Err(Error::from(ErrorKind::UnexpectedEof));
            }
            files::place(&near, &dir, name)
        })();
        if placed.is_err() {
            let _ = std::fs::remove_file(&near);
        }
        placed.map(|_| ())
    });
    // (its name too, where a folder can be told to)
    #[cfg(unix)]
    let done = done.and_then(|()| std::fs::File::open(&dir)?.sync_all().or(Ok(())));
    let done = done.and_then(|()| std::fs::rename(&held, here));
    if done.is_err() {
        let _ = std::fs::remove_file(&held);
    }
    done
}

/// What a copy that was cut short left behind, more than a day ago.
fn clear_halves(to: &Path) {
    for (file, m) in all_in(to) {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        let old = m.modified().ok().and_then(|t| t.elapsed().ok());
        if name.starts_with(".~photos-")
            && name.ends_with(".tmp")
            && old.is_some_and(|t| t > Duration::from_secs(24 * 3600))
        {
            let _ = std::fs::remove_file(&file);
        }
    }
}

/// Brings what icloudpd has copied. While it still runs, only what was here at the last look too:
/// it gives a file its date a moment after its name.
#[derive(Default)]
pub struct Bringing {
    seen: HashSet<PathBuf>,
    /// those that couldn't be put there, this time
    wont: HashSet<PathBuf>,
}

impl Bringing {
    pub fn bring(&mut self, from: &Path, to: &Path, ended: bool) -> Result<()> {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let (mut problem, mut any) = (Ok(()), false);
        let mut seen = HashSet::new();
        let all: Vec<_> = all_in(from).filter(|(f, _)| !unfinished(f)).collect();
        let dated = all.iter().any(|(_, m)| has_the_date(m));
        for (file, m) in all {
            if has_the_date(&m) {
                continue;
            }
            if blank(&file, &m) {
                if !dated && from.join(CAME).exists() {
                    // (none has its date: they were copied here from elsewhere without it)
                    files::set_date(&file, SystemTime::UNIX_EPOCH + KEPT)?;
                } else if ended {
                    // (a photo that was lost when the power went: it's fetched again)
                    std::fs::remove_file(&file)?;
                }
                continue;
            }
            if !ended && !self.seen.contains(&file) {
                seen.insert(file);
                continue;
            }
            // (its drive was taken out: nothing is made where it used to be)
            if !to.is_dir() || is_away(from, to) {
                return Err(ErrorKind::NotFound.into());
            }
            if !any {
                std::fs::write(from.join(CAME), b"")?;
            }
            any = true;
            let rel = file.strip_prefix(from).unwrap_or(&file).to_path_buf();
            if self.wont.contains(&file) {
                continue;
            }
            if let Err(e) = bring(&file, &rel, to, m.len()) {
                // (it stays here, and is tried again at the next check; one that's too large for that drive, or has a name
                // it can't have, doesn't make the others wait)
                crate::note!(
                    "iCloud: a photo couldn't be put in its folder: {}",
                    e.kind()
                );
                let never = [
                    ErrorKind::FileTooLarge,
                    ErrorKind::InvalidInput,
                    ErrorKind::InvalidFilename,
                ];
                if !never.contains(&e.kind()) {
                    problem = Err(e);
                }
                self.wont.insert(file);
            }
        }
        self.seen = seen;
        if ended && any {
            clear_halves(to);
        }
        problem
    }
}

/// The photos and videos in a folder, and how long each is. None: it couldn't all be read.
fn photos_in(to: &Path) -> Option<Vec<(PathBuf, u64)>> {
    let mut all = Vec::new();
    std::fs::read_dir(to).ok()?;
    // (a drive's own folders can't be read, like lost+found)
    for e in walkdir::WalkDir::new(to).into_iter().flatten() {
        let photo = |p: &Path| {
            file_types::is_supported_picture(p)
                || file_types::is_supported_video(p)
                || file_types::is_raw(p)
        };
        if e.file_type().is_file() && photo(e.path()) {
            let rel = e.path().strip_prefix(to).ok()?.to_path_buf();
            all.push((rel, e.metadata().ok()?.len()));
        }
    }
    Some(all)
}

/// It's connected, maybe not for the first time. Without a single photo in its folder everything is
/// wanted again; photos that are there already (from before the system was set up anew) needn't come.
pub fn begin(to: &Path) -> Result<()> {
    begin_in(&folder(to)?, to)
}

fn begin_in(from: &Path, to: &Path) -> Result<()> {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::create_dir_all(from)?;
    if is_a_drive(to) {
        std::fs::write(mark(from), b"")?;
    } else {
        let _ = std::fs::remove_file(mark(from));
    }
    let photos = photos_in(to).ok_or(ErrorKind::NotFound)?;
    let mut known = false;
    for (file, m) in all_in(from).filter(|(f, _)| !unfinished(f)) {
        if only_kept(&file, &m) {
            known = true;
            if photos.is_empty() {
                std::fs::remove_file(file)?;
            }
        }
    }
    if known && !photos.is_empty() {
        return Ok(());
    }
    if let Ok(z) = iana_time_zone::get_timezone() {
        std::fs::write(from.join(ZONE), z)?;
    }
    if !photos.is_empty() {
        std::fs::write(from.join(CAME), b"")?;
    }
    for (rel, long) in photos {
        let at = from.join(rel);
        if let Some(dir) = at.parent().filter(|_| !at.exists()) {
            std::fs::create_dir_all(dir)?;
            hold(&at, long)?;
        }
    }
    Ok(())
}

/// Where the computer was when the first photos came. Their folders go by the month, and a photo from the
/// first hours of one would belong to another in another time zone, and come again.
const ZONE: &str = ".zone.held";

/// Places are kept here. (If none has its date, it was lost on the way here from another computer.)
const CAME: &str = ".came.held";

pub fn zone(from: &Path) -> Option<String> {
    let z = std::fs::read_to_string(from.join(ZONE)).ok()?;
    let fits = |c: char| c.is_ascii_alphanumeric() || "/_+-".contains(c);
    (!z.is_empty() && z.chars().all(fits)).then_some(z)
}

/// Is a drive mounted right there?
fn is_a_drive(to: &Path) -> bool {
    let to = to.canonicalize().unwrap_or_default();
    let drive = |p: &Path| files::which(p).map(|w| w.0);
    to.parent().is_some_and(|up| drive(up) != drive(&to))
}

fn mark(from: &Path) -> PathBuf {
    from.join(".a-drive.held")
}

/// A drive was mounted on the folder itself when it was chosen, and now it's only the place where it goes:
/// what would be put there couldn't be seen once the drive is back.
pub fn is_away(from: &Path, to: &Path) -> bool {
    mark(from).exists() && !is_a_drive(to)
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
        std::fs::create_dir_all(&to).unwrap();
        let mut b = Bringing::default();
        // (the first look only sees them)
        b.bring(&from, &to, false).unwrap();
        assert!(!to.join("2026").exists());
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
        std::fs::create_dir(&to).unwrap();
        b.bring(&from, &to, true).unwrap();
        assert_eq!(std::fs::read(to.join("a/1.JPG")).unwrap(), b"new");
    }

    #[test]
    fn a_place_kept_is_never_taken_for_a_photo() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("to"));
        std::fs::create_dir_all(&to).unwrap();
        put(&from, "a/1.JPG", b"one");
        Bringing::default().bring(&from, &to, true).unwrap();
        std::fs::remove_file(to.join("a/1.JPG")).unwrap();
        // (copied to another computer, and its date wasn't)
        files::set_date(&from.join("a/1.JPG"), SystemTime::now()).unwrap();
        Bringing::default().bring(&from, &to, true).unwrap();
        assert!(!to.join("a/1.JPG").exists());
    }

    #[test]
    fn nothing_goes_where_a_drive_used_to_be() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("drive/to"));
        put(&from, "a/1.JPG", b"one");
        assert!(Bringing::default().bring(&from, &to, true).is_err());
        assert!(!d.path().join("drive").exists() && long(from.join("a/1.JPG")) == 3);
        std::fs::create_dir_all(&to).unwrap();
        // (a drive was mounted right there when it was chosen)
        std::fs::write(mark(&from), b"").unwrap();
        assert!(Bringing::default().bring(&from, &to, true).is_err());
        assert!(!to.join("a").exists() && long(from.join("a/1.JPG")) == 3);
        // (it's a plain folder, chosen anew)
        begin_in(&from, &to).unwrap();
        Bringing::default().bring(&from, &to, true).unwrap();
        // emptied on purpose: new ones still come
        std::fs::remove_dir_all(to.join("a")).unwrap();
        put(&from, "a/2.JPG", b"two");
        Bringing::default().bring(&from, &to, true).unwrap();
        assert!(to.join("a/2.JPG").exists() && !to.join("a/1.JPG").exists());
    }

    #[test]
    fn one_lost_with_the_power_is_fetched_again() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("to"));
        std::fs::create_dir_all(&to).unwrap();
        put(&from, "a/1.JPG", b"one");
        Bringing::default().bring(&from, &to, true).unwrap();
        put(&from, "a/2.JPG", &[0; 5000]);
        Bringing::default().bring(&from, &to, true).unwrap();
        assert!(!from.join("a/2.JPG").exists() && !to.join("a/2.JPG").exists());
        assert!(from.join("a/1.JPG").exists());
    }

    #[test]
    fn connected_again_its_known_what_came() {
        let d = tempfile::tempdir().unwrap();
        let (from, to) = (d.path().join("in"), d.path().join("iCloud Photos"));
        put(&to, "2026/01/IMG_1.JPG", b"here");
        put(&to, "desktop.ini", b"x");
        // from before the system was set up anew
        begin_in(&from, &to).unwrap();
        assert_eq!(long(from.join("2026/01/IMG_1.JPG")), 4);
        assert!(!from.join("desktop.ini").exists());
        // edited, and another deleted: that's remembered
        put(&from, "2026/01/IMG_2.JPG", b"two");
        Bringing::default().bring(&from, &to, true).unwrap();
        std::fs::remove_file(to.join("2026/01/IMG_2.JPG")).unwrap();
        begin_in(&from, &to).unwrap();
        assert!(from.join("2026/01/IMG_2.JPG").exists());
        // all deleted, though the folders are still there: everything is wanted again
        std::fs::remove_file(to.join("2026/01/IMG_1.JPG")).unwrap();
        begin_in(&from, &to).unwrap();
        assert_eq!(all_in(&from).filter(|f| !unfinished(&f.0)).count(), 0);
        // (and one that can't be read says nothing)
        assert!(begin(&d.path().join("no")).is_err());
    }
}
