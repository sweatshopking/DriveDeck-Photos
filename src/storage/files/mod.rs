// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting, moving and renaming files in a synced folder, so that every step can be taken back:
//! deleted files go to the desktop's trash (the service's client then puts its copy in the
//! service's own bin), and nothing is ever written over or removed for good.

use drivedeck_core::tr;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Component, Path, PathBuf};

use drivedeck_core::core::rename_noreplace;

#[cfg(target_os = "linux")]
#[path = "bin_linux.rs"]
mod bin;
#[cfg(windows)]
#[path = "bin_windows.rs"]
mod bin;
use bin::same_notes;
pub use bin::{Trashed, home_trash, restore, trash, trashed};

/// Gives a file another date. (It has to be opened for writing: on Windows nothing less will do.)
pub fn set_date(file: &Path, when: std::time::SystemTime) -> Result<()> {
    std::fs::File::options()
        .write(true)
        .open(file)?
        .set_modified(when)
}

/// Which file on the disk this is, whatever way leads to it: two names of one file say the same.
pub fn which(file: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(file).ok()?;
        Some((m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, GetFileInformationByHandle,
        };
        // (opened to ask about it, not to read it: nothing is fetched for that)
        let f = std::fs::File::options()
            .access_mode(0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(file)
            .ok()?;
        let mut i = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: an open file, and a place of our own for the answer
        if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut i) } == 0 {
            return None;
        }
        let number = u64::from(i.nFileIndexHigh) << 32 | u64::from(i.nFileIndexLow);
        Some((u64::from(i.dwVolumeSerialNumber), number))
    }
}

/// Whether a file is listed here, but what's in it is only online: OneDrive's own program on Windows
/// shows every file that way, and fetches one when somebody reads it. So nothing may read it unasked.
pub fn is_online_only(file: &Path) -> bool {
    std::fs::symlink_metadata(file).is_ok_and(|m| is_placeholder(&m))
}

/// (It's to be fetched when it's read, when it's opened, or it lies on something slow and far.)
#[cfg(windows)]
fn is_placeholder(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };
    const AWAY: u32 = FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN
        | FILE_ATTRIBUTE_OFFLINE;
    m.file_attributes() & AWAY != 0
}

/// (On Linux what's only online isn't in the folder at all.)
#[cfg(not(windows))]
fn is_placeholder(_: &std::fs::Metadata) -> bool {
    false
}

/// For work that nobody asked for: an error when reading this file would have it fetched.
pub fn only_if_here(file: &Path) -> Result<()> {
    match is_online_only(file) {
        true => Err(ErrorKind::WouldBlock.into()),
        false => Ok(()),
    }
}

/// Does something with a file that another program may have open just now (OneDrive's, while it uploads
/// it): on Windows that's tried again for a moment. If it stays so, the error says it in plain words.
fn patiently<T>(mut what: impl FnMut() -> Result<T>) -> Result<T> {
    // (ERROR_SHARING_VIOLATION, ERROR_LOCK_VIOLATION; and ERROR_ACCESS_DENIED for a file that's being replaced)
    let busy = |e: &Error| cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33 | 5));
    for _ in 0..20 {
        match what() {
            Err(e) if busy(&e) => std::thread::sleep(std::time::Duration::from_millis(100)),
            done => return done,
        }
    }
    what().map_err(|e| match e.raw_os_error() {
        Some(32 | 33) if cfg!(windows) => in_use(),
        _ => e,
    })
}

fn in_use() -> Error {
    Error::other(tr!(
        "Another program has the file open. Try again in a moment."
    ))
}

/// "a.jpg" -> "a (2).jpg".
pub fn numbered(name: &str, n: usize) -> String {
    let name = &shorter(name, LONGEST - 8);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem} ({n}).{ext}"),
        _ => format!("{name} ({n})"),
    }
}

/// Moves a file without ever replacing one. To another drive: copied, checked, and only then
/// taken away from where it was.
fn carry(from: &Path, to: &Path) -> Result<()> {
    match patiently(|| rename_noreplace(from, to)) {
        Err(e) if e.kind() == ErrorKind::CrossesDevices => {}
        // (network drives and some Windows ones can't promise that: a second name for the file,
        // which never replaces one either, then the first name taken away; else a copy)
        #[cfg(unix)]
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) =>
        {
            match std::fs::hard_link(from, to) {
                Ok(()) => return std::fs::remove_file(from),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => return Err(e),
                Err(_) => {}
            }
        }
        done => return done,
    }
    let mut source = std::fs::File::open(from)?;
    let before = source.metadata()?;
    let mut copy = std::fs::File::create_new(to)?;
    let done = (|| {
        let n = std::io::copy(&mut source, &mut copy)?;
        copy.set_modified(before.modified()?)?;
        copy.set_permissions(before.permissions())?;
        same_notes(&source, &copy);
        copy.sync_all()?;
        let now = std::fs::metadata(from)?;
        if n != before.len() || now.len() != before.len() || now.modified()? != before.modified()? {
            return Err(Error::other(tr!(
                "The file changed while it was being moved."
            )));
        }
        std::fs::remove_file(from)
    })();
    if done.is_err() {
        // (our own copy only: the original is still where it was)
        let _ = std::fs::remove_file(to);
    }
    done
}

