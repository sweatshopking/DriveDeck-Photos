// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What Photos looks at: DriveDeck's accounts that are turned on, and folders added by hand, each
//! without the folders that were left out.

use drivedeck_core::tr;
use std::path::{Path, PathBuf};

use super::{Caps, Entry, Result, Storage, real};
use crate::engine::file_types;
use crate::settings::Settings;

/// Added folders' ids start with this; accounts' are the path of their settings.
const ADDED: &str = "folder:";

/// One folder of photos on this computer.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub root: PathBuf,
    /// Folders in it that are left out, as "Trips/North/"; "Trips/*" is only the photos in Trips itself.
    pub skip: Vec<String>,
    /// Hidden in DriveDeck: never shown here either.
    pub hidden: bool,
}

impl Source {
    pub fn added(folder: &str) -> Self {
        let root = PathBuf::from(folder);
        let name = root
            .file_name()
            .map_or(folder.into(), |n| n.to_string_lossy().into_owned());
        Source {
            id: format!("{ADDED}{folder}"),
            name,
            root,
            skip: Vec::new(),
            hidden: false,
        }
    }

    /// Whether a path in it ("Trips/a.jpg") is left out.
    pub fn skips(&self, path: &str) -> bool {
        is_out(&self.skip, path)
    }

    /// Whether it shows a folder's photos.
    fn covers(&self, folder: &Path) -> bool {
        real(folder)
            .strip_prefix(real(&self.root))
            .is_ok_and(|r| !self.skips(&as_prefix(r)))
    }
}

/// Whether a path ("Trips/a.jpg", or a folder's "Trips/") is in what's left out: a whole folder,
/// or, as "Trips/*", only what's in it but not in its subfolders.
pub fn is_out(skip: &[String], path: &str) -> bool {
    skip.iter().any(|s| match s.strip_suffix('*') {
        // (a folder always ends in "/", so this can't be one with a * in its name)
        Some(folder) => path
            .strip_prefix(folder)
            .is_some_and(|rest| !rest.is_empty() && !rest.contains('/')),
        None => path.starts_with(s.as_str()),
    })
}

/// The folder added by hand that an id stands for.
pub fn added_folder(id: &str) -> Option<&str> {
    id.strip_prefix(ADDED)
}

/// Windows marks what isn't for people: hidden files, and its own (the Recycle Bin, for one).
#[cfg(windows)]
fn is_hidden(e: &walkdir::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};
    e.metadata()
        .is_ok_and(|m| m.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0)
}

/// (On Linux the dot says it all.)
#[cfg(not(windows))]
fn is_hidden(_: &walkdir::DirEntry) -> bool {
    false
}

/// "Trips/North" -> "Trips/North/"; the top folder is "".
fn as_prefix(p: &Path) -> String {
    let s = super::key(p);
    if s.is_empty() {
        String::new()
    } else {
        format!("{s}/")
    }
}

/// The accounts whose folder is inside this one's.
fn inside(a: &Source, accounts: &[Source]) -> Vec<String> {
    let top = real(&a.root);
    accounts
        .iter()
        .filter_map(|acc| {
            let real = real(&acc.root);
            let inside = real.strip_prefix(&top).ok()?;
            (!inside.as_os_str().is_empty()).then(|| as_prefix(inside))
        })
        .collect()
}

/// What the settings say to look at. `accounts`: all of DriveDeck's. No photo comes up twice: a
/// folder inside another source is left to that one, and an added folder never brings in an
/// account that's in it (that has its own switch).
pub fn chosen(settings: &Settings, accounts: &[Source]) -> Vec<Source> {
    let left_out = |id: &str| -> Vec<String> {
        settings
            .left_out
            .iter()
            .filter(|(a, _)| a == id)
            .map(|(_, f)| f.clone())
            .collect()
    };
    let mut out: Vec<Source> = accounts
        .iter()
        .filter(|a| !a.hidden && !settings.accounts_off.contains(&a.id))
        .cloned()
        .map(|mut a| {
            a.skip = left_out(&a.id);
            a.skip.extend(inside(&a, accounts));
            a
        })
        .collect();
    let mut added: Vec<Source> = settings.folders.iter().map(|f| Source::added(f)).collect();
    // (the outer folders first: the ones inside are then seen to be covered)
    added.sort_by_key(|a| real(&a.root).components().count());
    for mut a in added {
        if out.iter().any(|s| s.covers(&a.root)) {
            continue;
        }
        a.skip = left_out(&a.id);
        a.skip.extend(inside(&a, accounts));
        out.push(a);
    }
    out
}

/// Whether a folder's photos show already.
pub fn shows(settings: &Settings, accounts: &[Source], folder: &Path) -> bool {
    chosen(settings, accounts).iter().any(|s| s.covers(folder))
}

