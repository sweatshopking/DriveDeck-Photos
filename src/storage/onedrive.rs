// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! OneDrive: DriveDeck's accounts, with the files of their synced folders, and those someone signed in to
//! here, without DriveDeck: nothing of these is kept on this computer. An account that's in both is one
//! account, DriveDeck's, and either of them can sign out without the other noticing.

use drivedeck_core::tr;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use drivedeck_core::core::{ClientConfig, app_dir};

use super::sources::Source;

/// Every account: DriveDeck's, then those of Photos alone that aren't one of these.
pub fn accounts() -> Vec<Source> {
    let mut all = drivedecks();
    let drives = drives();
    let there: Vec<&String> = all
        .iter()
        .filter(|a| !a.hidden)
        .filter_map(|a| drives.get(&a.id))
        .collect();
    let own: Vec<Source> = own()
        .into_iter()
        .filter(|a| drives.get(&a.id).is_none_or(|d| !there.contains(&d)))
        .collect();
    all.extend(own);
    all
}

/// DriveDeck's accounts, as its settings list them (read only: Photos never writes them).
pub fn drivedecks() -> Vec<Source> {
    accounts_in(&app_dir().join("settings.json"))
}

// ---- OneDrive's own program, on Windows ----

/// A folder that OneDrive's own program keeps the same as online: Photos has no account for it, and
/// needs none.
#[derive(Debug, Clone, PartialEq)]
pub struct Synced {
    pub name: String,
    pub root: PathBuf,
}

/// Those on this computer. (On Linux it's DriveDeck that knows them: they're accounts.)
#[cfg(not(windows))]
pub fn synced_folders() -> Vec<Synced> {
    Vec::new()
}

/// What OneDrive notes of an account: its key, its folder, and its name.
#[cfg(any(windows, test))]
type Noted = (String, Option<String>, Option<String>);

#[cfg(windows)]
pub fn synced_folders() -> Vec<Synced> {
    let said = || -> windows_registry::Result<Vec<Noted>> {
        let all = windows_registry::CURRENT_USER.open(r"Software\Microsoft\OneDrive\Accounts")?;
        let one = |key: String| {
            let of = |what: &str| all.open(&key).and_then(|k| k.get_string(what)).ok();
            (of("UserFolder"), of("DisplayName"), key)
        };
        Ok(all
            .keys()?
            .map(one)
            .map(|(at, name, key)| (key, at, name))
            .collect())
    };
    synced_in(said().unwrap_or_default())
}

/// From what's noted of each account. (Some keys are there with no folder: nobody signed in.)
#[cfg(any(windows, test))]
fn synced_in(all: Vec<Noted>) -> Vec<Synced> {
    let mut out: Vec<Synced> = Vec::new();
    for (key, at, name) in all {
        let Some(root) = at.filter(|a| !a.trim().is_empty()).map(PathBuf::from) else {
            continue;
        };
        if !root.is_absolute() || !root.is_dir() || out.iter().any(|s| s.root == root) {
            continue;
        }
        let name = name.filter(|n| !n.trim().is_empty()).unwrap_or(key);
        out.push(Synced { name, root });
    }
    out
}

// ---- signed in to here ----

/// Where the accounts of Photos alone are, each in a folder of its own.
fn own_dir() -> PathBuf {
    drivedeck_core::core::config_home().join("drivedeck-photos/onedrive")
}

/// Is that one of them?
pub fn is_own(id: &str) -> bool {
    Path::new(id).starts_with(own_dir())
}

