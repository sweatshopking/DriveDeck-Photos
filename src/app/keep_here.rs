// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! "Keep on this device": photos that are only online come to this computer to stay, with the
//! OneDrive folder they're in or another one. DriveDeck adds the folder to what syncs; Photos never
//! writes OneDrive's settings itself.

use super::*;
use crate::library::cloud::Inside;
use drivedeck_core::core::{folder_syncs, read_sync_list};
use drivedeck_core::tr;
use std::collections::BTreeMap;
use std::process::Command;

/// What the question is about.
pub(super) struct Plan {
    pub account: String,
    pub rules: Vec<String>,
    pub folders: BTreeMap<String, Inside>,
    /// The folders the photos are in, and what they take.
    pub from: Vec<String>,
    pub bytes: u64,
    pub what: String,
    pub ids: Vec<i64>,
    pub picked: Option<String>,
    /// What was picked before something was typed: that again when it's taken away.
    pub before: Option<Option<String>>,
    /// Set: it's about adding these, not about keeping what's there.
    pub add: Option<add_photos::Adding>,
}

pub(super) fn connect(ui: &PhotosWindow) {
    let j = ui.global::<J>();
    j.on_ask(|id| {
        with(|s, ui| ask_folder(s, ui, i64::from(id)));
    });
    j.on_typed(|t| {
        with(|s, ui| offer(s, ui, &t));
    });
    j.on_pick(|p| {
        with(|s, ui| {
            if let Some(plan) = &mut s.keep {
                plan.picked = Some(p.to_string());
                plan.before = None;
            }
            tell(s, ui);
        });
    });
    j.on_keep(|| {
        with(keep);
    });
}

/// The photos, and the videos of the Live Photos among them, those that are only online.
fn with_videos<'a>(s: &'a State, photos: &[&'a Item]) -> impl Iterator<Item = &'a Item> {
    let videos = photos.iter().filter_map(|i| s.live.get(&i.id));
    let all: Vec<&Item> = photos.iter().copied().chain(videos).collect();
    all.into_iter().filter(|i| i.online)
}

fn ask_folder(s: &mut State, ui: &PhotosWindow, id: i64) {
    let ids = about(s, ui, id);
    let ids = stacked::whole(s, ids);
    let far: Vec<&Item> = those(&s.all, &ids)
        .into_iter()
        .filter(|i| i.online)
        .collect();
    let refuse = |why: String| {
        ui.set_note(why.into());
        ui.set_note_undo(false);
    };
    let Some(one) = far.first() else {
        return refuse(tr!("That's on this computer already"));
    };
    if !keeps(&one.account) {
        return refuse(tr!(
            "DriveDeck doesn't keep that account on this computer. Use “Save a copy” instead"
        ));
    }
    if far.iter().any(|i| i.account != one.account) {
        return refuse(tr!(
            "Those are in different accounts. Keep each account's photos by themselves."
        ));
    }
    let what = match (far.len(), far.iter().filter(|i| i.video).count()) {
        (1, 0) => tr!("this photo"),
        (1, _) => tr!("this video"),
        (n, v) => words::photos_and_videos(n - v, v),
    };
    let account = one.account.clone();
    let mut from: Vec<String> = far
        .iter()
        .map(|i| folder_of(&i.path).trim_matches('/').to_string())
        .collect();
    from.sort();
    from.dedup();
    let ids: Vec<i64> = far.iter().map(|i| i.id).collect();
    let paths: Vec<String> = with_videos(s, &far).map(|i| i.path.clone()).collect();
    let title = tr!("Keep {} on this computer", what);
    std::thread::spawn(move || {
        let read = || -> Result<Plan, String> {
            let lib = Library::open(&library_file()).map_err(|e| e.to_string())?;
            let folders = lib.cloud_folders(&account).map_err(|e| e.to_string())?;
            let far = |p: &String| lib.far(&account, p).ok().flatten();
            let bytes = paths.iter().filter_map(far).map(|f| f.size).sum();
            let rules =
                read_sync_list(std::path::Path::new(&account)).map_err(|e| e.to_string())?;
            let picked = match &from[..] {
                [one] if !one.is_empty() => Some(one.clone()),
                _ => None,
            };
            Ok(Plan {
                account,
                rules,
                folders,
                from,
                bytes,
                what,
                ids,
                picked,
                before: None,
                add: None,
            })
        };
        let plan = read();
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                let plan = match plan {
                    Ok(p) => p,
                    Err(e) => return ui.set_note(tr!("That didn't work: {}", e).into()),
                };
                s.keep = Some(plan);
                let j = ui.global::<J>();
                j.set_title(title.into());
                j.set_adding(false);
                j.set_busy(false);
                offer(s, ui, "");
                j.set_open(true);
            });
        });
    });
}

