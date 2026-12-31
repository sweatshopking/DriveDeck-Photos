// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Shares what was found in the photos, and what you chose, with your other computers through the
//! account's own OneDrive folder, once that's turned on (library/results.rs and library/choices.rs
//! have how).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use crate::library::Library;
use crate::library::choices::{Came, Choices, Own};
use crate::library::results::{Shared, root_there};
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
    // (the files go through the folder that DriveDeck keeps in sync)
    !crate::storage::onedrive::is_own(account)
        && matches!(
            crate::storage::onedrive::kind(account).as_str(),
            "personal" | "business"
        )
}

/// Does what's written there get to the other computers? (Not when only some folders sync to this one
/// and that isn't one of them. With rules of its own nothing can be told: it may.)
fn syncs(account: &str) -> bool {
    use drivedeck_core::core::{folder_syncs, read_sync_list};
    read_sync_list(Path::new(account))
        .is_ok_and(|rules| folder_syncs(&rules, &format!("/{FOLDER}")) != Some(false))
}

/// The accounts that share nothing, as that folder doesn't sync to this computer.
pub fn unsynced<'a>(accounts: impl Iterator<Item = &'a String>) -> Vec<String> {
    accounts
        .filter(|a| yours(a) && !syncs(a))
        .cloned()
        .collect()
}

/// Makes the folder online, so that it's there to be picked in DriveDeck.
pub fn make_folder(account: &str) {
    if crate::settings::online()
        && let Err(e) = crate::online::folder_id(account, FOLDER)
    {
        crate::note!("sharing: {}", e.words);
    }
}

/// Something was chosen or changed here since the last round.
static DUE: AtomicBool = AtomicBool::new(true);

pub fn due() {
    DUE.store(true, Ordering::SeqCst);
}

/// When something went wrong: it's tried again a minute later.
static FAILED: Mutex<Option<Instant>> = Mutex::new(None);

/// No round runs while this is held.
pub fn alone() -> MutexGuard<'static, ()> {
    ONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Takes in what the others found and chose, and writes what this one did. Takes a while: not on
/// the window's thread.
pub fn share(library: &Path, places: &[Place]) -> Got {
    let _one = alone();
    let mut got = Got::default();
    // (turned off while this was waiting)
    let st = crate::settings::load();
    if !st.share_results {
        return got;
    }
    DUE.store(false, Ordering::SeqCst);
    // (what the sync brings while this runs is for the next round)
    let before = there(places);
    // (what's private on another computer is known before results are written)
    let done = noted(places).and_then(|()| {
        let chosen = choose(library, places, &st, &mut got.came);
        chosen.and(each(library, places, &st, &mut got.results))
    });
    if let Err(e) = &done {
        crate::note!("sharing: {e}");
    }
    *FAILED.lock().unwrap_or_else(|e| e.into_inner()) = done.err().map(|_| Instant::now());
    let mine = |f: &(PathBuf, u64, SystemTime)| {
        me().is_ok_and(|me| {
            let name = f.0.file_name().unwrap_or_default().to_string_lossy();
            name.starts_with(&me)
        })
    };
    let mut seen: Vec<_> = before.into_iter().filter(|f| !mine(f)).collect();
    seen.extend(there(places).into_iter().filter(mine));
    seen.sort();
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = seen;
    got
}

/// How the shared folders looked: what the last round read, and what it wrote.
static SEEN: Mutex<Vec<(PathBuf, u64, SystemTime)>> = Mutex::new(Vec::new());

/// Is there anything to do: something changed here, or another computer wrote something? (Turned
/// off: what couldn't be taken out of OneDrive then goes now, if it can.)
pub fn wanted(library: &Path, places: &[Place]) -> bool {
    if !crate::settings::load().share_results {
        stop(library);
        return false;
    }
    // (one that's still busy, as the first one can be for long: the next look is soon enough)
    if matches!(ONE.try_lock(), Err(std::sync::TryLockError::WouldBlock)) {
        return false;
    }
    let again = *FAILED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(at) = again {
        return at.elapsed() > Duration::from_secs(60);
    }
    DUE.load(Ordering::SeqCst) || *SEEN.lock().unwrap_or_else(|e| e.into_inner()) != there(places)
}

fn there(places: &[Place]) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut all = Vec::new();
    for (account, root, _) in places.iter().filter(|p| yours(&p.0)) {
        // (seen again once the folder syncs, or doesn't any more)
        let on = syncs(account);
        all.push((root.join(FOLDER), u64::from(on), SystemTime::UNIX_EPOCH));
        if !on {
            continue;
        }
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

/// The accounts and folders something of this computer's may be in, till it's taken out.
fn list() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/shared-to.json")
}

