// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Adding photos and videos from anywhere on this computer: picked, dropped on the window or
//! pasted. They're copies: into the folder when it's on this computer, else straight to OneDrive.
//! Which folder is asked with the same question as "Keep on this computer".

use super::keep_here::{Plan, here, offer, sync_now};
use super::*;
use crate::changes::New;
use crate::library::cloud::Inside;
use crate::storage::files::good_name;
use drivedeck_core::core::read_sync_list;
use drivedeck_core::tr;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::AtomicBool;

static ADDING: AtomicBool = AtomicBool::new(false);
static STOP: AtomicBool = AtomicBool::new(false);

/// What was found to add.
#[derive(Clone, Default)]
pub(super) struct Found {
    pub new: Vec<New>,
    pub photos: usize,
    pub videos: usize,
    /// Files that are neither.
    pub others: usize,
    /// Those that are in OneDrive already.
    pub there: usize,
}

impl Found {
    fn words(&self) -> String {
        words::photos_and_videos(self.photos, self.videos)
    }

    fn bytes(&self) -> u64 {
        self.new.iter().map(|n| n.size).sum()
    }
}

/// What it's about, when the question is where to add something.
pub(super) struct Adding {
    pub found: Found,
    /// Every place it can go: which, and what it's called.
    pub places: Vec<(String, String)>,
    /// The place is a folder added by hand, always on this computer.
    pub local: bool,
    /// OneDrive uploads what's put in it.
    pub synced: bool,
    pub skip: Vec<String>,
    pub root: PathBuf,
}

pub(super) fn connect(ui: &PhotosWindow) {
    let n = ui.global::<N>();
    n.on_open_one(loose::choose);
    n.on_choose(|folder, at| {
        let at = with(|s, _| {
            let f = s.folders.get(usize::try_from(at).ok()?)?;
            Some((f.account.clone(), f.prefix.trim_matches('/').to_string()))
        })
        .flatten();
        choose(folder, at);
    });
    n.on_paste(|| {
        with(|s, _| {
            if let Some(c) = &mut s.clipboard {
                c.paste();
            }
        });
    });
    n.on_stop(|| {
        STOP.store(true, Ordering::Release);
        with(|_, ui| ui.global::<N>().set_stopping(true));
    });
    ui.global::<J>().on_pick_account(|i| {
        with(|s, ui| {
            let Some(a) = s.keep.as_mut().and_then(|p| p.add.take()) else {
                return;
            };
            let id = a.places.get(i as usize).map(|p| p.0.clone());
            ask_where(s, ui, a.found, id.map(|id| (id, String::new())));
        });
    });
}

/// Asks the desktop for files, or for a folder.
fn choose(folder: bool, at: Option<(String, String)>) {
    static OPEN: AtomicBool = AtomicBool::new(false);
    if OPEN.swap(true, Ordering::AcqRel) {
        return;
    }
    let title = if folder {
        tr!("Add a folder of photos")
    } else {
        tr!("Add photos and videos")
    };
    std::thread::spawn(move || {
        let picked = if folder {
            crate::desktop::pick_folder(&title).map(|p| p.into_iter().collect())
        } else {
            crate::desktop::pick_photos(&title, &tr!("Photos and videos"), &tr!("All files"))
        };
        OPEN.store(false, Ordering::Release);
        match picked {
            Ok(p) => begin(p, at),
            Err(e) => {
                crate::note!("File picker: {e}");
                let _ = slint::invoke_from_event_loop(|| {
                    with(|_, ui| say(ui, tr!("The folder picker couldn't be opened.")));
                });
            }
        }
    });
}

fn say(ui: &PhotosWindow, text: String) {
    ui.set_note(text.into());
    ui.set_note_undo(false);
}

/// Looks through what was picked or dropped, then asks where it goes. From any thread.
pub(super) fn begin(paths: Vec<PathBuf>, at: Option<(String, String)>) {
    if paths.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        let known: Vec<PathBuf> = crate::storage::accounts()
            .into_iter()
            .filter(|a| a.root.exists())
            .map(|a| crate::storage::real(&a.root))
            .collect();
        let found = gather(&paths, &known);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                if ui.invoke_close_top(false) || ui.get_busy() {
                    return;
                }
                if found.new.is_empty() {
                    return say(
                        ui,
                        if found.there > 0 {
                            let accounts = s.synced.iter().map(String::as_str);
                            crate::storage::said_of_all(
                                accounts,
                                tr!("Those are in OneDrive already"),
                            )
                        } else {
                            tr!("There are no photos or videos in that")
                        },
                    );
                }
                if ADDING.load(Ordering::Acquire) {
                    return say(
                        ui,
                        tr!("Photos are being added now. Add more when that's done"),
                    );
                }
                ask_where(s, ui, found, at);
            });
        });
    });
}

