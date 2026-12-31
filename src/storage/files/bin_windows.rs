// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The Recycle Bin of Windows. Windows itself puts a file there. Where it lies then is read from the note
//! Windows keeps beside each one: that way it can be brought back under another name, too.
//!
//! In `X:\$Recycle.Bin\<who>` a deleted file is `$Rabc123.jpg`, and `$Iabc123.jpg` is its note: a number (2, before
//! Windows 10 it was 1), its size, when it was deleted, and where it was.

use drivedeck_core::tr;
use std::io::{Error, ErrorKind, Result};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::{is_placeholder, name_of, place};

/// A file in the Recycle Bin, and where it was.
#[derive(Debug, Clone)]
pub struct Trashed {
    pub original: PathBuf,
    pub file: PathBuf,
    info: PathBuf,
}

/// (Each drive has its own, and Windows finds it.)
pub fn home_trash() -> PathBuf {
    PathBuf::new()
}

/// What a note says: when it was (Unix seconds), and where the file was.
fn read_note(b: &[u8]) -> Option<(i64, PathBuf)> {
    use std::os::windows::ffi::OsStringExt;
    let number = |at: usize| Some(i64::from_le_bytes(b.get(at..at + 8)?.try_into().ok()?));
    let path = match number(0)? {
        1 => b.get(24..)?,
        2 => {
            let long = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize;
            b.get(28..28usize.checked_add(long.checked_mul(2)?)?)?
        }
        _ => return None,
    };
    let path: Vec<u16> = path
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .take_while(|c| *c != 0)
        .collect();
    let path = PathBuf::from(std::ffi::OsString::from_wide(&path));
    // (tenths of millionths of a second since 1601)
    let when = number(16)? / 10_000_000 - 11_644_473_600;
    path.is_absolute().then_some((when, path))
}

/// The top folder of the drive a file is on. (That can be a folder in another one.)
fn drive_top(file: &Path) -> Result<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Storage::FileSystem::GetVolumePathNameW;
    let path = drivedeck_core::core::wide(file)?;
    let mut out = vec![0u16; path.len().max(260) + 1];
    // SAFETY: a path that ends in a zero, and a buffer as long as said
    if unsafe { GetVolumePathNameW(path.as_ptr(), out.as_mut_ptr(), out.len() as u32) } == 0 {
        return Err(Error::last_os_error());
    }
    out.truncate(out.iter().position(|c| *c == 0).unwrap_or(out.len()));
    Ok(std::ffi::OsString::from_wide(&out).into())
}

/// Every deleted file on a drive whose note can be read (other people's can't), with when that was.
fn all_on(top: &Path) -> impl Iterator<Item = (Trashed, i64)> {
    let whose = std::fs::read_dir(top.join("$Recycle.Bin"));
    let notes = whose.into_iter().flatten().flatten();
    let notes = notes.flat_map(|w| std::fs::read_dir(w.path()).into_iter().flatten().flatten());
    notes.filter_map(|e| {
        let name = e.file_name();
        let rest = name.to_str()?.strip_prefix("$I")?;
        let info = e.path();
        let file = info.with_file_name(format!("$R{rest}"));
        let (when, original) = read_note(&std::fs::read(&info).ok()?)?;
        let it = Trashed {
            original,
            file,
            info,
        };
        Some((it, when))
    })
}

/// Puts one file in the Recycle Bin. Never anything else: where there's no bin, or the file is too big
/// for it, it stays where it is, and the error says so.
pub fn trash(file: &Path, _root: &Path, _home: &Path) -> Result<Trashed> {
    let was = std::fs::symlink_metadata(file)?;
    if !was.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, tr!("It isn't a file.")));
    }
    if is_placeholder(&was) {
        return Err(Error::other(tr!(
            "It's only online, so it isn't deleted from here: it couldn't be brought back. Delete it in Explorer."
        )));
    }
    let file = std::path::absolute(file)?;
    // (the note may say it in another way: a folder can have a short name ("RUNNER~1"), or be reached through a link)
    let real = crate::storage::real(&file);
    let top = drive_top(&real)?;
    // (one after the other: two of the same name in one moment could be taken for each other)
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let there = |t: &Trashed| {
        let is = |f: &Path| t.original.as_os_str().eq_ignore_ascii_case(f.as_os_str());
        is(&file) || is(&real)
    };
    let before: Vec<PathBuf> = (all_on(&top).filter(|(t, _)| there(t)))
        .map(|(t, _)| t.info)
        .collect();
    trash::delete(&file).map_err(why_not)?;
    if std::fs::symlink_metadata(&file).is_ok() {
        return Err(Error::other(tr!("It couldn't be deleted.")));
    }
    let new = all_on(&top)
        .filter(|(t, _)| there(t) && !before.contains(&t.info))
        .max_by_key(|(_, when)| *when);
    #[cfg(test)]
    if let Some((t, _)) = &new {
        gone_after_the_tests(t);
    }
    // (it's in the bin, but its note isn't found: only Explorer can bring it back then)
    Ok(new.map_or_else(
        || Trashed {
            original: file.clone(),
            file: PathBuf::new(),
            info: PathBuf::new(),
        },
        |(t, _)| Trashed {
            original: file.clone(),
            ..t
        },
    ))
}