/// What Photos looks at now.
pub fn current() -> Vec<Source> {
    chosen(&crate::settings::load(), &super::accounts())
}

/// Adds a folder by hand, or brings it back when it was left out. The error is for the user.
pub fn add_folder(
    settings: &mut Settings,
    accounts: &[Source],
    folder: &Path,
) -> std::result::Result<(), String> {
    let folder = real(folder);
    if !folder.is_dir() || folder.parent().is_none() {
        return Err(tr!("Pick a folder with photos in it."));
    }
    let Some(text) = folder.to_str() else {
        return Err(tr!("That folder's name can't be read."));
    };
    let now = chosen(settings, accounts);
    // (it's shown, but for the photos in it that aren't in a subfolder: those come back)
    for s in &now {
        if let Ok(r) = folder.strip_prefix(real(&s.root)) {
            let loose = format!("{}*", as_prefix(r));
            let before = settings.left_out.len();
            settings
                .left_out
                .retain(|(a, f)| !(*a == s.id && *f == loose));
            if settings.left_out.len() != before && s.covers(&folder) {
                return Ok(());
            }
        }
    }
    if let Some(s) = now.iter().find(|s| s.covers(&folder)) {
        return Err(tr!("That folder is in Photos already, in {}.", s.name));
    }
    for s in &now {
        if let Ok(r) = folder.strip_prefix(real(&s.root)) {
            let p = as_prefix(r);
            let before = settings.left_out.len();
            settings.left_out.retain(|(a, f)| !(*a == s.id && *f == p));
            if settings.left_out.len() != before {
                return Ok(());
            }
        }
    }
    if !settings.folders.iter().any(|f| f == text) {
        settings.folders.push(text.to_string());
    }
    Ok(())
}

/// Leaves out a folder ("Trips/"), or the whole source (""): an account is turned off, a folder
/// added by hand is taken off the list. No file is touched.
pub fn leave_out(settings: &mut Settings, id: &str, prefix: &str) {
    if !prefix.is_empty() {
        settings
            .left_out
            .retain(|(a, f)| !(a == id && f.starts_with(prefix)));
        settings.left_out.push((id.into(), prefix.into()));
    } else if let Some(folder) = added_folder(id) {
        settings.folders.retain(|f| f != folder);
        settings.left_out.retain(|(a, _)| a != id);
    } else if !settings.accounts_off.iter().any(|a| a == id) {
        settings.accounts_off.push(id.into());
    }
}

/// Takes back what one step made of a list (`old` became `new`), whatever else changed since.
pub fn step_back<T: PartialEq + Clone>(now: &mut Vec<T>, old: &[T], new: &[T]) {
    now.retain(|x| old.contains(x) || !new.contains(x));
    for x in old {
        if !new.contains(x) && !now.contains(x) {
            now.push(x.clone());
        }
    }
}

/// Leaves out only the photos that are in a folder itself ("" = the top), not in its subfolders.
pub fn leave_out_loose(settings: &mut Settings, id: &str, prefix: &str) {
    let it = (id.to_string(), format!("{prefix}*"));
    if !settings.left_out.contains(&it) {
        settings.left_out.push(it);
    }
}

/// Leaves out a folder on this computer, wherever it's shown.
pub fn leave_out_path(
    settings: &mut Settings,
    accounts: &[Source],
    folder: &Path,
) -> std::result::Result<(), String> {
    let now = chosen(settings, accounts);
    let Some(s) = now.iter().find(|s| s.covers(folder)) else {
        return Err(tr!(
            "Photos doesn't show that folder, so there's nothing to leave out."
        ));
    };
    let folder = real(folder);
    let inside = folder.strip_prefix(real(&s.root)).unwrap_or(Path::new(""));
    leave_out(settings, &s.id, &as_prefix(inside));
    Ok(())
}

/// The account whose sync sees a folder, turned on in Photos or not: deleting there deletes on
/// OneDrive too. (For one that only the system's own OneDrive program knows, a name that's no account's.)
pub fn synced_by(root: &Path, accounts: &[Source]) -> Option<String> {
    synced_in(root, accounts, &super::onedrive::synced_folders())
}

fn synced_in(
    root: &Path,
    accounts: &[Source],
    others: &[super::onedrive::Synced],
) -> Option<String> {
    let root = real(root);
    let account = accounts.iter().find(|a| root.starts_with(real(&a.root)));
    account.map(|a| a.id.clone()).or_else(|| {
        let other = others.iter().find(|s| root.starts_with(real(&s.root)));
        other.map(|s| format!("onedrive:{}", s.name))
    })
}

