// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The trash of Linux desktops, and the notes file managers there keep beside a file.

use drivedeck_core::core::data_home;
use drivedeck_core::tr;
use std::io::{Error, ErrorKind, Result, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use super::{carry, name_of, numbered, place, shorter};

/// A file in the trash, and where it was.
#[derive(Debug, Clone)]
pub struct Trashed {
    pub original: PathBuf,
    pub file: PathBuf,
    info: PathBuf,
}

/// The desktop's own trash.
pub fn home_trash() -> PathBuf {
    data_home().join("Trash")
}

pub(super) fn device(p: &Path) -> Result<u64> {
    Ok(std::fs::symlink_metadata(p)?.dev())
}

/// The top folder of the drive a file is on.
fn drive_top(file: &Path) -> Result<PathBuf> {
    let dev = device(file)?;
    let mut top = file.parent().unwrap_or(file).to_path_buf();
    while let Some(up) = top.parent() {
        if device(up)? != dev {
            break;
        }
        top = up.to_path_buf();
    }
    Ok(top)
}

fn private_dir(p: &Path) -> Result<()> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(p)
}

/// As the trash's notes want a path: everything but plain characters as %XX.
fn escaped(p: &Path) -> String {
    use std::os::unix::ffi::OsStrExt;
    let mut out = String::new();
    for &b in p.as_os_str().as_bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Puts one file in the trash (freedesktop.org's rules, so every file manager can bring it back).
/// `root`: the synced folder. A trash inside it would only be synced too, so then, and when the
/// drive can't have one, the file goes to the home folder's trash.
pub fn trash(file: &Path, root: &Path, home: &Path) -> Result<Trashed> {
    if !std::fs::symlink_metadata(file)?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, tr!("It isn't a file.")));
    }
    private_dir(home)?;
    if device(home)? == device(file)? {
        return put_in(file, home, file);
    }
    let top = drive_top(file)?;
    // SAFETY: only asks who is running this
    let own = top.join(format!(".Trash-{}", unsafe { libc::getuid() }));
    if !own.starts_with(root) && private_dir(&own).is_ok() {
        let from = file.strip_prefix(&top).unwrap_or(file);
        return put_in(file, &own, from);
    }
    put_in(file, home, file)
}

fn put_in(file: &Path, trash: &Path, noted: &Path) -> Result<Trashed> {
    let (files, infos) = (trash.join("files"), trash.join("info"));
    private_dir(&files)?;
    private_dir(&infos)?;
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or(ErrorKind::InvalidInput)?;
    let note = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        escaped(noted),
        chrono::Local::now().format("%Y-%m-%dT%H:%M:%S")
    );
    // (with its number and ".trashinfo" it still has to be a name a drive takes; the note has all of it)
    let short = shorter(name, 230);
    for n in 1..10_000 {
        let name = if n == 1 {
            short.clone()
        } else {
            numbered(&short, n)
        };
        let info = infos.join(format!("{name}.trashinfo"));
        // (making the note claims the name, as the rules say)
        let mut f = match std::fs::File::create_new(&info) {
            Ok(f) => f,
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        let to = files.join(&name);
        let done = f
            .write_all(note.as_bytes())
            .and_then(|()| f.sync_all())
            .and_then(|()| carry(file, &to));
        match done {
            Ok(()) => {
                return Ok(Trashed {
                    original: file.to_path_buf(),
                    file: to,
                    info,
                });
            }
            Err(e) => {
                let _ = std::fs::remove_file(&info);
                if e.kind() != ErrorKind::AlreadyExists {
                    return Err(e);
                }
            }
        }
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// Brings a file back from the trash. If something else has its place by now, that stays, and
/// the file comes back beside it as "name (2)". Says where it is.
/// `name`: what it's called there now. None: as it was.
pub fn restore(t: &Trashed, name: Option<&str>) -> Result<PathBuf> {
    let dir = t.original.parent().ok_or(ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let to = place(&t.file, dir, name.unwrap_or(name_of(&t.original)?))?;
    let _ = std::fs::remove_file(&t.info);
    Ok(to)
}

/// "%20" and the like as they were.
fn unescaped(s: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let two = s
            .get(i + 1..i + 3)
            .filter(|_| b[i] == b'%')
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(two.unwrap_or(b[i]));
        i += if two.is_some() { 3 } else { 1 };
    }
    std::ffi::OsString::from_vec(out).into()
}

/// The files in this PC's trash that were in one of these folders, the latest deleted first, each
/// with when that was (as the clock here showed it).
pub fn trashed(roots: &[PathBuf], home: &Path) -> Vec<(Trashed, Option<chrono::NaiveDateTime>)> {
    let mut places = vec![(home.to_path_buf(), PathBuf::from("/"))];
    for r in roots {
        // (a folder on another drive has its trash there)
        if let Ok(top) = drive_top(&r.join("x")).or_else(|_| drive_top(r)) {
            // SAFETY: only asks who is running this
            let own = top.join(format!(".Trash-{}", unsafe { libc::getuid() }));
            if !places.iter().any(|p| p.0 == own) {
                places.push((own, top));
            }
        }
    }
    let mut out = Vec::new();
    for (trash, top) in places {
        for e in std::fs::read_dir(trash.join("info"))
            .into_iter()
            .flatten()
            .flatten()
        {
            let info = e.path();
            let (Some(name), Ok(note)) = (
                info.file_stem().map(|n| trash.join("files").join(n)),
                std::fs::read_to_string(&info),
            ) else {
                continue;
            };
            let line = |k: &str| note.lines().find_map(|l| l.strip_prefix(k));
            let Some(original) = line("Path=").map(|p| top.join(unescaped(p))) else {
                continue;
            };
            let ours = roots.iter().any(|r| original.starts_with(r));
            // (a path that climbs out again isn't one a trash writes)
            let odd = original
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
            if !ours || odd || !std::fs::symlink_metadata(&name).is_ok_and(|m| m.is_file()) {
                continue;
            }
            let when = line("DeletionDate=").and_then(|d| {
                chrono::NaiveDateTime::parse_from_str(d.trim(), "%Y-%m-%dT%H:%M:%S").ok()
            });
            out.push((
                Trashed {
                    original,
                    file: name,
                    info,
                },
                when,
            ));
        }
    }
    out.sort_by_key(|t| std::cmp::Reverse(t.1));
    out
}

/// The stars, tags and comments file managers keep beside a file's content go along to another one.
/// (As far as its drive can keep them.)
pub(super) fn same_notes(from: &std::fs::File, to: &std::fs::File) {
    use std::os::fd::AsRawFd;
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    let mut names = vec![0u8; 64 << 10];
    // SAFETY: (all of these) the buffer is ours and as long as said, and both files are open
    let n = unsafe { libc::flistxattr(from, names.as_mut_ptr().cast(), names.len()) };
    names.truncate(usize::try_from(n).unwrap_or(0));
    for name in names.split_inclusive(|b| *b == 0) {
        let Ok(name) = std::ffi::CStr::from_bytes_with_nul(name) else {
            continue;
        };
        if !name.to_bytes().starts_with(b"user.") {
            continue;
        }
        let mut value = vec![0u8; 64 << 10];
        let n =
            unsafe { libc::fgetxattr(from, name.as_ptr(), value.as_mut_ptr().cast(), value.len()) };
        if let Ok(n) = usize::try_from(n) {
            unsafe { libc::fsetxattr(to, name.as_ptr(), value.as_ptr().cast(), n, 0) };
        }
    }
}
