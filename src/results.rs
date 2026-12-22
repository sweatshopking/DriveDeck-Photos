// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shares what was found in the photos, and what you chose, with your other computers through the account's own
//! OneDrive folder, once that's turned on (library/results.rs and library/choices.rs have how).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use crate::library::Library;
use crate::library::choices::{Came, Choices, Own};
use crate::library::results::Shared;
use crate::people::Place;
use crate::settings::Settings;

/// In the account's folder.
const FOLDER: &str = "Apps/DriveDeck Photos";

/// What a round brought from the other computers.
#[derive(Debug, Default)]
pub struct Got {
    /// Something they found in the photos.
    pub results: bool,
    pub came: Came,
}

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

/// Something was chosen or changed here since the last round.
static DUE: AtomicBool = AtomicBool::new(true);

pub fn due() {
    DUE.store(true, Ordering::SeqCst);
}

/// Takes in what the others found and chose, and writes what this one did. Takes a while: not on
/// the window's thread.
pub fn share(library: &Path, places: &[Place]) -> Got {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut got = Got::default();
    // (turned off while this was waiting)
    let st = crate::settings::load();
    if !st.share_results {
        return got;
    }
    DUE.store(false, Ordering::SeqCst);
    each(library, places, &st, |lib, s| {
        got.results |= lib.share_results(s)?;
        Ok(())
    });
    match choose(library, places, &st) {
        Ok(came) => got.came = came,
        Err(e) => eprintln!("choices: {e}"),
    }
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = there(places);
    got
}

/// How the shared folders looked after the last round.
static SEEN: Mutex<Vec<(PathBuf, u64, SystemTime)>> = Mutex::new(Vec::new());

/// Is there anything to do: something changed here, or another computer wrote something?
pub fn wanted(places: &[Place]) -> bool {
    crate::settings::load().share_results
        && (DUE.load(Ordering::SeqCst)
            || *SEEN.lock().unwrap_or_else(|e| e.into_inner()) != there(places))
}

fn there(places: &[Place]) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut all = Vec::new();
    for (_, root, _) in places.iter().filter(|p| yours(&p.0)) {
        for sub in ["Results", "Choices"] {
            let files = std::fs::read_dir(root.join(FOLDER).join(sub));
            for f in files.into_iter().flatten().flatten() {
                if let Ok(m) = f.metadata() {
                    let at = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                    all.push((f.path(), m.len(), at));
                }
            }
        }
    }
    all.sort();
    all
}

fn own(places: &[Place]) -> Vec<Own> {
    let kind = |a: &str| crate::storage::onedrive::kind(a);
    let mine: Vec<&Place> = places.iter().filter(|p| yours(&p.0)).collect();
    // (names, albums and settings don't go to a workplace's OneDrive when there's one of your own)
    let personal = mine.iter().any(|p| kind(&p.0) == "personal");
    mine.into_iter()
        .map(|(account, root, out)| Own {
            account: account.clone(),
            folder: root.join(FOLDER).join("Choices"),
            main: !personal || kind(account) == "personal",
            out: out.clone(),
        })
        .collect()
}

fn choose(library: &Path, places: &[Place], st: &Settings) -> Result<Came, Any> {
    let (me, lib) = (me()?, Library::open(library)?);
    let places: Vec<Place> = places
        .iter()
        .filter(|(a, root, _)| lib.is_there(a, root))
        .cloned()
        .collect();
    let own = own(&places);
    if own.is_empty() {
        return Ok(Came::default());
    }
    // (how it all was before the first time, whatever comes of it)
    let before = before(library);
    if !before.exists() {
        lib.copy_yours(&before)?;
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    lib.share_choices(&Choices {
        own: &own,
        me: &me,
        people: st.people,
        settings: crate::settings::portable(st),
        now: now.as_millis() as i64,
    })
}

/// A copy of what you chose, from before it was first shared.
pub fn before(library: &Path) -> PathBuf {
    crate::library::yours::beside(library).with_extension("before-sharing.sqlite")
}

/// Takes this computer's files out of OneDrive again.
pub fn stop(library: &Path, places: &[Place]) -> bool {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let st = crate::settings::load();
    let mut well = each(library, places, &st, |lib, s| lib.unshare_results(s));
    if let (Ok(me), Ok(lib)) = (me(), Library::open(library)) {
        well &= lib.unshare_choices(&own(places), &me).is_ok();
    }
    for (_, root, _) in places.iter().filter(|p| yours(&p.0)) {
        // (only when it's empty)
        let _ = std::fs::remove_dir(root.join(FOLDER));
    }
    well
}

type Any = Box<dyn std::error::Error + Send + Sync>;

/// True when it worked for all of them.
fn each(
    library: &Path,
    places: &[Place],
    st: &Settings,
    mut how: impl FnMut(&Library, &Shared) -> Result<(), Any>,
) -> bool {
    let (Ok(me), Ok(lib)) = (me(), Library::open(library)) else {
        return false;
    };
    let mut well = true;
    for (account, root, out) in places.iter().filter(|p| yours(&p.0)) {
        let parts: PathBuf = root.join(FOLDER).join("Results");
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