fn name_of(p: &Path) -> Result<&str> {
    Ok(p.file_name()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?)
}

/// Moves a file into a folder under a name, or that name with a number when it's taken.
pub fn place(from: &Path, dir: &Path, name: &str) -> Result<PathBuf> {
    for n in 1..10_000 {
        let name = if n == 1 {
            name.to_string()
        } else {
            numbered(name, n)
        };
        if taken(dir, &name, None)? {
            continue;
        }
        let to = dir.join(&name);
        match carry(from, &to) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            done => return done.map(|()| to),
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Whether a folder has something by that name, capital or small letters: to OneDrive they're
/// the same, and one of the two would be lost there. `but`: a file that doesn't count.
fn taken(dir: &Path, name: &str, but: Option<&Path>) -> Result<bool> {
    let name = name.to_lowercase();
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        if e.file_name().to_string_lossy().to_lowercase() == name && but != Some(&*e.path()) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Why a file or folder can't be called that on OneDrive, in words. None: it can.
pub fn bad_name(name: &str) -> Option<String> {
    let stem = name.split('.').next().unwrap_or("").to_uppercase();
    let device = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit()));
    if name.trim().is_empty() {
        Some(tr!("Type a name first."))
    } else if name.contains(['"', '*', ':', '<', '>', '?', '/', '\\', '|'])
        || name.chars().any(char::is_control)
    {
        Some(tr!("A name can't have any of these: \" * : < > ? / \\ |"))
    } else if name != name.trim() || name.ends_with('.') || name.starts_with('.') {
        Some(tr!("A name can't start or end with a space or a dot."))
    } else if name.len() > 250 {
        Some(tr!("That name is too long."))
    } else if device
        || name.starts_with("~$")
        || name.contains("_vti_")
        || name.eq_ignore_ascii_case("desktop.ini")
        || name.to_lowercase().ends_with(".lock")
    {
        Some(tr!("That name can't be used."))
    } else {
        None
    }
}

/// A path inside the synced folder, or an error for one that would lead out of it.
fn inside(root: &Path, rel: &str) -> Result<PathBuf> {
    let plain = Path::new(rel)
        .components()
        .all(|c| matches!(c, Component::Normal(_)));
    let bad = || {
        Error::new(
            ErrorKind::InvalidInput,
            tr!("That isn't in the synced folder."),
        )
    };
    if !plain {
        return Err(bad());
    }
    // (a link to a folder elsewhere leads out too)
    let mut at = root.to_path_buf();
    for c in Path::new(rel).components() {
        at.push(c);
        if at.is_symlink() {
            return Err(bad());
        }
    }
    Ok(at)
}

/// Gives a file another name in its own folder. Says its new path (inside the synced folder).
pub fn rename(root: &Path, rel: &str, name: &str) -> Result<String> {
    if let Some(why) = bad_name(name) {
        return Err(Error::new(ErrorKind::InvalidInput, why));
    }
    let from = inside(root, rel)?;
    let dir = from.parent().ok_or(ErrorKind::InvalidInput)?;
    let old = name_of(&from)?;
    if old == name {
        return Ok(rel.to_string());
    }
    if old.to_lowercase() == name.to_lowercase() {
        return Err(Error::new(
            ErrorKind::InvalidInput,
            tr!(
                "Only capitals would change, and many computers don't tell those apart. Change something else too."
            ),
        ));
    }
    if taken(dir, name, Some(&from))? {
        return Err(Error::new(
            ErrorKind::AlreadyExists,
            tr!("There's already a file with that name in this folder."),
        ));
    }
    carry(&from, &dir.join(name))?;
    Ok(join(rel.rsplit_once('/').map_or("", |(d, _)| d), name))
}

/// "a/b" and "c.jpg" -> "a/b/c.jpg".
fn join(dir: &str, name: &str) -> String {
    let dir = dir.trim_matches('/');
    if dir.is_empty() {
        name.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Writes a file's new content beside it first, under a name the sync client passes by.
fn written(dir: &Path, bytes: &[u8]) -> Result<PathBuf> {
    written_from(dir, &mut &bytes[..])
}

/// The same, from anything that can be read.
pub fn written_from(dir: &Path, from: &mut dyn Read) -> Result<PathBuf> {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".~photos-{}-{n}.tmp", std::process::id()));
    let mut f = std::fs::File::create_new(&tmp)?;
    match std::io::copy(from, &mut f).and_then(|_| f.sync_all()) {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// A new file beside another, dated like it, as "name (edited).jpg" or with a number too.
/// Says its path.
pub fn write_beside(root: &Path, rel: &str, bytes: &[u8], ext: &str) -> Result<String> {
    let from = inside(root, rel)?;
    let dir = from.parent().ok_or(ErrorKind::InvalidInput)?;
    let stem = from
        .file_stem()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    let name = edited_name(stem, ext);
    let when = std::fs::metadata(&from)?.modified()?;
    let tmp = written(dir, bytes)?;
    let done = std::fs::File::options()
        .write(true)
        .open(&tmp)
        .and_then(|f| f.set_modified(when))
        .and_then(|()| place(&tmp, dir, &name));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(join(
        rel.rsplit_once('/').map_or("", |(d, _)| d),
        name_of(&done?)?,
    ))
}

/// Puts new content in a file's place, all at once: it's never half written.
pub fn write_over(file: &Path, bytes: &[u8]) -> Result<()> {
    let old = std::fs::symlink_metadata(file)?;
    if !old.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, tr!("It isn't a file.")));
    }
    let tmp = written(file.parent().ok_or(ErrorKind::InvalidInput)?, bytes)?;
    if let (Ok(a), Ok(b)) = (std::fs::File::open(file), std::fs::File::open(&tmp)) {
        same_notes(&a, &b);
    }
    let done = std::fs::set_permissions(&tmp, old.permissions()).and_then(|()| {
        // (a photo with no date of its own is shown by its file's: that stays, but for the
        // second that tells the sync client there's something new)
        let when = old.modified()? + std::time::Duration::from_secs(1);
        std::fs::File::options()
            .write(true)
            .open(&tmp)?
            .set_modified(when)?;
        let now = std::fs::symlink_metadata(file)?;
        if (now.len(), now.modified()?) != (old.len(), old.modified()?) {
            return Err(Error::other(tr!("The file changed meanwhile. Try again.")));
        }
        patiently(|| std::fs::rename(&tmp, file))
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// How many bytes a name may have, here and on OneDrive.
const LONGEST: usize = 250;

/// What an edited copy is called.
pub fn edited_name(stem: &str, ext: &str) -> String {
    let long = LONGEST - ext.len() - 1;
    if stem.contains(" (edited)") {
        return format!("{}.{ext}", cut(stem, long));
    }
    format!("{} (edited).{ext}", cut(stem, long - " (edited)".len()))
}

fn cut(s: &str, most: usize) -> &str {
    let mut end = most.min(s.len());
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// A name of so many bytes at most, with the same end.
fn shorter(name: &str, most: usize) -> String {
    if name.len() <= most {
        return name.to_string();
    }
    // (what follows the last dot of a long sentence is no ending)
    match name.rsplit_once('.').filter(|(_, ext)| ext.len() < 100) {
        Some((stem, ext)) => format!("{}.{ext}", cut(stem, most - ext.len() - 1)),
        None => cut(name, most).to_string(),
    }
}

/// A name OneDrive takes, as like this one as can be.
pub fn good_name(name: &str) -> String {
    let mut n: String = name
        .chars()
        .map(|c| match c {
            '"' | '*' | ':' | '<' | '>' | '?' | '/' | '\\' | '|' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    n = n.trim().trim_matches('.').trim().to_string();
    if n.len() > 250 {
        let (stem, ext) = n.rsplit_once('.').unwrap_or((&n, ""));
        let mut end = 240 - ext.len().min(100);
        while !stem.is_char_boundary(end) {
            end -= 1;
        }
        n = format!("{}.{ext}", &stem[..end]);
    }
    if bad_name(&n).is_some() {
        n = format!("_{n}");
    }
    n
}

/// What a file from a server is called when it's kept here. The server's own name, but for what Windows can't have:
/// "10:30.jpg" would become a hidden part of a file "10", and "CON.jpg" no file at all.
pub fn local_name(name: &str) -> String {
    match cfg!(windows) {
        true => good_name(name),
        false => name.into(),
    }
}

pub fn same_content(a: &Path, b: &Path) -> Result<bool> {
    use std::io::{BufRead, BufReader};
    let (a, b) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (
        BufReader::with_capacity(1 << 16, a),
        BufReader::with_capacity(1 << 16, b),
    );
    loop {
        let n = {
            let (x, y) = (a.fill_buf()?, b.fill_buf()?);
            let n = x.len().min(y.len());
            if n == 0 {
                return Ok(x.is_empty() && y.is_empty());
            }
            if x[..n] != y[..n] {
                return Ok(false);
            }
            n
        };
        a.consume(n);
        b.consume(n);
    }
}

/// Copies a file from elsewhere into a folder of `root` ("" is the top one), made if it isn't
/// there, with the date it has. A name that's taken there gets a number, or the one it's to have. Says its new path; None:
/// the very same file is there already, or `go_on` said to stop.
pub fn add(
    root: &Path,
    dir: &str,
    source: &Path,
    number: Option<usize>,
    go_on: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<String>> {
    let dir = dir.trim_matches('/');
    let to = if dir.is_empty() {
        root.to_path_buf()
    } else {
        if let Some(why) = dir.split('/').find_map(bad_name) {
            return Err(Error::new(ErrorKind::InvalidInput, why));
        }
        real_case(root, inside(root, dir)?)
    };
    // (its drive isn't connected: nothing is written where it would be)
    if !root.is_dir() {
        return Err(ErrorKind::NotFound.into());
    }
    let mut from = std::fs::File::open(source)?;
    let was = from.metadata()?;
    if !was.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, tr!("It isn't a file.")));
    }
    let name = good_name(&source.file_name().unwrap_or_default().to_string_lossy());
    std::fs::create_dir_all(&to)?;
    // (also the one that got a number the last time)
    let name = match number {
        Some(n) if n > 1 => numbered(&name, n),
        _ => name,
    };
    let mut there = to.join(&name);
    let mut n = 1;
    while there.is_file() {
        if same_content(source, &there)? {
            return Ok(None);
        }
        n += 1;
        there = to.join(numbered(&name, n));
    }
    let tmp = written(&to, &[])?;
    let done = (|| {
        let mut copy = std::fs::File::options().write(true).open(&tmp)?;
        let mut piece = vec![0; 1 << 20];
        let mut far = 0;
        loop {
            let n = from.read(&mut piece)?;
            if n == 0 {
                break;
            }
            copy.write_all(&piece[..n])?;
            far += n as u64;
            if !go_on(far) {
                return Ok(None);
            }
        }
        copy.set_modified(was.modified()?)?;
        copy.sync_all()?;
        if far != std::fs::metadata(source)?.len() {
            return Err(Error::other(tr!("The file changed meanwhile. Try again.")));
        }
        place(&tmp, &to, &name).map(Some)
    })();
    if !matches!(done, Ok(Some(_))) {
        let _ = std::fs::remove_file(&tmp);
    }
    let Some(at) = done? else { return Ok(None) };
    let dir = super::key(to.strip_prefix(root).unwrap_or(&to));
    Ok(Some(join(&dir, name_of(&at)?)))
}

/// Moves a file to another folder ("" is the top one), made if it isn't there. A name that's
/// taken there gets a number. Says its new path.
/// `name`: what it's called there. None: as it is now.
pub fn move_to(root: &Path, rel: &str, dir: &str, name: Option<&str>) -> Result<String> {
    let from = inside(root, rel)?;
    let dir = dir.trim_matches('/');
    let to = if dir.is_empty() {
        root.to_path_buf()
    } else {
        if let Some(why) = dir.split('/').find_map(bad_name) {
            return Err(Error::new(ErrorKind::InvalidInput, why));
        }
        real_case(root, inside(root, dir)?)
    };
    let dir = &super::key(to.strip_prefix(root).unwrap_or(&to));
    // (a file that's gone must not leave a new, empty folder behind)
    std::fs::symlink_metadata(&from)?;
    if from.parent() == Some(&to) {
        return Ok(rel.to_string());
    }
    std::fs::create_dir_all(&to)?;
    let at = place(&from, &to, name.unwrap_or(name_of(&from)?))?;
    Ok(join(dir, name_of(&at)?))
}

/// What's in a folder, in small letters: to OneDrive capitals are the same. (None of it if it isn't there.)
pub fn names_in(root: &Path, dir: &str) -> std::collections::HashSet<String> {
    let at = inside(root, dir.trim_matches('/')).map(|d| real_case(root, d));
    let at = if dir.trim_matches('/').is_empty() {
        Ok(root.to_path_buf())
    } else {
        at
    };
    let all = at.and_then(std::fs::read_dir).into_iter().flatten();
    all.flatten()
        .map(|e| e.file_name().to_string_lossy().to_lowercase())
        .collect()
}

/// Files that belong together by their name (a photo with its RAW, or a Live Photo's video) keep one
/// name in a folder: the number they can all have there. `free`: may this one be called that?
pub fn number_for(names: &[String], free: impl Fn(usize, &str) -> bool) -> usize {
    let all = |n: usize| {
        names.iter().enumerate().all(|(i, name)| match n {
            1 => free(i, name),
            n => free(i, &numbered(name, n)),
        })
    };
    (1..1000).find(|n| all(*n)).unwrap_or(1)
}

/// The number to add these with: where a name is taken, it's by the very same file.
pub fn number_to_add(root: &Path, dir: &str, sources: &[&Path]) -> usize {
    let there = names_in(root, dir);
    let at = root.join(dir.trim_matches('/'));
    let names: Vec<String> = sources
        .iter()
        .map(|s| good_name(&s.file_name().unwrap_or_default().to_string_lossy()))
        .collect();
    number_for(&names, |i, name| {
        !there.contains(&name.to_lowercase())
            || same_content(sources[i], &at.join(name)).unwrap_or(false)
    })
}

/// A folder as it's written on the disk: "trips" is the "Trips" that's there, not a second one
/// (OneDrive couldn't have both).
fn real_case(root: &Path, dir: PathBuf) -> PathBuf {
    let mut at = root.to_path_buf();
    for part in dir.strip_prefix(root).unwrap_or(&dir).components() {
        let part = part.as_os_str().to_string_lossy();
        // (Windows finds "Trips" by "trips" too: there the names have to be looked at)
        let there = (cfg!(windows) || !at.join(&*part).exists())
            .then(|| std::fs::read_dir(&at).ok())
            .flatten()
            .and_then(|d| {
                d.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .find(|n| n.to_lowercase() == part.to_lowercase())
            });
        at.push(there.unwrap_or_else(|| part.into_owned()));
    }
    at
}

/// Puts a moved or renamed file back exactly where it was; when that place is taken, beside it.
pub fn put_back(root: &Path, now: &str, before: &str) -> Result<String> {
    let from = inside(root, now)?;
    let to = inside(root, before)?;
    let dir = to.parent().ok_or(ErrorKind::InvalidInput)?;
    std::fs::symlink_metadata(&from)?;
    std::fs::create_dir_all(dir)?;
    let at = place(&from, dir, name_of(&to)?)?;
    Ok(join(
        before.rsplit_once('/').map_or("", |(d, _)| d),
        name_of(&at)?,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn names_windows_cant_have_get_another() {
        for name in ["1.jpg", "Zoë 日本.jpg", "a b.JPG"] {
            assert_eq!(local_name(name), name);
        }
        for name in [
            "10:30.jpg",
            "CON.jpg",
            "Trip.",
            "what?.jpg",
            "a|b.jpg",
            " .jpg",
        ] {
            let here = local_name(name);
            if cfg!(windows) {
                assert!(here != name && bad_name(&here).is_none(), "{name}: {here}");
                // (and it's really a file with that very name)
                let d = tempfile::tempdir().unwrap();
                std::fs::write(d.path().join(&here), b"x").unwrap();
                let there: Vec<_> = std::fs::read_dir(d.path()).unwrap().flatten().collect();
                assert!(there.len() == 1 && *there[0].file_name() == *here);
                assert_eq!(there[0].metadata().unwrap().len(), 1);
            } else {
                assert_eq!(here, name);
            }
        }
    }

    /// A throwaway synced folder and trash, gone again at the end.
    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("ddp-files-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&d);
            fs::create_dir_all(d.join("root/Trips")).unwrap();
            Dir(d)
        }
        fn root(&self) -> PathBuf {
            self.0.join("root")
        }
        #[cfg(target_os = "linux")]
        fn trash(&self) -> PathBuf {
            self.0.join("Trash")
        }
        fn put(&self, rel: &str, text: &str) -> PathBuf {
            let p = self.root().join(rel);
            fs::write(&p, text).unwrap();
            p
        }
        fn read(&self, rel: &str) -> String {
            fs::read_to_string(self.root().join(rel)).unwrap_or_else(|_| "nothing".into())
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A way to a folder from somewhere else. (On Windows a junction, which everybody may make.)
    fn link(to: &Path, at: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "mklink", "/J"]).arg(at).arg(to);
            assert!(c.output().unwrap().status.success());
        }
    }

    /// Marks a file as one that's only online, as far as anybody can: Windows keeps the other marks to itself.
    #[cfg(windows)]
    pub(crate) fn make_online_only(f: &Path) {
        use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
        let path = drivedeck_core::core::wide(f).unwrap();
        // SAFETY: a path that ends in a zero
        assert!(unsafe { SetFileAttributesW(path.as_ptr(), FILE_ATTRIBUTE_OFFLINE) } != 0);
        assert!(is_online_only(f));
    }

    #[cfg(windows)]
    #[test]
    fn a_deleted_photo_comes_back() {
        let d = Dir::new("bin");
        let a = d.put("Trips/Zoë 日本 100%.jpg", "one");
        let changed = fs::metadata(&a).unwrap().modified().unwrap();
        let t = trash(&a, &d.root(), &home_trash()).unwrap();
        assert!(!a.exists() && t.original == a);
        assert_eq!(fs::read_to_string(&t.file).unwrap(), "one");
        // another of the same name, deleted a moment later: both are there
        d.put("Trips/Zoë 日本 100%.jpg", "two");
        let u = trash(&a, &d.root(), &home_trash()).unwrap();
        assert_ne!(t.file, u.file);
        let listed = trashed(&[d.root()], &home_trash());
        assert_eq!(listed.len(), 2);
        assert!(
            listed
                .iter()
                .all(|(t, when)| t.original == a && when.is_some())
        );
        assert!(trashed(&[d.0.join("elsewhere")], &home_trash()).is_empty());

        assert_eq!(restore(&t, None).unwrap(), a);
        assert_eq!(d.read("Trips/Zoë 日本 100%.jpg"), "one");
        assert_eq!(fs::metadata(&a).unwrap().modified().unwrap(), changed);
        // its place is taken now: it comes back beside
        let at = restore(&u, None).unwrap();
        assert!(at.ends_with("Zoë 日本 100% (2).jpg"));
        assert_eq!(d.read("Trips/Zoë 日本 100%.jpg"), "one", "not written over");
        assert!(restore(&t, None).is_err(), "only once");
        assert!(trashed(&[d.root()], &home_trash()).is_empty());
        assert!(trash(&d.root().join("Trips"), &d.root(), &home_trash()).is_err());
        assert!(trash(&d.root().join("gone.jpg"), &d.root(), &home_trash()).is_err());
    }

    #[cfg(windows)]
    /// A folder can be reached in two ways, and what's deleted there comes back all the same.
    #[test]
    fn a_photo_in_a_linked_folder_comes_back() {
        let d = Dir::new("linked");
        let (real, link) = (d.0.join("real"), d.0.join("link"));
        fs::create_dir_all(&real).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // (this kind of link needs no administrator)
        #[cfg(windows)]
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&link, &real])
            .output()
            .unwrap();
        let file = link.join("a.jpg");
        fs::write(&file, b"mine").unwrap();
        let t = trash(&file, &link, &d.0.join("trash")).unwrap();
        assert!(!file.exists() && !real.join("a.jpg").exists());
        #[cfg(windows)]
        {
            let all = trashed(std::slice::from_ref(&link), &d.0);
            assert!(all.len() == 1 && all[0].0.original == file);
        }
        assert_eq!(restore(&t, None).unwrap(), file);
        assert_eq!(fs::read(real.join("a.jpg")).unwrap(), b"mine");
    }

    #[test]
    fn many_at_once_are_not_taken_for_each_other() {
        let d = Dir::new("many");
        for i in 0..12 {
            fs::create_dir_all(d.root().join(format!("{i}"))).unwrap();
            d.put(&format!("{i}/a.jpg"), &format!("{i}"));
        }
        let all: Vec<_> = std::thread::scope(|s| {
            let one = |i: usize| {
                let f = d.root().join(format!("{i}/a.jpg"));
                s.spawn(move || (i, trash(&f, Path::new(""), &home_trash()).unwrap()))
            };
            let all: Vec<_> = (0..12).map(one).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        for (i, t) in all {
            assert_eq!(
                restore(&t, None).unwrap(),
                d.root().join(format!("{i}/a.jpg"))
            );
            assert_eq!(d.read(&format!("{i}/a.jpg")), format!("{i}"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_thats_only_online_is_left_alone() {
        let d = Dir::new("online");
        let a = d.put("a.jpg", "one");
        assert!(!is_online_only(&a) && only_if_here(&a).is_ok());
        make_online_only(&a);
        assert!(only_if_here(&a).is_err());
        // (it couldn't be brought back)
        let e = trash(&a, &d.root(), &home_trash()).unwrap_err();
        assert!(e.to_string().contains("only online") && a.exists());
        // another name doesn't have it fetched: it's still what it was
        assert_eq!(rename(&d.root(), "a.jpg", "b.jpg").unwrap(), "b.jpg");
        assert_eq!(
            move_to(&d.root(), "b.jpg", "Trips", None).unwrap(),
            "Trips/b.jpg"
        );
        assert!(is_online_only(&d.root().join("Trips/b.jpg")));
    }

    #[cfg(windows)]
    #[test]
    fn a_file_in_use_stays_as_it_is() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = Dir::new("busy");
        let a = d.put("a.jpg", "one");
        // (as a program that lets nobody else change it)
        let busy = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(&a)
            .unwrap();
        let e = write_over(&a, b"two").unwrap_err();
        assert_eq!(d.read("a.jpg"), "one", "{e}");
        let e = rename(&d.root(), "a.jpg", "b.jpg").unwrap_err();
        assert!(e.to_string().contains("Another program"), "{e}");
        let e = trash(&a, &d.root(), &home_trash()).unwrap_err();
        assert!(a.exists(), "{e}");
        assert_eq!(
            fs::read_dir(d.root()).unwrap().count(),
            2,
            "nothing is left beside it"
        );
        // it's let go of a moment later: that's waited for
        let t = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(500));
            drop(busy);
        });
        write_over(&a, b"two").unwrap();
        assert_eq!(d.read("a.jpg"), "two");
        t.join().unwrap();
    }

    #[test]
    fn a_copy_of_a_very_long_name_can_be_saved() {
        let d = tempfile::tempdir().unwrap();
        let name = format!("{}.jpg", "照".repeat(83));
        std::fs::write(d.path().join(&name), b"x").unwrap();
        let one = write_beside(d.path(), &name, b"1", "jpg").unwrap();
        let two = write_beside(d.path(), &name, b"2", "jpg").unwrap();
        assert!(one.ends_with(" (edited).jpg") && two.ends_with(" (2).jpg") && one != two);
        assert!(shorter(&"é.".repeat(200), 230).len() <= 230);
        assert_eq!(numbered("a.jpg", 2), "a (2).jpg");
        assert_eq!(edited_name("a (edited)", "png"), "a (edited).png");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_very_long_name_can_be_deleted_and_comes_back() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let name = format!("{}.jpg", "照".repeat(82));
        let f = root.join(&name);
        for _ in 0..2 {
            std::fs::write(&f, b"x").unwrap();
            let t = trash(&f, &root, &d.path().join("Trash")).unwrap();
            assert!(!f.exists() && t.file.extension().is_some_and(|e| e == "jpg"));
            if t.file.to_string_lossy().contains("(2)") {
                assert_eq!(restore(&t, None).unwrap(), f);
            }
        }
        assert!(f.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn what_file_managers_note_stays_with_the_file() {
        use std::os::unix::ffi::OsStrExt;
        let d = tempfile::tempdir_in(".").unwrap();
        let f = d.path().join("1.jpg");
        std::fs::write(&f, b"old").unwrap();
        let path = std::ffi::CString::new(f.as_os_str().as_bytes()).unwrap();
        let (name, stars) = (c"user.baloo.rating", b"8");
        // SAFETY: everything handed over outlives the call, and is as long as said
        let set =
            unsafe { libc::setxattr(path.as_ptr(), name.as_ptr(), stars.as_ptr().cast(), 1, 0) };
        if set != 0 {
            return; // (this drive can't keep them)
        }
        write_over(&f, b"new").unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"new");
        let mut got = [0u8; 8];
        let n = unsafe { libc::getxattr(path.as_ptr(), name.as_ptr(), got.as_mut_ptr().cast(), 8) };
        assert_eq!((n, got[0]), (1, b'8'));
    }

    #[test]
    fn files_from_elsewhere_are_copied_in() {
        let d = Dir::new("add");
        let from = d.0.join("camera");
        fs::create_dir(&from).unwrap();
        let file = from.join("a.jpg");
        fs::write(&file, "one").unwrap();
        let when = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        let dated = |p: &Path| {
            let f = fs::File::options().append(true).open(p).unwrap();
            f.set_modified(when).unwrap();
        };
        dated(&file);
        let add = |dir: &str| add(&d.root(), dir, &file, None, &mut |_| true).unwrap();
        assert_eq!(add("trips/New").as_deref(), Some("Trips/New/a.jpg"));
        assert_eq!(d.read("Trips/New/a.jpg"), "one");
        let there = d.root().join("Trips/New/a.jpg");
        assert_eq!(fs::metadata(&there).unwrap().modified().unwrap(), when);
        // the same one again: not twice; another with its name: beside it
        assert_eq!(add("Trips/New"), None);
        fs::write(&file, "two").unwrap();
        assert_eq!(add("Trips/New").as_deref(), Some("Trips/New/a (2).jpg"));
        assert_eq!(d.read("Trips/New/a.jpg"), "one");
        assert_eq!(add("Trips/New"), None);
        // stopped: nothing is left of it
        let r = super::add(&d.root(), "", &file, None, &mut |_| false).unwrap();
        assert_eq!((r, d.read("a.jpg").as_str()), (None, "nothing"));
        assert!(super::add(&d.root(), "../out", &file, None, &mut |_| true).is_err());
        assert!(super::add(&d.0.join("away"), "", &file, None, &mut |_| true).is_err());
        assert!(!d.0.join("away").exists());
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        let left = |p: PathBuf| fs::read_dir(p).unwrap().count();
        assert_eq!((left(d.root()), left(d.root().join("Trips/New"))), (1, 2));
    }

    #[test]
    fn a_name_onedrive_takes() {
        for (is, good) in [
            ("a.jpg", "a.jpg"),
            ("12:30 trip?.jpg", "12-30 trip-.jpg"),
            (".hidden.jpg", "hidden.jpg"),
            ("con.jpg", "_con.jpg"),
        ] {
            assert_eq!(good_name(is), good);
        }
        let long = good_name(&format!("{}.jpg", "é".repeat(126)));
        assert!(bad_name(&long).is_none() && long.ends_with("é.jpg"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn deleted_files_come_back_as_they_were() {
        let d = Dir::new("trash");
        let a = d.put("Trips/Zoë 100%.jpg", "one");
        let changed = fs::metadata(&a).unwrap().modified().unwrap();
        let t = trash(&a, &d.root(), &d.trash()).unwrap();
        assert!(!a.exists() && t.file.exists());
        let note = fs::read_to_string(d.trash().join("info/Zoë 100%.jpg.trashinfo")).unwrap();
        assert!(note.starts_with("[Trash Info]\nPath=/") && note.contains("Zo%C3%AB%20100%25.jpg"));
        // another of the same name: both are kept
        let b = d.put("Trips/Zoë 100%.jpg", "two");
        let u = trash(&b, &d.root(), &d.trash()).unwrap();
        assert_ne!(t.file, u.file);
        assert_eq!(restore(&t, None).unwrap(), a);
        assert_eq!(d.read("Trips/Zoë 100%.jpg"), "one");
        assert_eq!(fs::metadata(&a).unwrap().modified().unwrap(), changed);
        // its place is taken now: it comes back beside
        let at = restore(&u, None).unwrap();
        assert!(at.ends_with("Zoë 100% (2).jpg"));
        assert_eq!(d.read("Trips/Zoë 100%.jpg"), "one", "not written over");
        assert_eq!(fs::read_dir(d.trash().join("info")).unwrap().count(), 0);
        assert!(restore(&t, None).is_err(), "only once");
        assert!(trash(&d.root().join("Trips"), &d.root(), &d.trash()).is_err());
        assert!(trash(&d.root().join("gone.jpg"), &d.root(), &d.trash()).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_folder_going_away_does_not_stop_undo() {
        let d = Dir::new("folder");
        let t = trash(&d.put("Trips/a.jpg", "a"), &d.root(), &d.trash()).unwrap();
        fs::remove_dir(d.root().join("Trips")).unwrap();
        restore(&t, None).unwrap();
        assert_eq!(d.read("Trips/a.jpg"), "a");
    }

    #[test]
    fn renaming_never_writes_over() {
        let d = Dir::new("rename");
        d.put("Trips/a.jpg", "a");
        d.put("Trips/B.jpg", "b");
        let r = d.root();
        assert_eq!(rename(&r, "Trips/a.jpg", "c.jpg").unwrap(), "Trips/c.jpg");
        for bad in [
            "B.jpg", "b.JPG", "C.jpg", "", "x/y.jpg", "a?.jpg", ".a.jpg", "a.jpg ", "con.jpg",
            "../a.jpg",
        ] {
            assert!(rename(&r, "Trips/c.jpg", bad).is_err(), "{bad}");
        }
        assert_eq!(
            (d.read("Trips/c.jpg"), d.read("Trips/B.jpg")),
            ("a".into(), "b".into())
        );
        assert_eq!(rename(&r, "Trips/c.jpg", "c.jpg").unwrap(), "Trips/c.jpg");
        assert_eq!(
            put_back(&r, "Trips/c.jpg", "Trips/a.jpg").unwrap(),
            "Trips/a.jpg"
        );
    }

    #[test]
    fn moving_keeps_both_and_stays_inside() {
        let d = Dir::new("move");
        d.put("a.jpg", "top");
        d.put("Trips/A.jpg", "there");
        let r = d.root();
        assert_eq!(
            move_to(&r, "a.jpg", "Trips", None).unwrap(),
            "Trips/a (2).jpg"
        );
        assert_eq!(d.read("Trips/A.jpg"), "there");
        assert_eq!(put_back(&r, "Trips/a (2).jpg", "a.jpg").unwrap(), "a.jpg");
        assert_eq!(
            move_to(&r, "a.jpg", "trips", None).unwrap(),
            "Trips/a (2).jpg",
            "the folder there is"
        );
        put_back(&r, "Trips/a (2).jpg", "a.jpg").unwrap();
        assert_eq!(
            move_to(&r, "a.jpg", "New/Deep", None).unwrap(),
            "New/Deep/a.jpg"
        );
        assert_eq!(
            move_to(&r, "New/Deep/a.jpg", "New/Deep", None).unwrap(),
            "New/Deep/a.jpg"
        );
        assert_eq!(move_to(&r, "New/Deep/a.jpg", "", None).unwrap(), "a.jpg");
        link(&d.0, &r.join("out"));
        for bad in ["..", "../x", "out", "out/x", "a|b", "Trips/../.."] {
            assert!(move_to(&r, "a.jpg", bad, None).is_err(), "{bad}");
        }
        assert!(move_to(&r, "gone.jpg", "Empty", None).is_err() && !r.join("Empty").exists());
        assert_eq!(d.read("a.jpg"), "top");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn across_drives_it_is_copied_checked_then_moved() {
        let d = Dir::new("drives");
        // (another drive on every Linux desktop; skipped where it's the same one)
        let shm = Path::new("/dev/shm").join(format!("ddp-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&shm);
        if fs::create_dir(&shm).is_err() || bin::device(&shm).unwrap() == bin::device(&d.0).unwrap()
        {
            let _ = fs::remove_dir_all(&shm);
            return;
        }
        let f = shm.join("a.jpg");
        fs::write(&f, "far").unwrap();
        let to = d.0.join("a.jpg");
        fs::write(&to, "here").unwrap();
        assert_eq!(carry(&f, &to).unwrap_err().kind(), ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&to).unwrap(), "here");
        let to = d.0.join("b.jpg");
        carry(&f, &to).unwrap();
        assert!(!f.exists() && fs::read_to_string(&to).unwrap() == "far");
        // the drive's top is the synced folder itself: its trash would be synced, so the home's
        fs::write(&f, "again").unwrap();
        let t = trash(&f, Path::new("/dev/shm"), &d.trash()).unwrap();
        assert!(t.file.starts_with(d.trash()) && !Path::new("/dev/shm/.Trash-test").exists());
        restore(&t, None).unwrap();
        assert_eq!(fs::read_to_string(&f).unwrap(), "again");
        fs::remove_dir_all(&shm).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_trash_is_listed_and_put_back() {
        let d = tempfile::tempdir().unwrap();
        let (root, home) = (d.path().join("My photos"), d.path().join("Trash"));
        std::fs::create_dir_all(root.join("Été 50%")).unwrap();
        let f = root.join("Été 50%/a b.jpg");
        std::fs::write(&f, "x").unwrap();
        let other = d.path().join("other.jpg");
        std::fs::write(&other, "y").unwrap();
        trash(&f, &root, &home).unwrap();
        trash(&other, d.path(), &home).unwrap();
        let all = trashed(std::slice::from_ref(&root), &home);
        assert_eq!(all.len(), 1, "only what was in Photos' folders");
        assert_eq!(all[0].0.original, f);
        assert!(all[0].1.is_some());
        assert_eq!(restore(&all[0].0, None).unwrap(), f);
        assert!(f.exists() && trashed(&[root], &home).is_empty());
    }
}