impl Storage for Source {
    fn id(&self) -> &str {
        &self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn caps(&self) -> Caps {
        Caps {
            list: true,
            ..Caps::default()
        }
    }
    fn skipped(&self) -> &[String] {
        &self.skip
    }

    fn list(&self, visit: &mut dyn FnMut(Entry)) -> Result<Vec<String>> {
        if super::only_online(&self.root) {
            return Ok(Vec::new());
        }
        if !self.root.is_dir() {
            return Err(super::Error::Service(tr!(
                "The folder {} isn't there. Is its drive connected?",
                self.root.display()
            )));
        }
        let walk = walkdir::WalkDir::new(&self.root)
            .follow_links(false)
            .into_iter()
            .filter_entry(|e| {
                // (hidden files and folders: the sync client's own, editors' temporary copies)
                e.depth() == 0
                    || !e.file_name().to_string_lossy().starts_with('.')
                        && !is_hidden(e)
                        && !(e.file_type().is_dir()
                            && e.path()
                                .strip_prefix(&self.root)
                                .is_ok_and(|r| self.skips(&as_prefix(r))))
            });
        let mut unread = Vec::new();
        // (nothing in it at all: most likely the empty place its drive goes)
        if std::fs::read_dir(&self.root).is_ok_and(|mut d| d.next().is_none()) {
            unread.push(String::new());
        }
        for e in walk {
            let e = match e {
                Ok(e) => e,
                Err(e) => {
                    let gone = e
                        .io_error()
                        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound);
                    if !gone {
                        let at = e.path().and_then(|p| p.strip_prefix(&self.root).ok());
                        unread.push(at.map(as_prefix).unwrap_or_default());
                    }
                    continue;
                }
            };
            if !e.file_type().is_file() {
                continue;
            }
            let p = e.path();
            // (to tell, it would be read: one that's only online is taken for what it's called)
            let video = file_types::is_supported_video(p)
                && (super::files::is_online_only(p) || !file_types::is_code(p));
            if !video && !file_types::is_supported_picture(p) {
                continue;
            }
            let Ok(rel) = p.strip_prefix(&self.root) else {
                continue;
            };
            // (the folder's own photos may be left out while its subfolders aren't)
            let rel = super::key(rel);
            if self.skips(&rel) {
                continue;
            }
            let Ok(meta) = e.metadata() else {
                unread.push(rel);
                continue;
            };
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            visit(Entry {
                path: rel,
                size: meta.len(),
                modified,
                local: Some(p.to_path_buf()),
                remote_id: None,
                video,
            });
        }
        Ok(unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_back_leaves_what_came_after() {
        // ("b" went and "c" came; later "d" came and "a" went)
        let mut now = vec!["c", "d"];
        step_back(&mut now, &["a", "b"], &["a", "c"]);
        assert_eq!(now, ["d", "b"]);
    }
    use std::fs;

    #[cfg(windows)]
    #[test]
    fn hidden_folders_are_left_out() {
        let d = tempfile::tempdir().unwrap();
        for f in ["Trips", "Secret"] {
            fs::create_dir_all(d.path().join(f)).unwrap();
            fs::write(d.path().join(f).join("a.jpg"), "x").unwrap();
        }
        let mut c = std::process::Command::new("attrib");
        c.arg("+h").arg(d.path().join("Secret"));
        assert!(c.status().unwrap().success());
        let mut seen = Vec::new();
        let s = Source::added(&d.path().to_string_lossy());
        s.list(&mut |e| seen.push(e.path)).unwrap();
        assert_eq!(seen, ["Trips/a.jpg"]);
    }

    /// On Windows, OneDrive's own program has the folder, and no account of Photos' is about it.
    #[test]
    fn a_folder_onedrive_syncs_is_known_as_one() {
        let d = tempfile::tempdir().unwrap();
        let t = real(d.path());
        for f in ["OneDrive/Bilder/Trips", "Cards"] {
            fs::create_dir_all(t.join(f)).unwrap();
        }
        let others = [crate::storage::onedrive::Synced {
            name: "Personal".into(),
            root: t.join("OneDrive"),
        }];
        let by = |f: &str| synced_in(&t.join(f), &[], &others);
        assert_eq!(by("OneDrive").as_deref(), Some("onedrive:Personal"));
        assert_eq!(
            by("OneDrive/Bilder/Trips").as_deref(),
            Some("onedrive:Personal")
        );
        assert_eq!((by("Cards"), by("")), (None, None));

        // the whole of it and Pictures in it: each photo once
        fs::write(t.join("OneDrive/Bilder/Trips/a.jpg"), "x").unwrap();
        let mut s = Settings::default();
        add_folder(&mut s, &[], &t.join("OneDrive/Bilder")).unwrap();
        add_folder(&mut s, &[], &t.join("OneDrive")).unwrap();
        let mut seen = Vec::new();
        for src in chosen(&s, &[]) {
            src.list(&mut |e| seen.push(e.path)).unwrap();
        }
        assert_eq!(seen, ["Bilder/Trips/a.jpg"]);
        assert!(shows(&s, &[], &t.join("OneDrive")) && !shows(&s, &[], &t.join("Cards")));
    }

    #[test]
    fn accounts_and_folders_come_and_go() {
        let t = std::env::temp_dir().join(format!("ddp-sources-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        for d in ["One/Trips/North", "One/Tripsy", "Work/Scans", "Cards/Old"] {
            fs::create_dir_all(t.join(d)).unwrap();
            fs::write(t.join(d).join("a.jpg"), "x").unwrap();
        }
        let t = real(&t);
        let acc = |id: &str, dir: &str| Source {
            id: id.into(),
            name: dir.into(),
            root: t.join(dir),
            skip: Vec::new(),
            hidden: false,
        };
        let accounts = [acc("/c/one", "One"), acc("/c/work", "Work")];
        let mut s = Settings::default();
        let seen = |s: &Settings| {
            let mut v = Vec::new();
            for src in chosen(s, &accounts) {
                src.list(&mut |e| {
                    let p = e.local.unwrap();
                    v.push(
                        p.strip_prefix(&t)
                            .unwrap()
                            .parent()
                            .unwrap()
                            .display()
                            .to_string()
                            .replace('\\', "/"),
                    );
                })
                .unwrap();
            }
            v.sort();
            v
        };
        assert_eq!(seen(&s), ["One/Trips/North", "One/Tripsy", "Work/Scans"]);

        leave_out(&mut s, "/c/work", "");
        leave_out(&mut s, "/c/one", "Trips/North/");
        leave_out(&mut s, "/c/one", "Trips/");
        assert_eq!(s.left_out.len(), 1, "the outer one says it all");
        assert_eq!(seen(&s), ["One/Tripsy"], "Tripsy isn't in Trips");

        // one folder of an account that's off; one inside a folder that's left out
        add_folder(&mut s, &accounts, &t.join("Work/Scans")).unwrap();
        add_folder(&mut s, &accounts, &t.join("One/Trips/North")).unwrap();
        assert_eq!(seen(&s), ["One/Trips/North", "One/Tripsy", "Work/Scans"]);
        assert_eq!(
            synced_by(&t.join("Work/Scans"), &accounts).as_deref(),
            Some("/c/work"),
            "deleting there still deletes on OneDrive"
        );
        assert_eq!(synced_by(&t.join("Cards"), &accounts), None);
        // the account comes on again: nothing twice
        s.accounts_off.clear();
        assert_eq!(seen(&s), ["One/Trips/North", "One/Tripsy", "Work/Scans"]);
        s.folders.clear();
        // the left-out folder, added: simply back
        add_folder(&mut s, &accounts, &t.join("One/Trips")).unwrap();
        assert!(s.left_out.is_empty() && s.folders.is_empty());
        let e = add_folder(&mut s, &accounts, &t.join("One/Trips")).unwrap_err();
        assert!(e.contains("already, in One"), "{e}");
        assert!(add_folder(&mut s, &accounts, Path::new("/")).is_err());

        // the folder all of it is in: an account that's off stays off
        leave_out(&mut s, "/c/work", "");
        add_folder(&mut s, &accounts, &t).unwrap();
        assert_eq!(seen(&s), ["Cards/Old", "One/Trips/North", "One/Tripsy"]);
        leave_out_path(&mut s, &accounts, &t.join("Cards/Old")).unwrap();
        assert_eq!(seen(&s), ["One/Trips/North", "One/Tripsy"]);
        assert!(leave_out_path(&mut s, &accounts, &t.join("Work")).is_err());
        leave_out_path(&mut s, &accounts, &t).unwrap();
        assert!(s.folders.is_empty() && s.left_out.is_empty());

        // only what's in the folder itself: its subfolders stay
        s.accounts_off.clear();
        fs::write(t.join("One/Trips/loose.jpg"), b"x").unwrap();
        assert_eq!(
            seen(&s),
            ["One/Trips", "One/Trips/North", "One/Tripsy", "Work/Scans"]
        );
        leave_out_loose(&mut s, "/c/one", "Trips/");
        leave_out_loose(&mut s, "/c/one", "Trips/");
        assert_eq!(s.left_out.len(), 1);
        assert_eq!(seen(&s), ["One/Trips/North", "One/Tripsy", "Work/Scans"]);
        add_folder(&mut s, &accounts, &t.join("One/Trips")).unwrap();
        assert!(s.left_out.is_empty(), "added again: they're back");
        leave_out_loose(&mut s, "/c/one", "Trips/");
        leave_out(&mut s, "/c/one", "Trips/");
        assert_eq!(s.left_out, [("/c/one".to_string(), "Trips/".to_string())]);
        fs::remove_dir_all(&t).unwrap();
    }
}
