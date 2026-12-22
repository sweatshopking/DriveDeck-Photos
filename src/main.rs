// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! DriveDeck Photos. `drivedeck-photos --scan` brings the library up to date without a window and says
//! what it found.

use drivedeck_photos::{library, storage};
use storage::Storage;

fn library_file() -> std::path::PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/library.db")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--scan") {
        if let Err(e) = drivedeck_photos::app::run() {
            eprintln!("Couldn't open the window: {e}");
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