/// Whether a folder is on this computer. None: rules of its own decide.
pub(super) fn here(plan: &Plan, folder: &str) -> Option<bool> {
    if plan.add.as_ref().is_some_and(|a| a.local) {
        return Some(true);
    }
    // (an account that only Photos has is on this computer when another app keeps it here)
    if !keeps(&plan.account) {
        let root = plan.add.as_ref().map(|a| a.root.as_path());
        return Some(
            root.is_some_and(|r| !crate::storage::only_online(r) && r.join(folder).is_dir()),
        );
    }
    folder_syncs(&plan.rules, &format!("/{folder}"))
}

/// The folders that fit what's typed: the photos' own first, then those that are here.
pub(super) fn offer(s: &mut State, ui: &PhotosWindow, typed: &str) {
    let Some(plan) = &mut s.keep else { return };
    let j = ui.global::<J>();
    let typed = typed.trim().trim_matches('/');
    let typed = &as_there(&plan.folders, typed);
    let low = typed.to_lowercase();
    let same = |f: &String| f.to_lowercase() == low;
    let exact = plan.folders.keys().find(|f| same(f)).cloned();
    let bad = typed
        .split('/')
        .find_map(crate::storage::files::bad_name)
        .filter(|_| !typed.is_empty() && exact.is_none());
    let new = if typed.is_empty() || exact.is_some() || bad.is_some() {
        ""
    } else {
        typed
    };
    let mut rows: Vec<KeepRow> = plan
        .folders
        .keys()
        .filter(|f| f.to_lowercase().contains(&low))
        .map(|f| KeepRow {
            path: f.into(),
            name: f.into(),
            here: here(plan, f) == Some(true),
            from: plan.from.contains(f),
        })
        .collect();
    if let Some(a) = &plan.add {
        // (what's picked already is where it can be seen; and an added folder itself is one, too)
        let at = plan.picked.clone().unwrap_or_default();
        rows.sort_by_key(|r| (r.path != at.as_str(), !r.here));
        if a.local {
            rows.iter_mut().for_each(|r| r.here = false);
            let name = a.places.iter().find(|p| p.0 == plan.account);
            let name = name.map(|p| p.1.as_str()).unwrap_or_default();
            if name.to_lowercase().contains(&low) {
                let top = KeepRow {
                    path: "".into(),
                    name: name.into(),
                    here: false,
                    from: false,
                };
                rows.insert(0, top);
            }
        }
    } else {
        rows.sort_by_key(|r| (!r.from, !r.here));
    }
    rows.truncate(200);
    if typed.is_empty() {
        if let Some(before) = plan.before.take() {
            plan.picked = before;
        }
    } else {
        let was = plan.picked.clone();
        plan.before.get_or_insert(was);
        plan.picked = exact.or_else(|| (!new.is_empty()).then(|| new.to_string()));
    }
    j.set_new(new.into());
    j.set_rows(ModelRc::new(VecModel::from(rows)));
    tell(s, ui);
    if let Some(bad) = bad {
        j.set_error(bad.into());
    }
}

/// A new folder in one that's there: that one as it's written there. (OneDrive doesn't mind capitals,
/// but its folder list on this computer does.)
fn as_there(folders: &BTreeMap<String, Inside>, typed: &str) -> String {
    let mut end = typed.len();
    while let Some(at) = typed[..end].rfind('/') {
        let up = typed[..at].to_lowercase();
        if let Some(f) = folders.keys().find(|f| f.to_lowercase() == up) {
            return format!("{f}{}", &typed[at..]);
        }
        end = at;
    }
    typed.to_string()
}

