// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The rest of the desktop on Windows: Explorer, the folder picker, the known folders.

use std::ffi::OsStr;
use std::io::Result;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MONITORINFO,
    MonitorFromPoint, MonitorFromRect,
};
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, GetDpiForMonitor, MDT_EFFECTIVE_DPI,
};
use windows_sys::Win32::UI::Shell::{
    FOLDERID_Downloads, FOLDERID_Pictures, SHGetKnownFolderPath, ShellExecuteW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SystemParametersInfoW, WS_OVERLAPPEDWINDOW,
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

/// Opens a file of Photos' own with the app Windows has for its kind. False: there's none, or it couldn't.
/// Never for files of others, as some kinds would be run.
pub fn open_file(file: &Path) -> bool {
    use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
    // SAFETY: only sets this thread up, as some apps are started through it (when it is already, that's fine)
    unsafe { CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) };
    open(file.as_os_str())
}

/// The paper that's usual where this PC is: US Letter, rather than A4?
pub fn letter_paper() -> bool {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_IPAPERSIZE, LOCALE_RETURN_NUMBER,
    };
    let mut size = 0u32;
    // SAFETY: asked for a number, it fills in one: as long as two letters, and it's ours. (No name: this person's own)
    let got = unsafe {
        GetLocaleInfoEx(
            std::ptr::null(),
            LOCALE_IPAPERSIZE | LOCALE_RETURN_NUMBER,
            (&raw mut size).cast(),
            2,
        )
    };
    // (1: Letter, 5: Legal, 8: A3, 9: A4)
    got != 0 && size == 1
}

/// How much memory programs can still have, in bytes, with what can be moved out of it.
pub fn free_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain numbers, and it says itself how long it is
    let mut all: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    all.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut all) } != 0).then_some(all.ullAvailPageFile)
}

/// Opens a web page in the browser. Nothing else is opened this way: a file would be run.
pub fn open_link(link: &str) {
    if is_page(link) {
        open(link.as_ref());
    }
}

/// The page of one thing in Microsoft's Store: in the Store itself, or in the browser where there's none (it can be taken away).
pub fn open_store(id: &str) {
    if windows_registry::CLASSES_ROOT
        .open("ms-windows-store")
        .is_ok()
    {
        open(format!("ms-windows-store://pdp/?ProductId={id}").as_ref());
    } else {
        open(format!("https://apps.microsoft.com/detail/{id}").as_ref());
    }
}

/// Did it?
fn open(what: &OsStr) -> bool {
    let wide = |s: &OsStr| -> Vec<u16> { s.encode_wide().chain([0]).collect() };
    let (how, what) = (wide("open".as_ref()), wide(what));
    // SAFETY: both texts end in a zero and live for the call; the rest may be null
    let said = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            how.as_ptr(),
            what.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // (up to 32 it's an error, as since the first Windows)
    said as isize > 32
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

/// How much room there is for what's inside a window, on the screen that Windows opens one on: without the taskbar, and without the
/// window's own frame. (As the window counts: one of these is more than one dot on a screen that's set to be larger.)
pub fn room() -> Option<(f32, f32)> {
    let style = WS_OVERLAPPEDWINDOW;
    // SAFETY: places for the answers, which are only read when it says that it went well
    unsafe {
        let main = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let (mut dots, mut same) = (96u32, 96u32);
        if GetDpiForMonitor(main, MDT_EFFECTIVE_DPI, &mut dots, &mut same) != 0 {
            return None;
        }
        let mut frame = std::mem::zeroed::<RECT>();
        if AdjustWindowRectExForDpi(&mut frame, style, 0, 0, dots) == 0 {
            return None;
        }
        let area = free_of(main)?;
        let scale = dots as f32 / 96.0;
        let room = |all: i32, frame: i32| (all - frame) as f32 / scale;
        Some((
            room(area[2], frame.right - frame.left),
            room(area[3], frame.bottom - frame.top),
        ))
    }
}

/// The part of a screen that the taskbar leaves free: x, y, width, height. The screen is the one with most of this window on it.
pub fn free_area(window: [i32; 4]) -> Option<[i32; 4]> {
    let [x, y, w, h] = window;
    let r = RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    };
    // SAFETY: it only looks at it
    free_of(unsafe { MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST) })
}

