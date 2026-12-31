// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rest of the desktop on Windows: Explorer, the folder picker, the known folders.

use std::io::Result;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_Pictures, SHGetKnownFolderPath, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SystemParametersInfoW,
};
use windows_sys::core::GUID;

use crate::engine::file_types;

/// Explorer itself, wherever Windows is: never something of that name from another folder.
fn explorer() -> Command {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(Path::new(&windows).join("explorer.exe"))
}

/// Shows a file or folder in Explorer, picked out in its folder. It can take a moment: never on the
/// window's thread.
pub fn show_in_file_manager(path: &Path) {
    let Ok(path) = std::path::absolute(path) else {
        return;
    };
    if !path.exists() {
        // (as much of the way there as there is)
        if let Some(dir) = path.ancestors().find(|p| p.is_dir()) {
            let _ = explorer().arg(dir).status();
        }
        return;
    }
    // (Explorer reads this line itself, in its own way. No path on Windows has a quote in it)
    let mut line = std::ffi::OsString::from("/select,\"");
    line.push(&path);
    line.push("\"");
    let _ = explorer().raw_arg(line).status();
}

/// Opens a web page in the browser. Nothing else is opened this way: a file would be run.
pub fn open_link(link: &str) {
    if !is_page(link) {
        return;
    }
    let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain([0]).collect() };
    let (how, link) = (wide("open"), wide(link));
    // SAFETY: both texts end in a zero and live for the call; the rest may be null
    unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            how.as_ptr(),
            link.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
}

fn is_page(link: &str) -> bool {
    url::Url::parse(link).is_ok_and(|u| ["https", "http"].contains(&u.scheme()))
        && !link.contains('\0')
}

/// The Recycle Bin.
pub fn open_bin() {
    let _ = explorer().arg("shell:RecycleBinFolder").status();
}

/// The Pictures folder, wherever it is: OneDrive's backup may have moved it.
pub fn pictures() -> Option<PathBuf> {
    known(&FOLDERID_Pictures)
}

pub fn downloads() -> Option<PathBuf> {
    known(&FOLDERID_Downloads)
}

fn known(which: &GUID) -> Option<PathBuf> {
    let mut at: *mut u16 = std::ptr::null_mut();
    // SAFETY: the text it gives ends in a zero, is read before it's given back, and is given back once,
    // also when it didn't work
    let dir = unsafe {
        let ok = SHGetKnownFolderPath(which, 0, std::ptr::null_mut(), &mut at) >= 0;
        let dir = (ok && !at.is_null()).then(|| {
            let long = (0..).take_while(|i| *at.add(*i) != 0).count();
            std::ffi::OsString::from_wide(std::slice::from_raw_parts(at, long))
        });
        CoTaskMemFree(at.cast());
        dir
    }?;
    Some(PathBuf::from(dir)).filter(|d| d.is_dir())
}

/// Windows is asked for less movement ("Animation effects" is off).
pub fn wants_calm() -> bool {
    let mut on: i32 = 1;
    // SAFETY: it writes one number, which is ours
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) != 0
    };
    ok && on == 0
}

pub fn blur_possible() -> bool {
    false
}

pub fn blur_on() -> bool {
    false
}

/// Asks for a folder with Windows' own picker. None: closed without picking one. It waits for the
/// answer: never on the window's thread.
pub fn pick_folder(title: &str) -> Result<Option<PathBuf>> {
    Ok(rfd::FileDialog::new().set_title(title).pick_folder())
}

fn files(title: &str, photos: &str, all: &str) -> rfd::FileDialog {
    let kinds: Vec<&str> = file_types::all().collect();
    rfd::FileDialog::new()
        .set_title(title)
        .add_filter(photos, &kinds)
        .add_filter(all, &["*"])
}

/// Asks for photos and videos, as many as wanted. `names`: what the two choices of files are called.
pub fn pick_photos(title: &str, photos: &str, all: &str) -> Result<Vec<PathBuf>> {
    Ok(files(title, photos, all).pick_files().unwrap_or_default())
}

/// The same for one of them.
pub fn pick_photo(title: &str, photos: &str, all: &str) -> Result<Option<PathBuf>> {
    Ok(files(title, photos, all).pick_file())
}

/// Keeps the screen on while a video plays (and lets it sleep again when it doesn't).
pub fn awake(on: bool) {
    use std::sync::Mutex;
    use std::sync::mpsc::{Sender, channel};
    use windows_sys::Win32::System::Power::{
        ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
    };
    // (it holds for as long as the thread that asked is there: one of its own)
    static ASK: Mutex<Option<Sender<bool>>> = Mutex::new(None);
    let mut ask = ASK.lock().unwrap_or_else(|e| e.into_inner());
    let to = ask.get_or_insert_with(|| {
        let (to, from) = channel();
        std::thread::spawn(move || {
            while let Ok(on) = from.recv() {
                let what = match on {
                    true => ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED,
                    false => ES_CONTINUOUS,
                };
                // SAFETY: only says what this thread needs
                unsafe { SetThreadExecutionState(what) };
            }
        });
        to
    });
    let _ = to.send(on);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_pages_are_opened() {
        assert!(is_page("https://github.com/a?b=c") && is_page("http://192.168.1.2:8080/x"));
        for bad in [
            r"C:\Windows\System32\calc.exe",
            "file:///C:/Windows/System32/calc.exe",
            "calc.exe",
            "ms-settings:display",
            r"\nas\x.exe",
            "",
            "https://a\0b",
        ] {
            assert!(!is_page(bad), "{bad}");
        }
    }

    #[test]
    fn the_known_folders_are_found() {
        // (a PC may lack one, but what's said is there)
        for d in [pictures(), downloads()].into_iter().flatten() {
            assert!(d.is_absolute() && d.is_dir(), "{}", d.display());
        }
        wants_calm();
    }
}
