// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What came from iCloud already. icloudpd fetches whatever isn't there under its own name and size: one
//! that was deleted in Photos would come back, and one that was edited would come a second time. So it
//! copies into a folder of Photos' own. From there each photo goes to where the person wants them, and a
//! file of the same name and size with nothing in it stays in its place, which takes no room on the drive.
//! Which ones came is in a list beside them: that's what counts, whatever became of the files' dates.

use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::io::{Error, ErrorKind, Read, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::engine::file_types;
use crate::storage::files;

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

/// Nothing at its beginning: no photo or video is like that.
fn blank(file: &Path, m: &std::fs::Metadata) -> bool {
    let mut first = [1; 32];
    let long = first.len().min(m.len() as usize);
    let read = std::fs::File::open(file).and_then(|mut f| f.read_exact(&mut first[..long]));
    read.is_ok() && first[..long].iter().all(|b| *b == 0)
}

/// The list of those that came, each with "/" between its folders, on every system.
struct Came {
    at: PathBuf,
    all: HashSet<String>,
}

fn named(rel: &Path) -> String {
    let parts: Vec<_> = rel.iter().map(|p| p.to_string_lossy()).collect();
    parts.join("/")
}

impl Came {
    fn read(from: &Path) -> Result<Came> {
        let at = from.join(".came.held");
        let text = match std::fs::read(&at) {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e),
        };
        // (one that was cut short by a power cut isn't whole: it has no end)
        let all = text
            .split_inclusive('\n')
            .filter_map(|l| l.strip_suffix('\n'))
            .filter(|l| !l.is_empty())
            .map(String::from)
            .collect();
        Ok(Came { at, all })
    }

    /// On the disk before this returns.
    fn add(&mut self, names: impl IntoIterator<Item = String>) -> Result<()> {
        use std::io::Write;
        let new: Vec<String> = names
            .into_iter()
            .filter(|n| !self.all.contains(n))
            .collect();
        if new.is_empty() {
            return Ok(());
        }
        let mut f = std::fs::File::options()
            .create(true)
            .append(true)
            .open(&self.at)?;
        // (what's before it may have been cut short)
        f.write_all(format!("\n{}\n", new.join("\n")).as_bytes())?;
        f.sync_all()?;
        self.all.extend(new);
        Ok(())
    }

    /// Is one of them where they went?
    fn any_in(&self, to: &Path) -> bool {
        self.all.iter().any(|n| to.join(n).exists())
    }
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
    f.set_len(long)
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

/// Puts one photo where it goes. It stays here too.
fn bring(here: &Path, rel: &Path, to: &Path, long: u64) -> Result<()> {
    let name = rel
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    let dir = to.join(rel.parent().unwrap_or(Path::new("")));
    std::fs::create_dir_all(&dir)?;
    if there(here, long, &dir, name) {
        return Ok(());
    }
    // (what's in it is on the disk before anything says that it came. Windows wants it open for writing; one that
    // can't be is brought all the same)
    if let Ok(f) = std::fs::File::options().write(true).open(here) {
        f.sync_all()?;
    }
    let drive = |p: &Path| files::which(p).map(|w| w.0);
    let second = here.with_file_name(format!(".~{}.tmp", std::process::id()));
    let _ = std::fs::remove_file(&second);
    // (a second name of the same file, where that can be; else a copy, under a name of its own first: it's never half there)
    let near = if drive(here) == drive(&dir) && std::fs::hard_link(here, &second).is_ok() {
        second
    } else {
        let mut from = std::fs::File::open(here)?;
        let near = files::written_from(&dir, &mut from)?;
        let same = from.metadata().and_then(|m| {
            files::set_date(&near, m.modified()?)?;
            Ok(near.metadata()?.len() == m.len())
        });
        if !matches!(same, Ok(true)) {
            let _ = std::fs::remove_file(&near);
            return Err(same.err().unwrap_or(ErrorKind::UnexpectedEof.into()));
        }
        near
    };
    if let Err(e) = files::place(&near, &dir, name) {
        let _ = std::fs::remove_file(&near);
        return Err(e);
    }
    // (its name too, where a folder can be told to: a drive that was pulled out says so here)
    #[cfg(unix)]
    match std::fs::File::open(&dir)?.sync_all() {
        Err(e) if !matches!(e.kind(), ErrorKind::InvalidInput | ErrorKind::Unsupported) => {
            return Err(e);
        }
        _ => {}
    }
    Ok(())
}

/// It came: here only its place stays.
fn keep_place(here: &Path, long: u64) -> Result<()> {
    let held = here.with_file_name(format!(".~{}.held", std::process::id()));
    let done = hold(&held, long).and_then(|()| std::fs::rename(&held, here));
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
    /// Those that couldn't be put there: tried again when the check ends.
    later: HashSet<PathBuf>,
}

/// Too large for the drive they'd go to, or with a name it can't have: not copied again and again, until the next start.
static NEVER: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Some couldn't be put in their folder, and never will; the others were.
pub fn some_never(from: &Path) -> bool {
    let n = NEVER.lock().unwrap_or_else(|e| e.into_inner());
    n.as_ref()
        .is_some_and(|n| n.iter().any(|f| f.starts_with(from) && f.exists()))
}

impl Bringing {
    pub fn bring(&mut self, from: &Path, to: &Path, ended: bool) -> Result<()> {
        let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let mut came = Came::read(from)?;
        let (mut problem, mut any) = (Ok(()), false);
        let mut seen = HashSet::new();
        let mut never = NEVER.lock().unwrap_or_else(|e| e.into_inner());
        let never = never.get_or_insert_default();
        for (file, m) in all_in(from).filter(|(f, _)| !unfinished(f)) {
            let rel = file.strip_prefix(from).unwrap_or(&file).to_path_buf();
            let empty = blank(&file, &m);
            if came.all.contains(&named(&rel)) {
                // (it came, and only its place wasn't made yet: another program had it open)
                if !empty {
                    let _ = keep_place(&file, m.len());
                }
                continue;
            }
            if empty {
                if ended {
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
            if !to.is_dir() || away(from, to, &came) {
                return Err(ErrorKind::NotFound.into());
            }
            if never.contains(&file) || (!ended && self.later.contains(&file)) {
                continue;
            }
            any = true;
            match bring(&file, &rel, to, m.len()).and_then(|()| came.add([named(&rel)])) {
                Ok(()) => {
                    let _ = keep_place(&file, m.len());
                }
                // (it stays here, and is tried again at the next look)
                Err(e) => {
                    crate::note!(
                        "iCloud: a photo couldn't be put in its folder: {}",
                        e.kind()
                    );
                    let for_good = [
                        ErrorKind::FileTooLarge,
                        ErrorKind::InvalidInput,
                        ErrorKind::InvalidFilename,
                    ];
                    // (Windows says "the drive is full" of a file that's too large for it)
                    let too_large = e.kind() == ErrorKind::StorageFull
                        && super::free(to).is_some_and(|f| f > m.len());
                    if too_large || for_good.contains(&e.kind()) {
                        never.insert(file);
                    } else {
                        self.later.insert(file);
                        problem = Err(e);
                    }
                }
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
    for e in walkdir::WalkDir::new(to) {
        let e = match e {
            Ok(e) => e,
            // (a drive's own folders can't be looked into, like lost+found, or another's recycle bin)
            Err(e)
                if e.depth() > 0
                    && e.io_error().map(Error::kind) == Some(ErrorKind::PermissionDenied) =>
            {
                continue;
            }
            Err(_) => return None,
        };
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
    let mut came = Came::read(from)?;
    let photos = photos_in(to).filter(|_| !away(from, to, &came));
    let photos = photos.ok_or(ErrorKind::NotFound)?;
    if is_a_drive(to) {
        std::fs::write(mark(from), b"")?;
    } else {
        let _ = std::fs::remove_file(mark(from));
    }
    if !came.all.is_empty() && !photos.is_empty() {
        return Ok(());
    }
    // (the files first: a list without them would do no harm, they'd only be fetched again)
    for n in &came.all {
        match std::fs::remove_file(from.join(n)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    if !came.all.is_empty() {
        std::fs::remove_file(&came.at)?;
        came.all.clear();
    }
    if let Ok(z) = iana_time_zone::get_timezone() {
        std::fs::write(from.join(ZONE), z)?;
    }
    let mut new = Vec::new();
    for (rel, long) in photos {
        let at = from.join(&rel);
        match at.metadata() {
            // (made the last time, and then it was cut short)
            Ok(m) if blank(&at, &m) => new.push(named(&rel)),
            // (one that waits to be brought)
            Ok(_) => {}
            Err(_) => {
                std::fs::create_dir_all(at.parent().unwrap_or(from))?;
                hold(&at, long)?;
                new.push(named(&rel));
            }
        }
    }
    came.add(new)
}

/// Where the computer was when the first photos came. Their folders go by the month, and a photo from the
/// first hours of one would belong to another in another time zone, and come again.
const ZONE: &str = ".zone.held";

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
/// what would be put there couldn't be seen once the drive is back. (With a photo that came in it, it's the right
/// one, and was moved from that drive.)
fn away(from: &Path, to: &Path, came: &Came) -> bool {
    mark(from).exists() && !is_a_drive(to) && !came.any_in(to)
}

pub fn is_away(from: &Path, to: &Path) -> bool {
    Came::read(from).is_ok_and(|c| away(from, to, &c))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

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
        assert!(begin_in(&from, &to).is_err(), "the drive is still away");
        // (moved to a plain folder, with a photo that came)
        Came::read(&from).unwrap().add(["a/0.JPG".into()]).unwrap();
        put(&to, "a/0.JPG", b"old");
        Bringing::default().bring(&from, &to, true).unwrap();
        begin_in(&from, &to).unwrap();
        assert!(!mark(&from).exists());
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
        // cut short while the places were made, and connected again: they're known all the same
        put(&to, "2026/03/IMG_3.JPG", b"three");
        begin_in(&from, &to).unwrap();
        std::fs::remove_file(from.join(".came.held")).unwrap();
        begin_in(&from, &to).unwrap();
        Bringing::default().bring(&from, &to, true).unwrap();
        assert_eq!(long(from.join("2026/03/IMG_3.JPG")), 5);
        // (and one that can't be read says nothing)
        assert!(begin(&d.path().join("no")).is_err());
    }
}