/// Every photo and video of these files and folders, but those in OneDrive's own folders.
fn gather(paths: &[PathBuf], known: &[PathBuf]) -> Found {
    use crate::engine::file_types::{is_supported_picture, is_supported_video};
    let mut f = Found::default();
    let mut take = |file: &Path, dir: String| {
        let video = is_supported_video(file) && !crate::engine::file_types::is_code(file);
        if !video && !is_supported_picture(file) {
            f.others += 1;
            return;
        }
        let Ok(m) = std::fs::metadata(file) else {
            return;
        };
        let real = crate::storage::real(file);
        if known.iter().any(|k| real.starts_with(k)) {
            f.there += 1;
            return;
        }
        if video {
            f.videos += 1;
        } else {
            f.photos += 1;
        }
        f.new.push(New {
            file: file.to_path_buf(),
            dir,
            size: m.len(),
        });
    };
    let hidden = |p: &Path| {
        p.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'))
    };
    for p in paths {
        if !p.is_dir() {
            if p.is_file() {
                take(p, String::new());
            }
            continue;
        }
        // (a folder comes with its name and the folders in it, but without what's hidden)
        let above = p.parent().unwrap_or(p);
        let all = walkdir::WalkDir::new(p)
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|e| e.depth() == 0 || !hidden(e.path()));
        for e in all.flatten().filter(|e| e.file_type().is_file()) {
            let dir = e.path().parent().and_then(|d| d.strip_prefix(above).ok());
            let dir: Vec<String> = dir
                .into_iter()
                .flat_map(|d| d.components())
                .map(|c| good_name(&c.as_os_str().to_string_lossy()))
                .collect();
            take(e.path(), dir.join("/"));
        }
    }
    f
}

/// Every folder that photos are in, and the ones those are in.
fn folders_of(paths: impl Iterator<Item = String>) -> BTreeMap<String, Inside> {
    let mut out = BTreeMap::new();
    for p in paths {
        let mut at = p.as_str();
        while let Some((up, _)) = at.rsplit_once('/') {
            if out.insert(up.to_string(), Inside::default()).is_some() {
                break;
            }
            at = up;
        }
    }
    out
}

/// `at`: which place and folder it should be, when that's known.
fn ask_where(s: &mut State, ui: &PhotosWindow, found: Found, at: Option<(String, String)>) {
    let mut places: Vec<(String, String)> = s
        .names
        .iter()
        .map(|(a, b)| (a.clone(), b.clone()))
        .collect();
    // (OneDrive first, the first of them the one that's offered)
    places.sort_by_key(|(id, name)| (!s.synced.contains(id), name.to_lowercase()));
    let looking = match &s.browse {
        (Some(a), folder) if ui.get_view() == 2 => {
            Some((a.clone(), folder.trim_matches('/').to_string()))
        }
        _ => None,
    };
    let at = at.or(looking).or_else(|| s.added_to.clone());
    let at = at.filter(|(id, _)| places.iter().any(|p| p.0 == *id));
    let Some((account, folder)) =
        at.or_else(|| places.first().map(|p| (p.0.clone(), String::new())))
    else {
        return say(ui, tr!("Add an account or a folder in Options first"));
    };
    let local = sources::added_folder(&account).is_some();
    let adding = Adding {
        found,
        places,
        local,
        synced: s.synced.contains(&account),
        skip: s.skip.get(&account).cloned().unwrap_or_default(),
        root: s.roots.get(&account).cloned().unwrap_or_default(),
    };
    let mut folders = folders_of(
        s.all
            .iter()
            .filter(|i| i.account == account)
            .map(|i| i.path.clone()),
    );
    std::thread::spawn(move || {
        let read = || -> Result<Plan, String> {
            let mut rules = Vec::new();
            if !adding.local {
                let lib = Library::open(&library_file()).map_err(|e| e.to_string())?;
                folders.extend(lib.cloud_folders(&account).map_err(|e| e.to_string())?);
                if keeps(&account) {
                    rules = read_sync_list(Path::new(&account)).map_err(|e| e.to_string())?;
                }
            }
            let usual = || {
                let pictures = |f: &&String| f.eq_ignore_ascii_case("Pictures");
                folders.keys().find(pictures).cloned()
            };
            let picked = match folder.as_str() {
                "" if adding.local => Some(String::new()),
                "" => usual(),
                f => Some(f.to_string()),
            };
            Ok(Plan {
                what: adding.found.words(),
                account,
                rules,
                folders,
                from: Vec::new(),
                bytes: adding.found.bytes(),
                ids: Vec::new(),
                picked,
                before: None,
                add: Some(adding),
            })
        };
        let plan = read();
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                let plan = match plan {
                    Ok(p) => p,
                    Err(e) => return say(ui, tr!("That didn't work: {}", e)),
                };
                let Some(a) = &plan.add else { return };
                let j = ui.global::<J>();
                j.set_title(tr!("Add {} ({})", plan.what, how_big(plan.bytes)).into());
                j.set_adding(true);
                let names: Vec<slint::SharedString> =
                    a.places.iter().map(|p| (&p.1).into()).collect();
                let now = a.places.iter().position(|p| p.0 == plan.account);
                j.set_accounts(ModelRc::new(VecModel::from(names)));
                j.set_account(now.unwrap_or(0) as i32);
                j.set_busy(false);
                s.keep = Some(plan);
                offer(s, ui, "");
                j.set_open(true);
            });
        });
    });
}

