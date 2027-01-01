// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Opens the libraries Photos does without until they're needed: libheif, mpv's and libraw. On Linux they're the system's. On Windows
//! no system has them: they come with Photos, in the folder `lib` beside it, and are looked for there and nowhere else. (Windows
//! would look in many places, and in one of them somebody could have put another file of that name.)

use libloading::Library;

/// `system`: what it's called on Linux, the best first. `ours`: the file that comes with Photos on Windows.
pub fn open(system: &[String], ours: &str) -> Option<Library> {
    #[cfg(not(windows))]
    {
        let _ = ours;
        // SAFETY: opening these only runs their own start, which does nothing of note
        system.iter().find_map(|n| unsafe { Library::new(n) }.ok())
    }
    #[cfg(windows)]
    {
        let _ = system;
        open_in(&folder()?, ours)
    }
}

/// Where they are: beside the program. (A build for developing can be told of another place.)
#[cfg(windows)]
fn folder() -> Option<std::path::PathBuf> {
    if cfg!(debug_assertions)
        && let Some(d) = std::env::var_os("DDP_LIBS").map(std::path::PathBuf::from)
    {
        return Some(d).filter(|d| d.is_absolute());
    }
    Some(std::env::current_exe().ok()?.parent()?.join("lib"))
}

#[cfg(windows)]
fn open_in(folder: &std::path::Path, name: &str) -> Option<Library> {
    use libloading::os::windows::{
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as Windows,
    };
    let at = folder.join(name);
    if !at.is_absolute() || !at.is_file() {
        return None;
    }
    // (what it needs itself comes from the same folder, or is Windows' own)
    let from = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
    // SAFETY: as above; and it's the very file that came with Photos
    match unsafe { Windows::load_with_flags(&at, from) } {
        Ok(l) => Some(l.into()),
        Err(e) => {
            crate::note!("{} can't be opened: {e}", crate::log::own(at.display()));
            None
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn only_what_came_with_photos_is_opened() {
        let d = tempfile::tempdir().unwrap();
        // one that every Windows has, and would find by its name alone
        let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let file = system.join("System32").join("version.dll");
        assert!(file.is_file());
        assert!(
            open_in(d.path(), "version.dll").is_none(),
            "not in our folder"
        );
        assert!(open_in(std::path::Path::new("lib"), "version.dll").is_none());
        std::fs::copy(&file, d.path().join("version.dll")).unwrap();
        let l = open_in(d.path(), "version.dll").expect("it's there now");
        // SAFETY: only looked up, never called
        let f = unsafe { l.get::<unsafe extern "C" fn()>(b"GetFileVersionInfoW\0") };
        assert!(f.is_ok());
        l.close().unwrap();
        std::fs::write(d.path().join("bad.dll"), "no library").unwrap();
        assert!(open_in(d.path(), "bad.dll").is_none());
    }
}