fn listed() -> Vec<(String, PathBuf)> {
    std::fs::read(list())
        .ok()
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

fn note(all: &[(String, PathBuf)]) -> Result<(), Any> {
    if all.is_empty() {
        return match std::fs::remove_file(list()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        };
    }
    drivedeck_core::core::atomic_write(&list(), &serde_json::to_vec(all)?)?;
    Ok(())
}

/// Noted before anything is written there.
fn noted(places: &[Place]) -> Result<(), Any> {
    let old = listed();
    let mut all = old.clone();
    for (account, root, _) in places.iter().filter(|p| yours(&p.0) && syncs(&p.0)) {
        let it = (account.clone(), root.clone());
        if root_there(root) && !all.contains(&it) {
            all.push(it);
        }
    }
    // (its folder was moved: nothing is left in the old one)
    all.retain(|(account, root)| {
        root.exists()
            || !places
                .iter()
                .any(|p| p.0 == *account && p.1 != *root && root_there(&p.1))
    });
    if all == old { Ok(()) } else { note(&all) }
}

/// Is it where what belongs to no account goes: names, albums, settings? Never to a workplace's
/// OneDrive while there's one of your own, or one that isn't known yet, whether it's here or not.
fn is_main(kind: &str, kinds: &[String]) -> bool {
    kind == "personal"
        || (kind == "business" && !kinds.iter().any(|k| k.is_empty() || k == "personal"))
}

fn own(places: &[Place]) -> Vec<Own> {
    let kind = crate::storage::onedrive::kind;
    let kinds = crate::storage::onedrive::kinds();
    places
        .iter()
        .filter(|p| yours(&p.0) && syncs(&p.0))
        .map(|(account, root, out)| Own {
            account: account.clone(),
            folder: root.join(FOLDER).join("Choices"),
            main: is_main(&kind(account), &kinds),
            out: out.clone(),
        })
        .collect()
}

fn choose(library: &Path, places: &[Place], st: &Settings, came: &mut Came) -> Result<(), Any> {
    let (me, lib) = (me()?, Library::open(library)?);
    let places: Vec<Place> = places
        .iter()
        .filter(|(a, root, _)| lib.is_there(a, root) || lib.all_online(a) && root_there(root))
        .cloned()
        .collect();
    let own = own(&places);
    if own.is_empty() {
        return Ok(());
    }
    // (how it all was before the first time, whatever comes of it)
    let before = before(library);
    if !before.exists() {
        lib.copy_yours(&before)?;
    }
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH)?;
    let c = Choices {
        own: &own,
        me: &me,
        people: st.people,
        settings: crate::settings::portable(st),
        now: now.as_millis() as i64,
    };
    lib.share_choices(&c, came)
}

/// A copy of what you chose, from before it was first shared.
pub fn before(library: &Path) -> PathBuf {
    crate::library::yours::beside(library).with_extension("before-sharing.sqlite")
}

/// Takes this computer's files out of OneDrive again. False: some couldn't be reached. They go
/// once they can (`wanted`).
pub fn stop(library: &Path) -> bool {
    if listed().is_empty() {
        return true;
    }
    let _one = alone();
    // (turned on again meanwhile)
    if crate::settings::load().share_results {
        return true;
    }
    let mut left = listed();
    left.retain(|(account, root)| match take_out(library, account, root) {
        Ok(gone) => !gone,
        Err(e) => {
            crate::note!("sharing: {e}");
            true
        }
    });
    note(&left).is_ok() && left.is_empty()
}

fn take_out(library: &Path, account: &str, root: &Path) -> Result<bool, Any> {
    if !root_there(root) {
        return Ok(false);
    }
    let (me, lib) = (me()?, Library::open(library)?);
    let folder = root.join(FOLDER);
    lib.unshare_results(&Shared {
        account,
        root,
        parts: &folder.join("Results"),
        me: &me,
        out: &[],
        faces: false,
        seen: false,
    })?;
    let own = Own {
        account: account.into(),
        folder: folder.join("Choices"),
        main: true,
        out: Vec::new(),
    };
    lib.unshare_choices(&[own], &me)?;
    // (only when it's empty)
    let _ = std::fs::remove_dir(folder);
    Ok(true)
}

type Any = Box<dyn std::error::Error + Send + Sync>;

/// The results of each account. One that doesn't work doesn't keep the others from it.
fn each(library: &Path, places: &[Place], st: &Settings, new: &mut bool) -> Result<(), Any> {
    let (me, lib) = (me()?, Library::open(library)?);
    let mut done = Ok(());
    for (account, root, out) in places.iter().filter(|p| yours(&p.0) && syncs(&p.0)) {
        let s = Shared {
            account,
            root,
            parts: &root.join(FOLDER).join("Results"),
            me: &me,
            out,
            faces: st.people,
            seen: st.content,
        };
        done = done.and(lib.share_results(&s, new));
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_never_go_to_work_while_there_is_one_of_your_own() {
        let kinds = |k: &[&str]| k.iter().map(|k| k.to_string()).collect::<Vec<_>>();
        assert!(is_main("personal", &kinds(&["personal", "business"])));
        assert!(!is_main("business", &kinds(&["personal", "business"])));
        assert!(!is_main("business", &kinds(&["", "business"])));
        assert!(is_main("business", &kinds(&["business", "sharepoint"])));
        assert!(!is_main("sharepoint", &kinds(&["sharepoint"])));
    }
}