fn own() -> Vec<Source> {
    let mut all: Vec<Source> = std::fs::read_dir(own_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter(|d| d.path().join("refresh_token").exists())
        .filter_map(|d| {
            let id = d.path().to_str()?.to_string();
            Some(Source {
                name: match about(&id)["name"].as_str() {
                    Some(n) if !n.is_empty() => n.to_string(),
                    _ => shown_name(Path::new("onedrive"), None, Some(&kind(&id))),
                },
                root: super::empty_place(&id),
                id,
                skip: Vec::new(),
                hidden: false,
            })
        })
        .collect();
    all.sort_by(|a, b| a.id.cmp(&b.id));
    all
}

fn about(id: &str) -> serde_json::Value {
    std::fs::read_to_string(Path::new(id).join("about.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// What it is, once someone signed in: "personal" or "business", and whose.
pub fn set_about(id: &str, kind: &str, name: &str) -> std::io::Result<()> {
    let all = serde_json::json!({"kind": kind, "name": name}).to_string();
    drivedeck_core::core::atomic_write(&Path::new(id).join("about.json"), all.as_bytes())
        .map(|_| ())
}

/// A new folder for someone who's about to sign in. The client is told of a folder for its files, for
/// it always has one: an empty one of Photos' own, in which nothing ever syncs.
pub fn new_own() -> std::io::Result<PathBuf> {
    let dir = (1..)
        .map(|n| own_dir().join(n.to_string()))
        // (one that lost its sign-in has its photos in the library still, and one that was just called off
        // may be about to go)
        .find(|d| !d.exists() && !knows_drive(&d.to_string_lossy()))
        .expect("there's always another number");
    drivedeck_core::core::create_private_dir(&dir)?;
    let place = super::empty_place(&dir.to_string_lossy());
    std::fs::create_dir_all(&place)?;
    std::fs::write(
        dir.join("config"),
        format!("sync_dir = \"{}\"\n", place.display()),
    )?;
    Ok(dir)
}

/// Microsoft takes a sign-in for 90 days, and gives a new one each time it's used. The client keeps
/// those of DriveDeck's accounts new. Nobody does that for one of Photos alone, so it's done here, once a
/// week when it's used. (It didn't work: the one there is goes on, and it's tried again the next time.)
pub fn renew(id: &Path) -> Result<bool, Box<dyn std::error::Error + Send + Sync>> {
    const WEEK: Duration = Duration::from_secs(7 * 24 * 60 * 60);
    let file = id.join("refresh_token");
    if !is_own(&id.to_string_lossy())
        || std::fs::metadata(&file)?
            .modified()?
            .elapsed()
            .unwrap_or_default()
            < WEEK
    {
        return Ok(false);
    }
    let was = std::fs::read_to_string(&file)?;
    #[allow(unused_mut)]
    let mut host = "https://login.microsoftonline.com".to_string();
    #[cfg(feature = "shots")]
    if let Ok(fake) = std::env::var("LODG_TEST_MICROSOFT") {
        host = fake;
    }
    // (as the client asks, and `graph::token`, which only ever reads it)
    let mut answer = ureq::post(format!("{host}/common/oauth2/v2.0/token"))
        .config()
        .timeout_global(Some(Duration::from_secs(30)))
        .build()
        .send_form([
            ("client_id", "d50ca740-c83f-4d1b-b616-12c519384f0c"),
            ("grant_type", "refresh_token"),
            ("refresh_token", was.trim()),
            (
                "redirect_uri",
                &format!("{host}/common/oauth2/nativeclient"),
            ),
            (
                "scope",
                "Files.ReadWrite Files.ReadWrite.All Sites.ReadWrite.All offline_access",
            ),
        ])?;
    let answer: serde_json::Value = answer.body_mut().read_json()?;
    let new = answer["refresh_token"].as_str().unwrap_or_default().trim();
    // (someone may have signed in again meanwhile)
    if new.is_empty() || std::fs::read_to_string(&file)? != was {
        return Ok(false);
    }
    drivedeck_core::core::atomic_write(&file, new.as_bytes())?;
    Ok(true)
}

/// Takes one of Photos alone off this computer.
pub fn forget_own(id: &str) {
    if is_own(id) {
        let _ = std::fs::remove_dir_all(id);
        let _ = std::fs::remove_dir(super::empty_place(id));
        note_drive(id, None);
    }
}

// ---- which is which ----

static DRIVES: Mutex<()> = Mutex::new(());

fn drives_file() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/drives.json")
}

/// The number of each account's top folder at Microsoft, once it's known: the same one is the same drive.
fn drives() -> BTreeMap<String, String> {
    std::fs::read_to_string(drives_file())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Notes which drive an account is. Says whether that's news.
pub fn note_drive(id: &str, top: Option<&str>) -> bool {
    let _one = DRIVES.lock().unwrap_or_else(|e| e.into_inner());
    let mut all = drives();
    let new = match top {
        Some(t) => all.insert(id.into(), t.into()).as_deref() != Some(t),
        None => all.remove(id).is_some(),
    };
    if new {
        let text = serde_json::to_string(&all).unwrap_or_default();
        if let Some(d) = drives_file().parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = drivedeck_core::core::atomic_write(&drives_file(), text.as_bytes());
    }
    new
}

pub fn drive_of(id: &str) -> Option<String> {
    drives().remove(id)
}

pub fn knows_drive(id: &str) -> bool {
    drives().contains_key(id)
}

/// Someone signed in, in a folder of its own, to an account of Photos alone that was here before: that
/// one gets the sign-in, and the folder goes. Gives which one it is.
pub fn signed_in_again(dir: &Path, drive: &str) -> std::io::Result<Option<String>> {
    let id = dir.to_string_lossy();
    let Some(old) = own_with(drive, &id) else {
        return Ok(None);
    };
    let token = |d: &Path| d.join("refresh_token");
    std::fs::rename(token(dir), token(Path::new(&old)))?;
    forget_own(&id);
    Ok(Some(old))
}

/// Another account of Photos alone with this drive.
fn own_with(drive: &str, but: &str) -> Option<String> {
    let mut all = drives().into_iter();
    all.find(|(id, d)| d == drive && id != but && is_own(id) && Path::new(id).is_dir())
        .map(|a| a.0)
}

/// Other names the same drive had here: (before, now). What's yours goes along.
pub fn renamed(now: &[Source]) -> Vec<(String, String)> {
    renamed_in(&drives(), now)
}

fn renamed_in(drives: &BTreeMap<String, String>, now: &[Source]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for a in now {
        let Some(d) = drives.get(&a.id) else { continue };
        for (other, o) in drives {
            if o == d && *other != a.id && !now.iter().any(|n| n.id == *other) {
                out.push((other.clone(), a.id.clone()));
            }
        }
    }
    out
}

/// The folder with the sign-in for an account: its own, else that of the same one in the other app.
pub fn sign_in_of(id: &str) -> Option<PathBuf> {
    let has = |p: &Path| p.join("refresh_token").exists();
    let at = PathBuf::from(id);
    if has(&at) {
        return Some(at);
    }
    let drives = drives();
    let mine = drives.get(id)?;
    drives
        .iter()
        .filter(|(o, d)| *d == mine && *o != id)
        .map(|(o, _)| PathBuf::from(o))
        .find(|p| has(p))
}

/// "personal", "business" or "sharepoint", as DriveDeck knows an account; "" if it doesn't yet.
pub fn kind(id: &str) -> String {
    if is_own(id) {
        return about(id)["kind"].as_str().unwrap_or_default().to_string();
    }
    std::fs::read_to_string(app_dir().join("settings.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| Some(v["accounts"].get(id)?["kind"].as_str()?.to_string()))
        .unwrap_or_default()
}

/// Of all the accounts DriveDeck has, whether they're here or not.
pub fn kinds() -> Vec<String> {
    let text = std::fs::read_to_string(app_dir().join("settings.json")).unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let all = v["accounts"].as_object().into_iter().flatten();
    all.map(|(_, a)| a["kind"].as_str().unwrap_or_default().to_string())
        .collect()
}

fn accounts_in(settings: &Path) -> Vec<Source> {
    let Ok(text) = std::fs::read_to_string(settings) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(map) = v["accounts"].as_object() else {
        return Vec::new();
    };
    // (an account hidden in DriveDeck stays hidden here; it is still told about, so that a folder
    // around it doesn't bring its photos in)
    let hidden = |dir: &str| {
        v["hidden"]
            .as_array()
            .is_some_and(|h| h.iter().any(|x| x.as_str() == Some(dir)))
    };
    map.iter()
        .map(|(confdir, prefs)| {
            let dir = Path::new(confdir);
            let name = shown_name(dir, prefs["name"].as_str(), prefs["kind"].as_str());
            Source {
                id: confdir.clone(),
                name,
                root: ClientConfig::load(dir).sync_dir(),
                skip: Vec::new(),
                hidden: hidden(confdir),
            }
        })
        .collect()
}

/// What an account is called, as DriveDeck decides it: the name it was given, else its kind, else
/// what sets its settings folder apart ("onedrive-work" is "work").
fn shown_name(dir: &Path, name: Option<&str>, kind: Option<&str>) -> String {
    if let Some(n) = name.map(str::trim).filter(|n| !n.is_empty()) {
        return n.to_string();
    }
    let base = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if base == "onedrive" {
        return match kind {
            Some("personal") => tr!("Personal"),
            Some("business") => tr!("Work or school"),
            _ => "OneDrive".into(),
        };
    }
    let rest = base
        .trim_start_matches("onedrive")
        .trim_start_matches(['-', '_', '.']);
    if rest.is_empty() { base } else { rest.into() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Caps, Entry, Storage};
    use std::fs;

    #[test]
    fn a_key_without_a_folder_is_passed_by() {
        let d = tempfile::tempdir().unwrap();
        let at = |n: &str| {
            fs::create_dir_all(d.path().join(n)).unwrap();
            Some(d.path().join(n).to_string_lossy().into_owned())
        };
        let (mine, work) = (at("OneDrive"), at("OneDrive - Contoso"));
        let gone = Some(d.path().join("gone").to_string_lossy().into_owned());
        let found = synced_in(vec![
            ("Business1".into(), None, None),
            ("Personal".into(), mine.clone(), Some(" ".into())),
            ("Business2".into(), work, Some("Contoso".into())),
            ("Business3".into(), gone, Some("Old".into())),
            ("Business4".into(), Some("not/whole".into()), None),
            ("Again".into(), mine, None),
        ]);
        let names: Vec<&str> = found.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Personal", "Contoso"]);
        assert!(found[0].root.ends_with("OneDrive"));
    }

    #[test]
    fn accounts_have_names_people_know_and_hidden_ones_stay_hidden() {
        let n = |dir: &str, name, kind| shown_name(Path::new(dir), name, kind);
        assert_eq!(n("/c/onedrive", Some("Family"), Some("personal")), "Family");
        assert_eq!(n("/c/onedrive", Some("  "), Some("personal")), "Personal");
        assert_eq!(n("/c/onedrive", None, Some("business")), "Work or school");
        assert_eq!(n("/c/onedrive", None, None), "OneDrive");
        assert_eq!(n("/c/onedrive-work", None, None), "work");
        assert_eq!(n("/c/onedrive-", None, None), "onedrive-");

        let f = std::env::temp_dir().join(format!("ddp-hidden-{}.json", std::process::id()));
        fs::write(
            &f,
            r#"{"accounts": {"/c/onedrive": {}, "/c/onedrive-old": {}}, "hidden": ["/c/onedrive-old"]}"#,
        )
        .unwrap();
        let ids: Vec<String> = super::super::sources::chosen(&Default::default(), &accounts_in(&f))
            .into_iter()
            .map(|a| a.id)
            .collect();
        fs::remove_file(&f).unwrap();
        assert_eq!(ids, ["/c/onedrive"]);
    }

    #[test]
    fn one_drive_in_both_apps_is_one_account() {
        // (only the parts that need no home folder: what's the same is told by the drive)
        let s = |id: &str| Source {
            id: id.into(),
            name: String::new(),
            root: "/none".into(),
            skip: Vec::new(),
            hidden: false,
        };
        let drives = BTreeMap::from(
            [("/a", "D1"), ("/own/1", "D1"), ("/b", "D2")].map(|(a, b)| (a.into(), b.into())),
        );
        assert_eq!(
            renamed_in(&drives, &[s("/a"), s("/b")]),
            [("/own/1".to_string(), "/a".to_string())]
        );
        assert_eq!(
            renamed_in(&drives, &[s("/own/1"), s("/b")]),
            [("/a".to_string(), "/own/1".to_string())]
        );
        // (both are there: neither is the other's old name)
        assert!(renamed_in(&drives, &[s("/a"), s("/own/1")]).is_empty());
    }

    #[test]
    fn lists_photos_and_videos_but_not_hidden_or_other_files() {
        let t = std::env::temp_dir().join(format!("ddp-od-{}", std::process::id()));
        let (conf, root) = (t.join("conf"), t.join("OneDrive"));
        fs::create_dir_all(root.join("Pictures/Trip")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::create_dir_all(&conf).unwrap();
        fs::write(
            conf.join("config"),
            format!("sync_dir = \"{}\"\n", root.display()),
        )
        .unwrap();
        for f in [
            "Pictures/Trip/a.JPG",
            "Pictures/b.heic",
            "Pictures/Trip/c.mp4",
            "notes.txt",
            ".hidden/d.jpg",
            "Pictures/.e.jpg",
        ] {
            fs::write(root.join(f), b"x").unwrap();
        }
        let settings = t.join("settings.json");
        fs::write(
            &settings,
            format!(
                r#"{{"accounts": {{{}: {{"name": "Personal"}}}}}}"#,
                serde_json::json!(conf.to_string_lossy())
            ),
        )
        .unwrap();
        let accounts = accounts_in(&settings);
        assert_eq!(accounts.len(), 1);
        let od = &accounts[0];
        assert_eq!((od.name(), od.root.as_path()), ("Personal", root.as_path()));
        let mut seen = Vec::new();
        od.list(&mut |e| seen.push((e.path, e.video))).unwrap();
        seen.sort();
        assert_eq!(
            seen,
            [
                ("Pictures/Trip/a.JPG".into(), false),
                ("Pictures/Trip/c.mp4".into(), true),
                ("Pictures/b.heic".into(), false)
            ]
        );
        assert_eq!(
            od.caps(),
            Caps {
                list: true,
                ..Caps::default()
            }
        );
        assert!(
            od.delete(&Entry {
                path: "x".into(),
                size: 0,
                modified: 0,
                local: None,
                remote_id: None,
                video: false
            })
            .is_err()
        );

        assert!(
            accounts_in(&t.join("missing.json")).is_empty(),
            "no DriveDeck settings: no accounts, no error"
        );
        fs::write(&settings, "{broken").unwrap();
        assert!(accounts_in(&settings).is_empty());
        fs::remove_dir_all(&t).unwrap();
    }
}