/// Says what the picked folder means.
fn tell(s: &State, ui: &PhotosWindow) {
    let Some(plan) = &s.keep else { return };
    let j = ui.global::<J>();
    j.set_error("".into());
    j.set_warning("".into());
    j.set_about("".into());
    j.set_ready(false);
    j.set_chosen(plan.picked.is_some());
    let Some(picked) = &plan.picked else { return };
    j.set_picked(picked.into());
    if let Some(a) = &plan.add {
        return add_photos::tell(plan, a, picked, ui);
    }
    let stays = plan.from == [picked.clone()];
    let mut about = Vec::new();
    if !stays {
        about.push(tr!(
            "This moves {} to that folder, on OneDrive and on all your devices.",
            plan.what
        ));
    }
    match here(plan, picked) {
        Some(true) if stays => about.push(tr!(
            "That folder is on this computer already, so it comes by itself the next time OneDrive syncs."
        )),
        Some(true) if !plan.folders.contains_key(picked) => about.push(tr!(
            "It's inside a folder that's on this computer already, so OneDrive has nothing to check again."
        )),
        Some(true) => about.push(tr!(
            "That folder is on this computer already, so OneDrive has nothing to check again."
        )),
        Some(false) => {
            match plan.folders.get(picked) {
                Some(i) if i.photos + i.videos > 0 => about.push(tr!(
                    "The whole folder comes to this computer and stays: {} ({}), and anything else in it.",
                    words::photos_and_videos(i.photos, i.videos),
                    how_big(i.bytes)
                )),
                _ => about.push(tr!(
                    "The whole folder comes to this computer and stays, with everything in it."
                )),
            }
            j.set_warning(
                tr!("This may take some time. When a folder is added, OneDrive checks everything again, and with a lot of files that's slow. You can keep using your computer. It's faster to pick a folder that's on this computer already, or to make a new one inside it.")
                    .into(),
            );
        }
        None => {
            return j.set_error(by_hand().into());
        }
    }
    j.set_about(about.join(" ").into());
    j.set_ready(true);
}

fn by_hand() -> String {
    tr!("This account has folder rules of its own. Add the folder in DriveDeck, under Folders.")
}

fn keep(s: &mut State, ui: &PhotosWindow) {
    let j = ui.global::<J>();
    let Some(plan) = &s.keep else { return };
    let Some(picked) = plan.picked.clone() else {
        return;
    };
    if j.get_busy() || ui.get_busy() {
        return;
    }
    if plan.add.is_some() {
        if j.get_ready() {
            add_photos::start(s, ui);
        }
        return;
    }
    if !crate::settings::online() {
        return j.set_error(
            tr!("“Stay offline” is on. Turn it off in Options to keep photos here.").into(),
        );
    }
    let Some(is_here) = here(plan, &picked) else {
        return;
    };
    let stays = plan.from == [picked.clone()];
    let of = Target {
        account: plan.account.clone(),
        root: s.roots.get(&plan.account).cloned().unwrap_or_default(),
        path: String::new(),
    };
    let (account, bytes) = (plan.account.clone(), if stays { 0 } else { plan.bytes });
    let targets: Vec<Target> = with_videos(s, &those(&s.all, &plan.ids))
        .map(|i| Target {
            path: i.path.clone(),
            ..of.clone()
        })
        .collect();
    j.set_error("".into());
    j.set_busy(true);
    std::thread::spawn(move || {
        // (asked before anything is moved: if it can't be added now, nothing changes)
        let can = if is_here {
            Ok(())
        } else if stays {
            drivedeck(&account, &picked, None)
        } else {
            drivedeck(&account, &picked, Some(bytes))
        };
        if is_here && stays {
            sync_now(&account);
        }
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                let j = ui.global::<J>();
                j.set_busy(false);
                if let Err(e) = can {
                    return j.set_error(e.into());
                }
                s.keep = None;
                s.selected.clear();
                ui.invoke_keep_done();
                if stays {
                    ui.set_note_undo(false);
                    return ui.set_note(coming(is_here).into());
                }
                change(s, ui, move |lib| {
                    let (done, mut problem) = changes::move_to(lib, targets, &picked);
                    if done.is_empty() {
                        return (done, problem);
                    }
                    let added = if is_here {
                        sync_now(&account);
                        Ok(())
                    } else {
                        drivedeck(&account, &picked, None)
                    };
                    match added {
                        Ok(()) => {
                            *SAID.lock().unwrap_or_else(|e| e.into_inner()) = coming(is_here);
                        }
                        Err(e) => {
                            problem.get_or_insert(e);
                        }
                    }
                    (done, problem)
                });
            });
        });
    });
}