/// Says what picking this folder means.
pub(super) fn tell(plan: &Plan, a: &Adding, picked: &str, ui: &PhotosWindow) {
    let j = ui.global::<J>();
    let mut about = Vec::new();
    if here(plan, picked) == Some(true) {
        let at = Target {
            account: plan.account.clone(),
            root: a.root.clone(),
            path: String::new(),
        };
        if !Library::open(&library_file()).is_ok_and(|l| changes::is_connected(&l, &at)) {
            return j.set_error(tr!("The drive with that folder isn't connected.").into());
        }
        about.push(if a.synced {
            crate::storage::said_of(
                &plan.account,
                tr!("They're copied into that folder on this computer, and OneDrive uploads them from there."),
            )
        } else {
            tr!("They're copied into that folder.")
        });
    } else {
        if !crate::settings::online() {
            return j.set_error(
                tr!("“Stay offline” is on. Turn it off in Options, or pick a folder that's on this computer.")
                    .into(),
            );
        }
        about.push(crate::storage::said_of(
            &plan.account,
            tr!("They're uploaded straight to OneDrive. That folder isn't kept on this computer, so they take up no room here."),
        ));
    }
    about.push(tr!("The files you're adding stay where they are, too."));
    let f = &a.found;
    if f.others > 0 {
        about.push(tr!(
            "Left out, because they aren't photos or videos: {}.",
            words::grouped(f.others)
        ));
    }
    if f.there > 0 {
        let text = tr!(
            "Left out, because they're in OneDrive already: {}.",
            words::grouped(f.there)
        );
        about.push(crate::storage::said_of(&plan.account, text));
    }
    let inside = [picked, "x"].join("/");
    if sources::is_out(&a.skip, inside.trim_start_matches('/')) {
        j.set_warning(tr!("That folder is left out of Photos, so they won't show here.").into());
    }
    j.set_about(about.join(" ").into());
    j.set_ready(true);
}

