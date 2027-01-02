// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! DriveDeck Photos. `drivedeck-photos --scan` brings the library up to date without a window and says
//! what it found; `drivedeck-photos <photo or folder>` opens that.

// (no black window beside Photos' own; what's asked for on a command line is said there: `say_there`)
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use drivedeck_photos::{library, storage};
use storage::Storage;

fn library_file() -> std::path::PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/library.db")
}

/// A program with a window has nowhere to write to on Windows: this gives it the command line it was
/// started from, if it was. (Where the answer goes into a file or another program, it has that already.)
#[cfg(windows)]
fn say_there() {
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
    // SAFETY: nothing else runs yet; without a command line it only says so
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

#[cfg(not(windows))]
fn say_there() {}

fn main() {
    // SAFETY: nothing else runs yet
    unsafe { drivedeck_core::core::forget_other_appimage() };
    drivedeck_photos::words::start();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a.starts_with("--")) {
        say_there();
    }
    if args.first().is_some_and(|a| a == "--version") {
        println!("DriveDeck Photos {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    // (what this system has of what's looked for when it's needed)
    if args.first().is_some_and(|a| a == "--check") {
        use drivedeck_photos::need::{Kind, works};
        let say = |there: bool| if there { "yes" } else { "no" };
        println!("DriveDeck Photos {}", env!("CARGO_PKG_VERSION"));
        // (Windows' own part for them doesn't come with Photos: that it isn't there is no fault)
        #[cfg(windows)]
        let heic = match drivedeck_photos::need::help(Kind::Heic).store {
            true if !works(Kind::Heic) => "not yet, Windows lacks its HEVC Video Extensions",
            _ => say(works(Kind::Heic)),
        };
        #[cfg(not(windows))]
        let heic = say(works(Kind::Heic));
        println!("HEIC photos: {heic}");
        println!("AVIF photos: {}", say(works(Kind::Avif)));
        println!("Videos (mpv's library): {}", say(works(Kind::Video)));
        let raw = drivedeck_photos::engine::raw::develops();
        println!("RAW photos at full size (libraw): {}", say(raw));
        return;
    }
    // (the private place's password was forgotten: the next opening asks for a new one)
    if args.first().is_some_and(|a| a == "--forget-password") {
        match library::Library::open(&library_file()).and_then(|l| l.forget_password()) {
            Ok(true) => {
                println!("The next time you open the private place, you choose a new password.")
            }
            Ok(false) => println!("There's no password."),
            Err(e) => {
                eprintln!("That didn't work: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.first().map(String::as_str) != Some("--scan") {
        // (a photo or a folder to open: "Open in Photos")
        let open = args.first().map(std::path::PathBuf::from);
        // (pictures for checks leave the real one alone)
        if cfg!(not(feature = "shots")) {
            drivedeck_photos::log::start();
        }
        let ended = drivedeck_photos::app::run(open);
        if let Err(e) = &ended {
            drivedeck_photos::note!("Couldn't open the window: {e}");
        }
        drivedeck_photos::log::end();
        if ended.is_err() {
            std::process::exit(1);
        }
        return;
    }
    let lib = match library::Library::open(&library_file()) {
        Ok(l) => l,
        Err(e) => {
            eprintln!(
                "Couldn't open the library at {}: {e}",
                library_file().display()
            );
            std::process::exit(1);
        }
    };
    let accounts = storage::sources::current();
    if accounts.is_empty() {
        println!("No accounts or folders are turned on. Choose them in Options.");
        return;
    }
    for a in &accounts {
        let started = std::time::Instant::now();
        match library::scan::scan(&lib, a, &mut || {}) {
            Ok(c) => println!(
                "{}: {} found, {} read, {} gone ({:.1} s)",
                a.name(),
                c.seen,
                c.read,
                c.forgotten,
                started.elapsed().as_secs_f64()
            ),
            Err(e) => println!("{}: {e}", a.name()),
        }
    }
    if let Ok((photos, videos)) = lib.count() {
        println!("Library: {photos} photos, {videos} videos");
    }
}