fn coming(is_here: bool) -> String {
    if is_here {
        tr!("It comes to this computer the next time OneDrive syncs")
    } else {
        tr!("OneDrive is checking everything now. The folder comes to this computer after that")
    }
}

/// Where DriveDeck is, if it's one that can add folders.
fn program() -> Option<PathBuf> {
    // (there's no DriveDeck for Windows: OneDrive's own program is there)
    if cfg!(windows) {
        return None;
    }
    let home = drivedeck_core::core::home();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut all: Vec<PathBuf> = std::env::split_paths(&path)
        .map(|d| d.join("drivedeck"))
        .collect();
    all.push(home.join(".local/bin/drivedeck"));
    all.push(home.join("Applications/DriveDeck.AppImage"));
    // (an AppImage kept somewhere else: where it starts from)
    for file in [".config/autostart", ".local/share/applications"]
        .iter()
        .filter_map(|d| std::fs::read_dir(home.join(d)).ok())
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let name = p.file_name().unwrap_or_default().to_string_lossy();
            name.to_lowercase().contains("drivedeck") && !name.to_lowercase().contains("photos")
        })
    {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        let exec = text.lines().find_map(|l| l.strip_prefix("Exec="));
        let first = exec.map(|e| match e.strip_prefix('"') {
            Some(e) => e.split('"').next().unwrap_or_default(),
            None => e.split(' ').next().unwrap_or_default(),
        });
        all.extend(first.filter(|p| p.starts_with('/')).map(PathBuf::from));
    }
    // (an older one doesn't know the command, and would open its window instead)
    all.into_iter().filter(|p| p.is_file()).find(|p| {
        Command::new(p)
            .arg("--help")
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("--add-folder"))
    })
}

/// Has DriveDeck add a folder. `check`: only asks whether it could, with so many bytes more in it.
fn drivedeck(account: &str, folder: &str, check: Option<u64>) -> Result<(), String> {
    let Some(program) = program() else {
        return Err(tr!(
            "This needs a newer DriveDeck. Update DriveDeck and try again, or pick a folder that's on this computer already."
        ));
    };
    let mut c = Command::new(program);
    c.args(["--add-folder", &format!("/{folder}"), "--account", account]);
    if let Some(more) = check {
        c.args(["--check", "--more", &more.to_string()]);
    }
    let out = c.output().map_err(|e| e.to_string())?;
    let said = String::from_utf8_lossy(&out.stdout);
    let why = String::from_utf8_lossy(&out.stderr);
    Err(match said.trim() {
        "added" | "can" | "already" => return Ok(()),
        "not-now" => tr!(
            "OneDrive is busy or not up to date. Try again when DriveDeck says it's up to date."
        ),
        "by-hand" => by_hand(),
        "files-there" => tr!(
            "Files that aren't on OneDrive are in that folder on this computer. Add the folder in DriveDeck, under Folders: it shows first what happens to them."
        ),
        "no-space" => tr!("There isn't enough room on this computer for that folder."),
        "no-drive" => tr!("The drive with your OneDrive folder isn't connected."),
        _ => tr!("That didn't work: {}", why.trim()),
    })
}

/// Asks for a sync now, so that what was moved comes soon. (If not: it comes a little later.)
pub(super) fn sync_now(account: &str) {
    if !keeps(account) {
        return;
    }
    if let Some(p) = program() {
        let _ = Command::new(p)
            .args(["--sync-now", "--account", account])
            .output();
    }
}