fn why_not(e: trash::Error) -> Error {
    use windows_sys::Win32::UI::Shell::{
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND, COPYENGINE_E_RECYCLE_FORCE_NUKE,
        COPYENGINE_E_RECYCLE_PATH_TOO_LONG, COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
        COPYENGINE_E_SHARING_VIOLATION_DEST, COPYENGINE_E_SHARING_VIOLATION_SRC,
    };
    const NO_BIN: [i32; 4] = [
        COPYENGINE_E_RECYCLE_BIN_NOT_FOUND,
        COPYENGINE_E_RECYCLE_FORCE_NUKE,
        COPYENGINE_E_RECYCLE_PATH_TOO_LONG,
        COPYENGINE_E_RECYCLE_SIZE_TOO_BIG,
    ];
    const IN_USE: [i32; 2] = [
        COPYENGINE_E_SHARING_VIOLATION_DEST,
        COPYENGINE_E_SHARING_VIOLATION_SRC,
    ];
    match e {
        trash::Error::Os { code, .. } if NO_BIN.contains(&code) => Error::other(tr!(
            "It wasn't deleted: this drive has no recycle bin, or the file is too big for it."
        )),
        trash::Error::Os { code, .. } if IN_USE.contains(&code) => super::in_use(),
        e => Error::other(e.to_string()),
    }
}

/// Brings a file back from the Recycle Bin. If something else has its place by now, that stays, and the
/// file comes back beside it as "name (2)". Says where it is.
/// `name`: what it's called there now. None: as it was.
pub fn restore(t: &Trashed, name: Option<&str>) -> Result<PathBuf> {
    if !t.file.is_file() {
        return Err(ErrorKind::NotFound.into());
    }
    let dir = t.original.parent().ok_or(ErrorKind::InvalidInput)?;
    std::fs::create_dir_all(dir)?;
    let to = place(&t.file, dir, name.unwrap_or(name_of(&t.original)?))?;
    let _ = std::fs::remove_file(&t.info);
    Ok(to)
}

/// The files in the Recycle Bin that were in one of these folders, the latest deleted first, each with
/// when that was (as the clock here showed it).
pub fn trashed(roots: &[PathBuf], _: &Path) -> Vec<(Trashed, Option<chrono::NaiveDateTime>)> {
    // (as they're called here, and as the notes may call them)
    let roots: Vec<(&PathBuf, PathBuf)> = (roots.iter())
        .map(|r| (r, crate::storage::real(r)))
        .collect();
    let mut tops: Vec<PathBuf> = (roots.iter())
        .filter_map(|(_, real)| drive_top(real).ok())
        .collect();
    tops.sort();
    tops.dedup();
    let mut out: Vec<(Trashed, i64)> = tops
        .iter()
        .flat_map(|t| all_on(t))
        .filter_map(|(t, when)| {
            let original = roots.iter().find_map(|(r, real)| {
                let rest = t.original.strip_prefix(r).or(t.original.strip_prefix(real));
                rest.ok().map(|rest| r.join(rest))
            })?;
            Some((Trashed { original, ..t }, when))
        })
        .filter(|(t, _)| t.file.is_file())
        .collect();
    out.sort_by_key(|t| std::cmp::Reverse(t.1));
    let here = |s: i64| {
        let t = chrono::DateTime::from_timestamp(s, 0)?;
        Some(t.with_timezone(&chrono::Local).naive_local())
    };
    out.into_iter().map(|(t, s)| (t, here(s))).collect()
}

/// (What Explorer shows beside a file is in the file itself.)
pub(super) fn same_notes(_: &std::fs::File, _: &std::fs::File) {}

/// The tests use the Recycle Bin of whoever runs them: what they leave in it goes when they're done.
#[cfg(test)]
fn gone_after_the_tests(t: &Trashed) {
    static LEFT: Mutex<Vec<(PathBuf, PathBuf)>> = Mutex::new(Vec::new());
    extern "C" fn clear() {
        for (file, info) in LEFT.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            let _ = std::fs::remove_file(file);
            let _ = std::fs::remove_file(info);
        }
    }
    let mut left = LEFT.lock().unwrap_or_else(|e| e.into_inner());
    if left.is_empty() {
        // SAFETY: a function that's there till the end
        unsafe { libc::atexit(clear) };
    }
    left.push((t.file.clone(), t.info.clone()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_old_and_new_are_read() {
        let path = r"C:\Fotos\Zoë 日本\a.jpg";
        let letters: Vec<u8> = path
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        // (2 January 2026, 03:04:05 UTC)
        let when = (1_767_323_045i64 + 11_644_473_600) * 10_000_000;
        let head = |v: i64| [v.to_le_bytes(), 5i64.to_le_bytes(), when.to_le_bytes()].concat();
        let new = [
            head(2),
            (path.encode_utf16().count() as u32 + 1)
                .to_le_bytes()
                .to_vec(),
            letters.clone(),
        ]
        .concat();
        let old = [head(1), letters.clone(), vec![0; 520 - letters.len()]].concat();
        for note in [&new, &old] {
            assert_eq!(read_note(note), Some((1_767_323_045, PathBuf::from(path))));
        }
        // cut short, damaged, or of a kind that isn't known: nothing, and no crash
        for n in 0..new.len() {
            assert!(read_note(&new[..n]).is_none_or(|(_, p)| p.is_absolute()));
        }
        let mut odd = new.clone();
        odd[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(read_note(&odd).is_none() && read_note(&head(3)).is_none());
    }
}
