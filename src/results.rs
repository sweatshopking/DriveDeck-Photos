// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shares what was found in the photos with your other computers through the account's own
//! OneDrive folder, once that's turned on (library/results.rs has how).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::library::Library;
use crate::library::results::Shared;
use crate::people::Place;

/// In the account's folder.
const FOLDER: &str = "Apps/DriveDeck Photos/Results";

/// One at a time.
static ONE: Mutex<()> = Mutex::new(());

/// This computer's name in the shared folder: made up once, and it says nothing about it.
fn me() -> std::io::Result<String> {
    use std::io::Read;
    let file = drivedeck_core::core::data_home().join("drivedeck-photos/computer");
    let good = |t: &str| t.len() == 12 && t.bytes().all(|b| b.is_ascii_hexdigit());
    if let Ok(t) = std::fs::read_to_string(&file)
        && good(t.trim())
    {
        return Ok(t.trim().to_string());
    }
    let mut b = [0u8; 6];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    let new: String = b.iter().map(|b| format!("{b:02x}")).collect();
    if let Some(d) = file.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&file, &new)?;
    Ok(new)
}

/// Is this one's folder only yours? (In a SharePoint library others would get the faces too. One
/// whose kind isn't known yet waits.)
fn yours(account: &str) -> bool {
    matches!(
        crate::storage::onedrive::kind(account).as_str(),
        "personal" | "business"
    )
}

/// Takes in what the others found and writes what this one did. True when something was new.
/// Takes a while: not on the window's thread.
pub fn share(library: &Path, places: &[Place]) -> bool {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut new = false;
    each(library, places, |lib, s| {
        // (turned off while this was waiting)
        if crate::settings::load().share_results {
            new |= lib.share_results(s)?;
        }
        Ok(())
    });
    new
}

/// Takes this computer's results out of OneDrive again.
pub fn stop(library: &Path, places: &[Place]) -> bool {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    each(library, places, |lib, s| lib.unshare_results(s))
}

type Any = Box<dyn std::error::Error + Send + Sync>;

/// True when it worked for all of them.
fn each(
    library: &Path,
    places: &[Place],
    mut how: impl FnMut(&Library, &Shared) -> Result<(), Any>,
) -> bool {
    let (Ok(me), Ok(lib)) = (me(), Library::open(library)) else {
        return false;
    };
    let st = crate::settings::load();
    let mut well = true;
    for (account, root, out) in places.iter().filter(|p| yours(&p.0)) {
        let parts: PathBuf = root.join(FOLDER);
        let s = Shared {
            account,
            root,
            parts: &parts,
            me: &me,
            out,
            faces: st.people,
            seen: st.content,
        };
        if let Err(e) = how(&lib, &s) {
            eprintln!("results: {e}");
            well = false;
        }
    }
    well
}