fn free_of(screen: HMONITOR) -> Option<[i32; 4]> {
    // SAFETY: a place for the answer that says how big it is
    unsafe {
        let mut i = std::mem::zeroed::<MONITORINFO>();
        i.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(screen, &mut i) == 0 {
            return None;
        }
        let r = i.rcWork;
        let free = [r.left, r.top, r.right - r.left, r.bottom - r.top];
        (free[2] > 0 && free[3] > 0).then_some(free)
    }
}

/// How big a window gets that would like to be `wanted`, and how small it may be made, in that much room.
pub fn fitting(room: (f32, f32), wanted: (f32, f32)) -> ((f32, f32), (f32, f32)) {
    // (never nothing at all, whatever Windows says)
    let room = (room.0.max(320.0).floor(), room.1.max(240.0).floor());
    let least = (room.0.min(900.0), room.1.min(600.0));
    let size = (wanted.0.min(room.0), wanted.1.min(room.1));
    ((size.0.max(least.0), size.1.max(least.1)), least)
}

/// Where a window goes so that all of it is in the free part of its screen: where it is, if it can stay there. One that's too big for it
/// has its top and left there, where its title is.
pub fn inside(free: [i32; 4], window: [i32; 4]) -> (i32, i32) {
    let to = |at: i32, size: i32, from: i32, room: i32| at.min(from + room - size).max(from);
    (
        to(window[0], window[2], free[0], free[2]),
        to(window[1], window[3], free[1], free[3]),
    )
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

    /// (It opens a PDF viewer: DDP_PDF is a file for it. Without one it's asked for a file that isn't there.)
    #[test]
    #[ignore = "opens a window"]
    fn a_pdf_opens_in_its_app() {
        let file = std::env::var_os("DDP_PDF");
        println!("Letter: {}", letter_paper());
        assert_eq!(
            open_file(Path::new(
                file.as_deref().unwrap_or("not there.pdf".as_ref())
            )),
            file.is_some()
        );
    }

    #[test]
    fn a_window_fits_the_screen() {
        // 1920 x 1080 at 150%, with the taskbar and the title taken off
        let small = (1264.0, 651.7);
        assert_eq!(
            fitting(small, (1280.0, 800.0)),
            ((1264.0, 651.0), (900.0, 600.0))
        );
        // 1366 x 768 at 150%: smaller than Photos would otherwise be
        let tiny = (894.0, 443.0);
        assert_eq!(fitting(tiny, (1280.0, 800.0)), (tiny, tiny));
        // where there's room it's as it was left
        let large = (3400.0, 1400.0);
        assert_eq!(fitting(large, (1600.0, 1000.0)).0, (1600.0, 1000.0));
        assert_eq!(fitting(large, (1280.0, 800.0)).1, (900.0, 600.0));
        // this PC's own: whatever it is, it's some
        let (w, h) = room().unwrap();
        assert!(w > 300.0 && h > 200.0, "{w} x {h}");
    }

    #[test]
    fn a_window_stays_on_its_screen() {
        // (a taskbar at the top, on a screen left of the main one)
        let free = [-1920, 40, 1920, 1040];
        assert_eq!(
            inside(free, [-1800, 100, 1200, 800]),
            (-1800, 100),
            "it's fine there"
        );
        assert_eq!(inside(free, [-1000, 600, 1200, 800]), (-1200, 280));
        assert_eq!(
            inside(free, [-1800, 100, 2000, 1200]),
            (-1920, 40),
            "too big"
        );
    }
}