/// Adds them, while everything else goes on.
pub(super) fn start(s: &mut State, ui: &PhotosWindow) {
    if ADDING.swap(true, Ordering::AcqRel) {
        return;
    }
    let taken = s.keep.take().and_then(|mut p| p.add.take().map(|a| (p, a)));
    let Some((plan, a)) = taken.filter(|(p, _)| p.picked.is_some()) else {
        return ADDING.store(false, Ordering::Release);
    };
    ui.invoke_keep_done();
    let picked = plan.picked.clone().unwrap_or_default();
    let is_here = here(&plan, &picked) == Some(true);
    s.added_to = Some((plan.account.clone(), picked.clone()));
    STOP.store(false, Ordering::Release);
    let (what, total) = (plan.what.clone(), plan.bytes.max(1));
    let n = ui.global::<N>();
    n.set_words(tr!("Adding {}", what).into());
    n.set_part(0.0);
    n.set_stopping(false);
    n.set_on(true);
    ui.set_note("".into());
    let at = Target {
        account: plan.account.clone(),
        root: a.root.clone(),
        path: String::new(),
    };
    CHANGES.fetch_add(1, Ordering::AcqRel);
    // (Photos closed meanwhile: they're all added first)
    let working = Working::new();
    std::thread::spawn(move || {
        let told = Mutex::new(std::time::Instant::now());
        let far = |bytes: u64| {
            let mut told = told.lock().unwrap_or_else(|e| e.into_inner());
            if told.elapsed().as_millis() > 200 {
                *told = std::time::Instant::now();
                let text = tr!("Adding {} · {} of {}", what, how_big(bytes), how_big(total));
                let part = (bytes as f64 / total as f64) as f32;
                let _ = slint::invoke_from_event_loop(move || {
                    with(|_, ui| {
                        let n = ui.global::<N>();
                        n.set_words(text.into());
                        n.set_part(part);
                    });
                });
            }
            !STOP.load(Ordering::Acquire)
        };
        let done = Library::open(&library_file())
            .map_err(|e| e.to_string())
            .and_then(|lib| {
                carefully(|| changes::add(&lib, &at, &picked, &a.found.new, is_here, &far))
            });
        if is_here && !a.local {
            sync_now(&at.account);
        }
        drop(working);
        CHANGES.fetch_add(1, Ordering::AcqRel);
        ADDING.store(false, Ordering::Release);
        let _ = slint::invoke_from_event_loop(move || {
            with(|s, ui| {
                ui.global::<N>().set_on(false);
                let r = match done {
                    Ok(r) => r,
                    Err(e) => return say(ui, tr!("That didn't work: {}", e)),
                };
                let n = r.change.things();
                say(ui, came(n, r.same, STOP.load(Ordering::Acquire), r.problem));
                if n > 0 {
                    s.done.push(r.change);
                    ui.set_note_undo(true);
                }
            });
            load();
        });
    });
}

/// "12 added. Already there: 3. Stopped before the rest"
fn came(n: usize, same: usize, stopped: bool, problem: Option<String>) -> String {
    let mut all = Vec::new();
    if n > 0 || (same == 0 && problem.is_none()) {
        all.push(tr!("Added: {}", words::grouped(n)));
    }
    if same > 0 {
        all.push(tr!("Already there: {}", words::grouped(same)));
    }
    if stopped {
        all.push(tr!("Stopped before the rest"));
    }
    if let Some(p) = problem {
        all.push(tr!("Not all of them: {}", p));
    }
    all.join(". ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_found_to_add() {
        // (a name OneDrive doesn't take; Windows doesn't either)
        #[cfg(not(windows))]
        macro_rules! odd {
            () => {
                "100: x"
            };
        }
        #[cfg(windows)]
        macro_rules! odd {
            () => {
                "100- x"
            };
        }
        let top = std::env::temp_dir().join(format!("ddp-add-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        for f in [
            "one.jpg",
            "DCIM/a.JPG",
            concat!("DCIM/", odd!(), "/b.mp4"),
            concat!("DCIM/", odd!(), "/notes.txt"),
            "DCIM/.thumbs/c.jpg",
            "OneDrive/d.jpg",
        ] {
            let p = top.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "12").unwrap();
        }
        let known = [crate::storage::real(&top.join("OneDrive"))];
        let paths = ["one.jpg", "DCIM", "OneDrive", "gone.jpg"].map(|p| top.join(p));
        let f = gather(&paths, &known);
        let mut dirs: Vec<&str> = f.new.iter().map(|n| n.dir.as_str()).collect();
        dirs.sort();
        assert_eq!(dirs, ["", "DCIM", "DCIM/100- x"]);
        assert_eq!((f.photos, f.videos, f.others, f.there), (2, 1, 1, 1));
        assert_eq!(f.bytes(), 6);
        std::fs::remove_dir_all(&top).unwrap();
        let all = ["Trips/North/a.jpg", "Trips/North/b.jpg", "c.jpg"].map(String::from);
        let all: Vec<String> = folders_of(all.into_iter()).into_keys().collect();
        assert_eq!(all, ["Trips", "Trips/North"]);
    }
}
