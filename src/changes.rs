// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting, moving and renaming photos: the files first (storage::files), then the library, and
//! what's needed to take each change back. The disk is always right: if the library couldn't be
//! told, the next scan sees it.

use drivedeck_core::tr;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use sha2::{Digest, Sha256};

use crate::library::cloud::{Far, News};
use crate::library::{Library, scan};
use crate::storage::files::{self, Trashed};

pub mod marked;

/// One photo to change.
#[derive(Debug, Clone, PartialEq)]
pub struct Target {
    pub account: String,
    pub root: PathBuf,
    /// Its path in the synced folder.
    pub path: String,
}

/// What was done, to take it back.
pub enum Change {
    Deleted(Vec<(Target, Trashed)>),
    /// Some or all of them were only online, and are in OneDrive's recycle bin now.
    DeletedOnline(Vec<(Target, Trashed)>, Vec<(Target, Far)>),
    /// Files from elsewhere were added: copies on this computer, and those that went straight online.
    Added(Vec<Target>, Vec<(Target, Far)>),
    /// Each as it is now, and its path before.
    Moved(Vec<(Target, String)>),
    /// Some or all of them only online: each as it is now, its path before, and its folder's id then.
    MovedOnline(Vec<(Target, String)>, Vec<(Target, String, Far, String)>),
    /// An edited copy of a photo that's only online was made there.
    MadeOnline(Target, Far),
    /// The content of a photo that's only online was changed: like `Edited`. As it was, and as it is
    /// since, to know it again.
    EditedOnline(Target, Box<(Far, Far)>, PathBuf, Option<String>),
    /// An edited copy was made.
    Made(Target),
    /// A photo's content was changed: the file with what it was, and the file with the original of
    /// that, if it wasn't the original itself. And what was written, to know it again.
    Edited(Target, PathBuf, Option<String>, [u8; 32]),
    /// Several at once, one after the other.
    Many(Vec<Change>),
    /// Photos became favourites, or no longer are.
    Hearts(Vec<i64>, bool),
    /// Photos got stars or tags, or lost them: what was before.
    Marked(crate::library::marks::Before),
    /// Photos were put in an album, or taken out of it.
    Album(i64, Vec<i64>, bool),
    /// Photos aren't receipts, or are again.
    NoReceipts(Vec<i64>, bool),
    /// Photos went into the private place, or out of it.
    Private(Vec<i64>, bool),
    /// Photos of a stack that were taken apart.
    Apart(Vec<i64>),
    /// An album went into another: the one it was in.
    AlbumInside(i64, i64),
    /// An album was deleted (its photos never are).
    AlbumGone(i64),
    /// You told where photos were taken: what was noted before.
    Places(Vec<(Target, Option<(f64, f64)>)>, std::path::PathBuf),
    /// Someone was named, left out, or taken out of photos.
    People(crate::library::people::Before),
}

impl Change {
    pub fn len(&self) -> usize {
        match self {
            Change::Deleted(v) => v.len(),
            Change::DeletedOnline(v, far) => v.len() + far.len(),
            Change::Added(v, far) => v.len() + far.len(),
            Change::Moved(v) => v.len(),
            Change::MovedOnline(v, far) => v.len() + far.len(),
            Change::Hearts(v, _)
            | Change::NoReceipts(v, _)
            | Change::Private(v, _)
            | Change::Album(_, v, _) => v.len(),
            Change::Places(v, _) => v.len(),
            Change::Many(v) => v.iter().map(Change::len).sum(),
            Change::Marked(b) => b.stars.len() + b.tags.len() + b.kinds.len(),
            Change::Made(_)
            | Change::MadeOnline(..)
            | Change::EditedOnline(..)
            | Change::Edited(..)
            | Change::AlbumGone(_)
            | Change::AlbumInside(..)
            | Change::People(_)
            | Change::Apart(_) => 1,
        }
    }

    /// As people count them: a Live Photo and its video are one, and so is a photo in two accounts.
    pub fn things(&self) -> usize {
        let paths: Vec<&Target> = match self {
            Change::Deleted(v) => v.iter().map(|x| &x.0).collect(),
            Change::DeletedOnline(v, far) => {
                let far = far.iter().map(|x| &x.0);
                v.iter().map(|x| &x.0).chain(far).collect()
            }
            Change::Added(v, far) => v.iter().chain(far.iter().map(|x| &x.0)).collect(),
            Change::Moved(v) => v.iter().map(|x| &x.0).collect(),
            Change::MovedOnline(v, far) => {
                let far = far.iter().map(|x| &x.0);
                v.iter().map(|x| &x.0).chain(far).collect()
            }
            Change::Many(v) => return v.iter().map(Change::things).sum(),
            _ => return self.len(),
        };
        let name = |t: &Target| {
            let stem = t.path.rsplit_once('.').map_or(t.path.as_str(), |p| p.0);
            (t.account.clone(), stem.to_lowercase())
        };
        let video = |t: &Target| {
            crate::engine::file_types::is_supported_video(std::path::Path::new(&t.path))
        };
        let photos: std::collections::HashSet<_> = paths
            .iter()
            .filter(|t| !video(t))
            .map(|t| name(t))
            .collect();
        // (and the same one in two accounts is one: as many of a name as the account with most of them has)
        let mut of: std::collections::HashMap<String, std::collections::HashMap<&str, usize>> =
            std::collections::HashMap::new();
        for t in paths
            .iter()
            .filter(|t| !(video(t) && photos.contains(&name(t))))
        {
            let file = t.path.rsplit('/').next().unwrap_or_default().to_lowercase();
            *(of.entry(file).or_default()).entry(&t.account).or_default() += 1;
        }
        of.values().filter_map(|a| a.values().max()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The change, and the first reason any of it couldn't be done.
pub type Outcome = (Change, Option<String>);

fn first(problem: &mut Option<String>, e: std::io::Error) {
    problem.get_or_insert_with(|| why(&e));
}

/// Why something didn't work with a file.
pub fn why(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => tr!("The file isn't there any more."),
        std::io::ErrorKind::PermissionDenied => tr!("This PC doesn't allow changing it."),
        std::io::ErrorKind::StorageFull => tr!("The drive is full."),
        _ => e.to_string(),
    }
}

/// Does it for each, several at a time, and gives what came of them in the same order. What takes
/// long is waiting for the drive to say that something is really written: a hard drive says so for
/// all that wait in about the time it takes for one.
fn together<T: Sync, R: Send>(all: &[T], most: usize, how: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut out: Vec<(usize, R)> = std::thread::scope(|s| {
        let run = || {
            let mut mine = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(t) = all.get(i) else { break mine };
                mine.push((i, how(t)));
            }
        };
        let threads: Vec<_> = (0..most.min(all.len())).map(|_| s.spawn(run)).collect();
        let done = threads.into_iter().map(|t| t.join());
        done.flat_map(|r| r.unwrap_or_else(|e| std::panic::resume_unwind(e)))
            .collect()
    });
    out.sort_by_key(|r| r.0);
    out.into_iter().map(|r| r.1).collect()
}

pub fn delete(lib: &Library, targets: Vec<Target>, trash: &std::path::Path) -> Outcome {
    let (mut done, mut problem) = (Vec::new(), None);
    let gone = together(&targets, 16, |t| {
        files::trash(&t.root.join(&t.path), &t.root, trash)
    });
    for (t, gone) in targets.into_iter().zip(gone) {
        match gone {
            Ok(trashed) => done.push((t, trashed)),
            Err(e) => first(&mut problem, e),
        }
    }
    let _ = lib.batch(|l| {
        done.iter()
            .try_for_each(|(t, _)| l.deleted(&t.account, &t.path))
    });
    (Change::Deleted(done), problem)
}

/// Those that are here, and those that are only online. (As it is now: a folder may have been synced
/// to this computer meanwhile.)
fn apart(lib: &Library, targets: Vec<Target>) -> (Vec<Target>, Vec<(Target, Far)>) {
    let (mut here, mut far) = (Vec::new(), Vec::new());
    for t in targets {
        match lib.far(&t.account, &t.path) {
            Ok(Some(f)) if !t.root.join(&t.path).exists() => far.push((t, f)),
            _ => here.push(t),
        }
    }
    (here, far)
}

fn one(lib: &Library, t: &Target) -> (Option<Target>, Option<(Target, Far)>) {
    let (mut here, mut far) = apart(lib, vec![t.clone()]);
    (here.pop(), far.pop())
}

/// Deletes photos, and those that are the same in another account: `twins`, each with the one it's the same
/// as. One whose first copy couldn't be deleted stays too.
pub fn delete_both(
    lib: &Library,
    targets: Vec<Target>,
    twins: Vec<(Target, Target)>,
    trash: &std::path::Path,
) -> Outcome {
    let (first, why) = delete_all(lib, targets, trash);
    let mut more = Vec::new();
    for (of, t) in twins {
        if matches!(lib.id_of(&of.account, &of.path), Ok(Some(_))) {
            continue;
        }
        // (it was the very same file, or whatever keeps the two alike was quicker)
        let gone = t.root.is_dir()
            && !t.root.join(&t.path).exists()
            && matches!(lib.far(&t.account, &t.path), Ok(None));
        if gone {
            let _ = lib.deleted(&t.account, &t.path);
        } else {
            more.push(t);
        }
    }
    let (here, far) = apart(lib, more);
    let far = far
        .into_iter()
        .filter(|(t, f)| {
            let there = crate::online::is_there(f);
            if !there {
                let _ = lib.cloud_news(&t.account, &[News::Gone(f.id.clone())]);
                let _ = lib.deleted(&t.account, &t.path);
            }
            there
        })
        .map(|(t, _)| t);
    let (then, other) = delete_all(lib, here.into_iter().chain(far).collect(), trash);
    let parts = |c: Change| match c {
        Change::Deleted(v) => (v, Vec::new()),
        Change::DeletedOnline(v, far) => (v, far),
        _ => unreachable!("deleting is Deleted"),
    };
    let ((mut here, mut far), (h, f)) = (parts(first), parts(then));
    here.extend(h);
    far.extend(f);
    let change = if far.is_empty() {
        Change::Deleted(here)
    } else {
        Change::DeletedOnline(here, far)
    };
    (change, why.or(other))
}

/// Deletes photos, those that are here and those that are only online.
pub fn delete_all(lib: &Library, targets: Vec<Target>, trash: &std::path::Path) -> Outcome {
    let (here, mut far) = apart(lib, targets);
    // (those of one name far from each other: they can't be deleted at the same moment)
    let mut nth = std::collections::HashMap::new();
    far.sort_by_cached_key(|(_, f)| {
        let n = nth.entry(f.name.clone()).or_insert(0);
        *n += 1;
        *n
    });
    let gone = together(&far, 4, |(_, f)| crate::online::delete(f));
    let (mut done, mut away, mut problem) = (Vec::new(), Vec::new(), None);
    for ((t, f), gone) in far.into_iter().zip(gone) {
        match gone {
            Ok(()) => done.push((t, f)),
            Err(e) => {
                // (deleted elsewhere before this: nothing to get back, and nothing to show)
                if e.status == 404 {
                    away.push((t, f));
                }
                problem.get_or_insert(e.words);
            }
        }
    }
    for (t, f) in done.iter().chain(&away) {
        let _ = lib.cloud_news(&t.account, &[News::Gone(f.id.clone())]);
        let _ = lib.deleted(&t.account, &t.path);
    }
    let (Change::Deleted(trashed), other) = delete(lib, here, trash) else {
        unreachable!("deleting is Deleted")
    };
    let change = if done.is_empty() {
        Change::Deleted(trashed)
    } else {
        Change::DeletedOnline(trashed, done)
    };
    (change, problem.or(other))
}

fn moved(
    lib: &Library,
    targets: Vec<Target>,
    how: impl Fn(&Target) -> std::io::Result<String>,
) -> Outcome {
    let (mut done, mut problem) = (Vec::new(), None);
    for mut t in targets {
        match how(&t) {
            // (it was there already: nothing to take back)
            Ok(now) if now == t.path => {}
            Ok(now) => {
                let _ = lib.moved(&t.account, &t.path, &now);
                let before = std::mem::replace(&mut t.path, now);
                done.push((t, before));
            }
            Err(e) => first(&mut problem, e),
        }
    }
    (Change::Moved(done), problem)
}

/// Other names for photos that go to a folder where theirs is taken: those that belong together by their
/// name (a photo with its RAW, or a Live Photo's video) all get the same number, and no two get one name.
/// `lib`: names it knows are taken too, also of what's only online.
fn names_for<'a>(
    lib: Option<&Library>,
    targets: impl Iterator<Item = &'a Target>,
    dir: &dyn Fn(&Target) -> String,
) -> std::collections::HashMap<(String, String), String> {
    use std::collections::{BTreeMap, HashMap, HashSet};
    let mut sets: BTreeMap<(&str, &str), Vec<&Target>> = BTreeMap::new();
    for t in targets {
        let name = t.path.rsplit('/').next().unwrap_or_default();
        let ext = name.rsplit_once('.').map_or(0, |(_, e)| e.len() + 1);
        let stem = &t.path[..t.path.len() - ext];
        sets.entry((&t.account, stem)).or_default().push(t);
    }
    let mut used: HashMap<(&str, String), HashSet<String>> = HashMap::new();
    let mut out = HashMap::new();
    for set in sets.into_values() {
        let first = set[0];
        let dir = dir(first);
        let used = used
            .entry((&first.account, dir.to_lowercase()))
            .or_insert_with(|| files::names_in(&first.root, &dir));
        let names: Vec<String> = set
            .iter()
            .map(|t| t.path.rsplit('/').next().unwrap_or_default().to_string())
            .collect();
        let n = files::number_for(&names, |_, name| {
            let path = match dir.as_str() {
                "" => name.to_string(),
                d => format!("{d}/{name}"),
            };
            !used.contains(&name.to_lowercase())
                && !lib.is_some_and(|l| matches!(l.id_of(&first.account, &path), Ok(Some(_))))
        });
        for (t, name) in set.iter().zip(names) {
            let name = if n > 1 {
                files::numbered(&name, n)
            } else {
                name
            };
            used.insert(name.to_lowercase());
            out.insert((t.account.clone(), t.path.clone()), name);
        }
    }
    out
}

/// Can all of these be called so, with the endings they have? (Before the first of them is.)
pub fn may_be_called(lib: &Library, targets: &[&Target], stem: &str) -> bool {
    targets.iter().all(|t| {
        let (dir, was) = t.path.rsplit_once('/').unwrap_or(("", &t.path));
        let name = match was.rsplit_once('.') {
            Some((_, ext)) => format!("{}.{ext}", stem.trim()),
            None => stem.trim().to_string(),
        };
        let path = match dir {
            "" => name.clone(),
            d => format!("{d}/{name}"),
        };
        name.to_lowercase() == was.to_lowercase()
            || !files::names_in(&t.root, dir).contains(&name.to_lowercase())
                && !matches!(lib.id_of(&t.account, &path), Ok(Some(_)))
    })
}

pub fn move_to(lib: &Library, targets: Vec<Target>, dir: &str) -> Outcome {
    // (those that are there already stay as they are)
    let to = dir.trim_matches('/');
    let elsewhere = |t: &&Target| {
        let up = t.path.rsplit_once('/').map_or("", |(d, _)| d);
        up.to_lowercase() != to.to_lowercase()
    };
    let names = names_for(Some(lib), targets.iter().filter(elsewhere), &|_| {
        to.to_string()
    });
    let name = |t: &Target| names.get(&(t.account.clone(), t.path.clone()));
    let (here, far) = apart(lib, targets);
    let done = moved(lib, here, |t| {
        files::move_to(&t.root, &t.path, dir, name(t).map(String::as_str))
    });
    if far.is_empty() {
        return done;
    }
    if let Some(why) = dir
        .split('/')
        .filter(|p| !p.is_empty())
        .find_map(files::bad_name)
    {
        return (done.0, Some(why));
    }
    let at = match crate::online::folder_id(&far[0].1.account, dir) {
        Ok(id) => id,
        Err(e) => return (done.0, done.1.or(Some(e.words))),
    };
    let name = |t: &Target| name(t).cloned();
    with_far(done, move_far(lib, far, dir, &at, &name, true))
}

/// A file to add, and the folder it's in below the one that was picked ("" when it was picked itself).
#[derive(Debug, Clone, PartialEq)]
pub struct New {
    pub file: std::path::PathBuf,
    pub dir: String,
    pub size: u64,
}

/// What came of adding files.
pub struct Added {
    pub change: Change,
    /// How many were there already, the very same.
    pub same: usize,
    pub problem: Option<String>,
}

/// Adds files to a folder of an account. `here`: the folder syncs on this computer, so they're
/// copied into it and OneDrive uploads them; else they go straight online. The files themselves
/// stay as they are. `far` hears how many bytes are done, and says whether to go on.
pub fn add(
    lib: &Library,
    at: &Target,
    dir: &str,
    new: &[New],
    here: bool,
    far: &(dyn Fn(u64) -> bool + Sync),
) -> Added {
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
    let into = |n: &New| {
        let all = format!("{}/{}", dir.trim_matches('/'), n.dir);
        all.trim_matches('/').to_string()
    };
    // (a photo with its RAW, or a Live Photo's video: by the name they share where they are now)
    let mut sets: std::collections::HashMap<std::path::PathBuf, Vec<&std::path::Path>> =
        std::collections::HashMap::new();
    for n in new {
        sets.entry(n.file.with_extension(""))
            .or_default()
            .push(&n.file);
    }
    let mut numbers = std::collections::HashMap::new();
    let (sent, halt) = (AtomicU64::new(0), AtomicBool::new(false));
    // (one file's progress, as part of all of it)
    let step = |was: &mut u64, now: u64| {
        let more = now.saturating_sub(*was);
        *was = (*was).max(now);
        far(sent.fetch_add(more, Relaxed) + more) && !halt.load(Relaxed)
    };
    let (mut same, mut problem) = (0, None);
    if here {
        let mut out = Vec::new();
        for n in new {
            // (never in the empty folder a drive goes in: it'd be hidden once that's back)
            if !is_connected(lib, at) {
                problem = Some(tr!("The drive with that folder isn't connected."));
                break;
            }
            let (mut was, mut stopped) = (0, false);
            let stem = n.file.with_extension("");
            let set = sets.get(&stem).filter(|s| s.len() > 1);
            let number = set.map(|s| {
                *numbers
                    .entry(stem)
                    .or_insert_with(|| files::number_to_add(&at.root, &into(n), s))
            });
            let done = files::add(&at.root, &into(n), &n.file, number, &mut |b| {
                let on = step(&mut was, b);
                stopped |= !on;
                on
            });
            match done {
                Ok(Some(path)) => {
                    let _ = scan::add(lib, &at.account, &at.root.join(&path), &path);
                    out.push(Target { path, ..at.clone() });
                }
                Ok(None) if stopped => break,
                Ok(None) => {
                    same += 1;
                    if !step(&mut was, n.size) {
                        break;
                    }
                }
                Err(e) => {
                    let full = e.kind() == std::io::ErrorKind::StorageFull;
                    first(&mut problem, e);
                    if full || !at.root.is_dir() {
                        break;
                    }
                }
            }
        }
        let change = Change::Added(out, Vec::new());
        return Added {
            change,
            same,
            problem,
        };
    }
    let mut folders = std::collections::BTreeMap::new();
    for n in new {
        let d = into(n);
        if folders.contains_key(&d) {
            continue;
        }
        let got = crate::online::folder_id(&at.account, &d)
            .and_then(|id| Ok((crate::online::files_of(&at.account, &id)?, id)));
        match got {
            Ok(f) => folders.insert(d, f),
            Err(e) => {
                return Added {
                    change: Change::Added(Vec::new(), Vec::new()),
                    same,
                    problem: Some(e.words),
                };
            }
        };
    }
    let mut todo: Vec<(&New, String, String, String)> = new
        .iter()
        .filter_map(|n| {
            let d = into(n);
            let id = folders.get(&d)?.1.clone();
            let name = n.file.file_name().unwrap_or_default().to_string_lossy();
            Some((n, d, id, files::good_name(&name)))
        })
        .collect();
    // (what the very same file is called there, if it's there already)
    let there: Vec<Option<String>> = todo
        .iter()
        .map(|(n, d, _, name)| {
            let when = std::fs::metadata(&n.file).and_then(|m| m.modified()).ok();
            let when = when.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
            let when = when.map_or(0, |d| d.as_secs() as i64);
            let f = crate::online::already_there(&folders.get(d)?.0, name, &n.file, n.size, when)?;
            Some(f.name.to_lowercase())
        })
        .collect();
    let mut skip = std::collections::HashSet::new();
    // (names that are taken, there or by another one that's added now)
    let mut used: std::collections::HashMap<String, std::collections::HashSet<String>> = folders
        .iter()
        .map(|(d, f)| {
            (
                d.clone(),
                f.0.iter().map(|x| x.name.to_lowercase()).collect(),
            )
        })
        .collect();
    let mut together_now: std::collections::BTreeMap<std::path::PathBuf, Vec<usize>> =
        std::collections::BTreeMap::new();
    for (i, t) in todo.iter().enumerate() {
        together_now
            .entry(t.0.file.with_extension(""))
            .or_default()
            .push(i);
    }
    for set in together_now.into_values() {
        if set.iter().all(|i| there[*i].is_some()) {
            skip.extend(set);
            continue;
        }
        let names: Vec<String> = set.iter().map(|i| todo[*i].3.clone()).collect();
        let used = used.entry(todo[set[0]].1.clone()).or_default();
        // (the rest of a pair goes to the one that's there: that name is right for that one)
        let is_it = |i: usize, name: &str| there[i].as_deref() == Some(&name.to_lowercase());
        let n = files::number_for(&names, |at, name| {
            !used.contains(&name.to_lowercase()) || is_it(set[at], name)
        });
        for (i, name) in set.into_iter().zip(names) {
            let name = if n > 1 {
                files::numbered(&name, n)
            } else {
                name
            };
            if is_it(i, &name) {
                skip.insert(i);
            }
            used.insert(name.to_lowercase());
            todo[i].3 = name;
        }
    }
    for i in &skip {
        same += 1;
        step(&mut 0, todo[*i].0.size);
    }
    let mut each = 0..;
    todo.retain(|_| each.next().is_some_and(|i| !skip.contains(&i)));
    let old: std::collections::HashSet<String> = (folders.values())
        .flat_map(|f| f.0.iter().map(|x| x.id.clone()))
        .collect();
    let done = together(&todo, 3, |(n, _, id, name)| {
        if halt.load(Relaxed) {
            return Ok(None);
        }
        let mut was = 0;
        let r = crate::online::upload(&at.account, id, &n.file, name, &old, &mut |b| {
            step(&mut was, b)
        });
        // (no network, no room or no permission: the others would fail the same way)
        if matches!(&r, Err(e) if matches!(e.status, 0 | 401 | 403 | 507)) {
            halt.store(true, Relaxed);
        }
        r
    });
    let mut up = Vec::new();
    for ((n, d, ..), r) in todo.into_iter().zip(done) {
        match r {
            Ok(Some(now)) => up.push((now, d, n.file.clone())),
            Ok(None) => {}
            Err(e) => {
                problem.get_or_insert(e.words);
            }
        }
    }
    let far = crate::online::uploaded(lib, &at.account, &up)
        .into_iter()
        .map(|(path, f)| (Target { path, ..at.clone() }, f))
        .collect();
    Added {
        change: Change::Added(Vec::new(), far),
        same,
        problem,
    }
}

type Far1 = (Target, String, Far, String);

/// A change of those that are here, together with one of those only online.
fn with_far((here, problem): Outcome, (far, other): (Vec<Far1>, Option<String>)) -> Outcome {
    let problem = problem.or(other);
    match here {
        Change::Moved(v) if !far.is_empty() => (Change::MovedOnline(v, far), problem),
        c => (c, problem),
    }
}

/// Moves what's only online into a folder there, or gives it another name.
fn move_far(
    lib: &Library,
    far: Vec<(Target, Far)>,
    dir: &str,
    at: &str,
    name: &(dyn Fn(&Target) -> Option<String> + Sync),
    number: bool,
) -> (Vec<Far1>, Option<String>) {
    let (mut from, mut problem) = (Vec::new(), None);
    for (t, f) in far {
        let parent = lib
            .cloud_one(&f.account, &f.id)
            .ok()
            .flatten()
            .map(|c| c.parent);
        match parent {
            // (it's there already)
            Some(p) if p == at && number => {}
            Some(p) => from.push((t, f, p)),
            None => {
                problem.get_or_insert(tr!("The library doesn't have this photo yet."));
            }
        }
    }
    let done = together(&from, 4, |(t, f, _)| {
        let name = name(t).unwrap_or_else(|| f.name.clone());
        crate::online::rename(f, &name, at, number)
    });
    let mut out = Vec::new();
    let account = from.first().map(|x| x.1.account.clone());
    for ((mut t, mut f, parent), now) in from.into_iter().zip(done) {
        match now {
            Ok(now) => {
                let to = crate::online::moved(lib, &f, &t.path, dir, &now);
                f.name = to.rsplit('/').next().unwrap_or(&to).into();
                let before = std::mem::replace(&mut t.path, to);
                out.push((t, before, f, parent));
            }
            Err(e) => {
                problem.get_or_insert(e.words);
            }
        }
    }
    if let Some(a) = account {
        crate::online::join(lib, &a);
    }
    (out, problem)
}

/// `stem`: the new name without its ending, which stays.
pub fn rename(lib: &Library, target: Target, stem: &str) -> Outcome {
    let name = match target
        .path
        .rsplit('/')
        .next()
        .and_then(|n| n.rsplit_once('.'))
    {
        // (nothing typed is no name, and not one that starts with a dot)
        Some((_, ext)) if !stem.trim().is_empty() => format!("{}.{ext}", stem.trim()),
        _ => stem.trim().to_string(),
    };
    let (here, far) = apart(lib, vec![target]);
    let Some((t, f)) = far.first() else {
        return moved(lib, here, |t| files::rename(&t.root, &t.path, &name));
    };
    if let Some(why) = files::bad_name(&name) {
        return nothing(why);
    }
    if f.name == name {
        return (Change::Moved(Vec::new()), None);
    }
    let own = drivedeck_core::nextcloud::is_id(&f.account);
    if !own && f.name.to_lowercase() == name.to_lowercase() {
        return nothing(tr!(
            "Only capitals would change, and many computers don't tell those apart. Change something else too."
        ));
    }
    let Ok(Some(now)) = lib.cloud_one(&f.account, &f.id) else {
        return nothing(tr!("The library doesn't have this photo yet."));
    };
    let dir = t.path.rsplit_once('/').map_or("", |p| p.0).to_string();
    let done = move_far(lib, far, &dir, &now.parent, &|_| Some(name.clone()), false);
    with_far((Change::Moved(Vec::new()), None), done)
}

fn nothing(why: impl ToString) -> Outcome {
    (Change::Moved(Vec::new()), Some(why.to_string()))
}

/// The place you told goes along with a copy.
fn place_along(lib: &Library, account: &str, from: &str, to: &str) {
    let id = |p: &str| lib.id_of(account, p).ok().flatten();
    if let (Some(from), Some(to)) = (id(from), id(to))
        && let Ok(Some(at)) = lib.told_place(from)
    {
        let _ = lib.tell_places(&[(to, Some(at))]);
    }
}

/// An edited photo as a new file beside the original.
pub fn save_copy(lib: &Library, mut target: Target, bytes: &[u8], ext: &str) -> Outcome {
    if let (_, Some((mut t, f))) = one(lib, &target) {
        return match crate::online::write_beside(lib, &f, &t.path, bytes, ext) {
            Ok((path, new)) => {
                place_along(lib, &t.account, &t.path, &path);
                t.path = path;
                (Change::MadeOnline(t, new), None)
            }
            Err(e) => nothing(e.words),
        };
    }
    match files::write_beside(&target.root, &target.path, bytes, ext) {
        Ok(path) => {
            // (of a private one: before it's in the library)
            let _ = lib.private_too(&target.account, &target.path, &path);
            let _ = scan::add(lib, &target.account, &target.root.join(&path), &path);
            place_along(lib, &target.account, &target.path, &path);
            target.path = path;
            (Change::Made(target), None)
        }
        Err(e) => {
            let mut problem = None;
            first(&mut problem, e);
            (Change::Moved(Vec::new()), problem)
        }
    }
}

/// What Photos made of files itself by writing a place, stars, or tags in them, by what they were: an edit from
/// before that can still be taken back.
static SINCE: Mutex<BTreeMap<[u8; 32], [u8; 32]>> = Mutex::new(BTreeMap::new());

/// The same for what's only online: the account and number, its size and date, and those after.
type OnlineSince = BTreeMap<(String, String), Vec<((u64, i64), (u64, i64))>>;
static SINCE_ONLINE: Mutex<OnlineSince> = Mutex::new(BTreeMap::new());

fn placed(was: &[u8], new: &[u8]) {
    let mut all = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    all.insert(Sha256::digest(was).into(), Sha256::digest(new).into());
}

/// Did only Photos' own writing of places make one of the other?
fn only_placed(from: &[u8; 32], to: &[u8; 32]) -> bool {
    let all = SINCE.lock().unwrap_or_else(|e| e.into_inner());
    let mut at = from;
    // (put in and taken out again can go round in a circle)
    for _ in 0..=all.len() {
        if at == to {
            return true;
        }
        let Some(next) = all.get(at) else { break };
        at = next;
    }
    false
}

fn placed_online(was: &Far, now: &Far) {
    let mut all = SINCE_ONLINE.lock().unwrap_or_else(|e| e.into_inner());
    all.entry((was.account.clone(), was.id.clone()))
        .or_default()
        .push(((was.size, was.modified), (now.size, now.modified)));
}

/// What was sent once, as it is after the places Photos wrote in it since.
fn since_online(sent: &Far) -> Far {
    let all = SINCE_ONLINE.lock().unwrap_or_else(|e| e.into_inner());
    let mut now = sent.clone();
    let steps = all.get(&(sent.account.clone(), sent.id.clone()));
    // (in the order they were made)
    for (was, then) in steps.into_iter().flatten() {
        if was.0 == now.size && (was.1 - now.modified).abs() <= 1 {
            (now.size, now.modified) = *then;
        }
    }
    now
}

/// A photo changed since by something else (another app, another PC) is never written over: that
/// newer version would be lost. An error of the kind `InvalidData`: it was.
fn same(t: &Target, wrote: &[u8; 32]) -> std::io::Result<()> {
    let now: [u8; 32] = Sha256::digest(std::fs::read(t.root.join(&t.path))?).into();
    if only_placed(wrote, &now) {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        tr!("The photo was changed again since then, so it was left as it is."),
    ))
}

/// Puts a kept file's content in a photo's place, and reads it into the library. Its number there.
fn put_content(lib: &Library, t: &Target, from: &std::path::Path) -> std::io::Result<i64> {
    let file = t.root.join(&t.path);
    files::write_over(&file, &std::fs::read(from)?)?;
    let _ = scan::add(lib, &t.account, &file, &t.path);
    lib.id_of(&t.account, &t.path)
        .ok()
        .flatten()
        .ok_or_else(|| std::io::Error::other(tr!("The library doesn't have it.")))
}

/// An edited photo in the original's place. What was there is kept in `kept` first, checked, and
/// only then replaced; the very first version stays for "Back to the original".
pub fn save_over(lib: &Library, target: Target, bytes: &[u8], kept: &std::path::Path) -> Outcome {
    save_over_read(lib, target, bytes, kept, None)
}

/// What a file has in it, to tell later whether it's still the same.
pub fn content(file: &std::path::Path) -> Option<[u8; 32]> {
    Some(Sha256::digest(std::fs::read(file).ok()?).into())
}

/// The same, for one that took a while to make: `read` is what the photo was then. Another app, or
/// the sync client, may have put a newer one there since, and that would be lost.
pub fn save_over_read(
    lib: &Library,
    target: Target,
    bytes: &[u8],
    kept: &std::path::Path,
    read: Option<[u8; 32]>,
) -> Outcome {
    let file = target.root.join(&target.path);
    let id = match lib.id_of(&target.account, &target.path) {
        Ok(Some(id)) => id,
        Ok(None) => return nothing(tr!("The library doesn't have this photo yet.")),
        Err(e) => return nothing(e),
    };
    let original = match lib.original(id) {
        Ok(o) => o,
        Err(e) => return nothing(e),
    };
    let first_time = original.is_none();
    let far = one(lib, &target).1.map(|x| x.1);
    let mut sent = false;
    let done = (|| {
        std::fs::create_dir_all(kept)?;
        // (one that's only online was fetched to be edited)
        let from = match &far {
            Some(f) => crate::online::file(f, &mut |_| true)
                .map_err(|e| std::io::Error::other(e.words))?
                .unwrap_or_default(),
            None => file.clone(),
        };
        let now = std::fs::read(&from)?;
        if read.is_some_and(|r| r != <[u8; 32]>::from(Sha256::digest(&now))) {
            return Err(std::io::Error::other(tr!(
                "The file changed meanwhile. Try again."
            )));
        }
        // (kept with its date: what was told about the photo then is true of it again once it's back)
        let when = match &far {
            Some(f) => UNIX_EPOCH.checked_add(Duration::from_secs(f.modified.max(0) as u64)),
            None => std::fs::metadata(&from)?.modified().ok(),
        };
        // (the end of a long name: with the numbers before it, it has to fit still)
        let name = target.path.rsplit('/').next().unwrap_or("photo");
        let long = name.chars().count().saturating_sub(60);
        let name: String = name.chars().skip(long).collect();
        let mut n = 1;
        let was = loop {
            let was = kept.join(format!("{id}-{n}-{name}"));
            match std::fs::File::create_new(&was) {
                Ok(mut f) => {
                    use std::io::Write;
                    f.write_all(&now)?;
                    f.sync_all()?;
                    if let Some(when) = when {
                        let _ = f.set_modified(when);
                    }
                    break was;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
                Err(e) => return Err(e),
            }
        };
        if std::fs::read(&was)? != now {
            return Err(std::io::Error::other(tr!("The original couldn't be kept.")));
        }
        if first_time {
            lib.set_original(id, was.to_str())
                .map_err(std::io::Error::other)?;
        }
        if let Some(f) = &far {
            if first_time {
                crate::online::same_there(f).map_err(|e| std::io::Error::other(e.words))?;
                sent = true;
            }
            let now = crate::online::write_over(lib, f, bytes, f.modified + 1)
                .map_err(|e| std::io::Error::other(e.words))?;
            return Ok((was, Some(now)));
        }
        // (another app may have saved it while it was kept: that would be lost)
        if std::fs::read(&file)? != now {
            return Err(std::io::Error::other(tr!(
                "The file changed meanwhile. Try again."
            )));
        }
        files::write_over(&file, bytes)?;
        let _ = scan::add(lib, &target.account, &file, &target.path);
        Ok((was, None))
    })();
    match done {
        Ok((was, now)) => (
            match far.zip(now) {
                Some(both) => Change::EditedOnline(target, Box::new(both), was, original),
                None => Change::Edited(target, was, original, Sha256::digest(bytes).into()),
            },
            None,
        ),
        Err(e) => {
            // (it may have come through, and only the answer didn't: then the way back stays)
            let as_it_was = || match &far {
                Some(f) if sent => crate::online::same_there(f).is_ok(),
                _ => true,
            };
            if first_time && as_it_was() {
                let _ = lib.set_original(id, None);
            }
            let mut problem = None;
            first(&mut problem, e);
            (Change::Moved(Vec::new()), problem)
        }
    }
}

/// A kept photo is back: who was pointed out in it then is in it again.
fn as_then(lib: &Library, id: i64, kept: &std::path::Path) {
    let Ok(m) = std::fs::metadata(kept) else {
        return;
    };
    // (one that was kept before its date was has the date of the edit: that says nothing)
    let (when, made) = (m.modified().ok(), m.created().ok());
    let older = when
        .zip(made)
        .is_some_and(|(w, m)| w + Duration::from_secs(2) < m);
    if older && let Err(e) = lib.same_picture(id, scan::like(&m).1) {
        crate::note!("people of a photo that's back: {e}");
    }
}

/// A photo that was edited in its place, as it was before the first edit.
pub fn to_original(lib: &Library, target: Target, kept: &std::path::Path) -> Outcome {
    let id = lib.id_of(&target.account, &target.path).ok().flatten();
    let Some((id, original)) = id.and_then(|id| Some((id, lib.original(id).ok()??))) else {
        return nothing(tr!("Photos doesn't have the original of this photo."));
    };
    match std::fs::read(&original) {
        Ok(bytes) => {
            let done = save_over(lib, target, &bytes, kept);
            if !done.0.is_empty() {
                let _ = lib.set_original(id, None);
                as_then(lib, id, std::path::Path::new(&original));
            }
            done
        }
        Err(e) => {
            let mut problem = None;
            first(&mut problem, e);
            (Change::Moved(Vec::new()), problem)
        }
    }
}

/// How long a photo is kept as it was before its place was written into it.
const KEPT: std::time::Duration = std::time::Duration::from_secs(30 * 24 * 3600);

/// Copies in Photos' own folder for that, older than they need to be.
fn clear_kept(kept: &std::path::Path) {
    for e in std::fs::read_dir(kept).into_iter().flatten().flatten() {
        let old = e.metadata().ok().filter(|m| m.is_file()).is_some_and(|m| {
            m.modified()
                .is_ok_and(|t| t.elapsed().is_ok_and(|t| t > KEPT))
        });
        let ours = e.file_name().to_string_lossy().starts_with("before-");
        if old && ours {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Keeps a photo as it was, for a month. Gives where.
fn keep_before(was: &[u8], name: &str, kept: &std::path::Path) -> std::io::Result<PathBuf> {
    use std::io::Write;
    std::fs::create_dir_all(kept)?;
    let name = &*files::local_name(name);
    let name: String = name
        .chars()
        .skip(name.chars().count().saturating_sub(60))
        .collect();
    let now = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut n = 1;
    loop {
        let copy = kept.join(format!("before-{now}-{n}-{name}"));
        match std::fs::File::create_new(&copy) {
            Ok(mut f) => {
                let done = f.write_all(was).and_then(|()| f.sync_all());
                if done.is_err() {
                    // (half a copy is none)
                    let _ = std::fs::remove_file(&copy);
                }
                return done.map(|()| copy);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Keeps no more than `most` bytes of those copies: the oldest go.
fn keep_under(kept: &std::path::Path, most: u64) {
    let mut all: Vec<_> = (std::fs::read_dir(kept).into_iter().flatten().flatten())
        .filter(|e| e.file_name().to_string_lossy().starts_with("before-"))
        .filter_map(|e| {
            let m = e.metadata().ok().filter(|m| m.is_file())?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    all.sort();
    let mut now: u64 = all.iter().map(|a| a.1).sum();
    for (_, size, file) in all {
        if now <= most {
            break;
        }
        if std::fs::remove_file(file).is_ok() {
            now -= size;
        }
    }
}

/// Writes something into the photo's notes (`with` makes the new file of the old one): a copy of it is
/// kept and checked first, and what's on the drive afterwards is read again. If that isn't what it
/// should be, the photo is put back. Says whether anything had to change. An error of the kind
/// `InvalidData`: this file can't hold it.
fn rewrite(
    file: &std::path::Path,
    with: impl FnOnce(&[u8]) -> Result<Vec<u8>, String>,
    kept: &std::path::Path,
) -> std::io::Result<bool> {
    use std::io::Error;
    let was = std::fs::read(file)?;
    let new = with(&was).map_err(|e| Error::new(std::io::ErrorKind::InvalidData, e))?;
    if new == was {
        return Ok(false);
    }
    let copy = keep_before(
        &was,
        &file.file_name().unwrap_or_default().to_string_lossy(),
        kept,
    )?;
    // (the copy is right, and the photo is still the one it's of)
    if std::fs::read(&copy)? != was || std::fs::read(file)? != was {
        return Err(Error::other(tr!("The file changed meanwhile. Try again.")));
    }
    files::write_over(file, &new)?;
    if std::fs::read(file)? != new {
        files::write_over(file, &was)?;
        return Err(Error::other(tr!("The original couldn't be kept.")));
    }
    placed(&was, &new);
    Ok(true)
}

/// The same for a place.
fn write_place(
    file: &std::path::Path,
    at: Option<(f64, f64)>,
    kept: &std::path::Path,
) -> std::io::Result<()> {
    rewrite(
        file,
        |was| crate::engine::place_in::with_place(was, at),
        kept,
    )
    .map(|_| ())
}

/// A photo, and where it was taken.
pub type Placed = (Target, Option<(f64, f64)>);

/// Those whose file could hold it but doesn't, as it couldn't be written just now: to be tried again.
/// And why, of the first.
#[derive(Debug, Default)]
pub struct Unsaved {
    pub these: Vec<Placed>,
    pub why: Option<String>,
}

/// Notes where photos were taken (None: what the photo said itself, if it did): in the photo itself
/// where that's possible, else beside it. The changed ones, with what was noted before, and for how
/// many it's only kept beside. `kept`: where photos stay as they were for a month.
pub fn tell_places(
    lib: &Library,
    of: Vec<Placed>,
    kept: &std::path::Path,
) -> rusqlite::Result<(Vec<Placed>, usize, Unsaved)> {
    clear_kept(kept);
    let (mut changed, mut beside, mut unsaved) = (Vec::new(), 0, Unsaved::default());
    // (a few at a time, each finished before the next: if the computer stops halfway, what Photos
    // knows and what the files say still belong together)
    let mut of = of.into_iter();
    loop {
        let some: Vec<_> = of.by_ref().take(16).collect();
        if some.is_empty() {
            break;
        }
        let before = changed.len();
        match tell_some(lib, some.clone(), kept, &mut changed, &mut unsaved) {
            Ok(n) => beside += n,
            // (what's done is done, and can be undone)
            Err(e) if changed.is_empty() => return Err(e),
            Err(e) => {
                let done = |t: &Target| changed[before..].iter().any(|c| c.0 == *t);
                let rest = some.into_iter().filter(|x| !done(&x.0));
                unsaved.these.extend(rest.chain(of));
                unsaved.why.get_or_insert(e.to_string());
                break;
            }
        }
    }
    Ok((changed, beside, unsaved))
}

/// The same for one that's only online, whose version without it stays on OneDrive. (A Nextcloud server
/// may keep none: a copy stays here then, as for those on this computer.)
/// Gives what was sent, and OneDrive's answer.
/// An error of the kind `InvalidData`: this file can't hold one.
fn write_place_online(
    f: &Far,
    at: Option<(f64, f64)>,
    kept: &std::path::Path,
) -> std::io::Result<(Vec<u8>, serde_json::Value)> {
    use std::io::{Error, ErrorKind};
    let file = crate::online::file(f, &mut |_| true)
        .map_err(|e| Error::other(e.words))?
        .unwrap_or_default();
    let now = std::fs::read(file)?;
    let new = crate::engine::place_in::with_place(&now, at)
        .map_err(|e| Error::new(ErrorKind::InvalidData, e))?;
    if drivedeck_core::nextcloud::is_id(&f.account) {
        let copy = keep_before(&now, &f.name.replace('/', "_"), kept)?;
        if std::fs::read(copy)? != now {
            return Err(Error::other(tr!("The original couldn't be kept.")));
        }
    }
    let sent =
        crate::online::send_over(f, &new, f.modified + 1).map_err(|e| Error::other(e.words))?;
    Ok((new, sent))
}

fn tell_some(
    lib: &Library,
    of: Vec<Placed>,
    kept: &std::path::Path,
    changed: &mut Vec<Placed>,
    unsaved: &mut Unsaved,
) -> rusqlite::Result<usize> {
    struct Told {
        t: Target,
        id: i64,
        at: Option<(f64, f64)>,
        before: Option<(f64, f64)>,
        own: Option<(f64, f64)>,
        was_in: bool,
        write: bool,
        /// Its size and time, as the library has them.
        known: Option<(u64, i64)>,
    }
    let mut all = Vec::new();
    for (t, at) in of {
        let Some(id) = lib.id_of(&t.account, &t.path)? else {
            unsaved.these.push((t, at));
            continue;
        };
        let was_in = lib.place_in_file(id)?;
        let own = lib.own_place(id)?;
        let before = lib.told_place(id)?;
        // (taken away: only from a photo it was put in)
        let write = crate::engine::place_in::can(&t.root.join(&t.path)) && (at.is_some() || was_in);
        let known = lib.known(&t.account, &t.path)?.map(|k| (k.0, k.1));
        if at.is_some() {
            // (known already, but the photo doesn't say it yet: it couldn't be written the last time)
            let again = write && !was_in && before.is_some();
            if lib.tell_places(&[(id, at)])?.is_empty() && !again {
                continue;
            }
            // (said before it's written: stopped in between, it can still be taken out again)
            lib.set_place_in_file(id, write || was_in)?;
        } else if before.is_none() {
            continue;
        }
        all.push(Told {
            t,
            id,
            at,
            before,
            own,
            was_in,
            write,
            known,
        });
    }
    let (written, as_known): (Vec<_>, Vec<bool>) = together(&all, 8, |o| {
        let file = o.t.root.join(&o.t.path);
        let now = std::fs::metadata(&file).ok().map(|m| scan::like(&m));
        let done = match o.write {
            true => write_place(&file, o.at.or(o.own), kept),
            false => Err(std::io::ErrorKind::InvalidData.into()),
        };
        (done, now.is_some() && now == o.known)
    })
    .into_iter()
    .unzip();
    // (those that are only online: a few at a time, or many would take minutes)
    let far: Vec<Option<Far>> = all
        .iter()
        .zip(&written)
        .map(|(o, done)| {
            (o.write && done.is_err())
                .then(|| one(lib, &o.t).1.map(|f| f.1))
                .flatten()
        })
        .collect();
    let jobs: Vec<_> = all.iter().zip(&far).collect();
    let sent = together(&jobs, 4, |(o, f)| {
        f.as_ref()
            .map(|f| write_place_online(f, o.at.or(o.own), kept))
    });
    let (mut beside, mut accounts) = (0, std::collections::BTreeSet::new());
    let all = all.into_iter().zip(written).zip(as_known);
    for ((((o, mut written), as_known), f), sent) in all.zip(far).zip(sent) {
        if let (Some(f), Some(sent)) = (f, sent) {
            written = sent.map(|(bytes, sent)| {
                placed_online(&f, &crate::online::sent_over(lib, &f, &bytes, &sent));
                accounts.insert(f.account);
            });
        }
        // (one that can't hold it is only told; one that couldn't be written is to be tried again)
        let why = written
            .as_ref()
            .err()
            .filter(|e| o.write && e.kind() != std::io::ErrorKind::InvalidData)
            .map(|e| e.to_string());
        let written = written.is_ok();
        let Told {
            t, id, at, known, ..
        } = o;
        let stays = !written && o.was_in;
        if why.is_some() || stays {
            unsaved.these.push((t.clone(), at));
        }
        unsaved.why = unsaved.why.take().or(why);
        if stays {
            // (the photo still says the old one: so does Photos)
            if at.is_some() {
                lib.tell_places(&[(id, o.before)])?;
                lib.set_place_in_file(id, true)?;
            }
            continue;
        }
        if at.is_none() {
            // (only now that the photo says its own again)
            lib.tell_places(&[(id, None)])?;
        }
        if written {
            let file = t.root.join(&t.path);
            if file.exists() {
                let _ = scan::add(lib, &t.account, &file, &t.path);
                // (only its notes are others: who's in it needn't be looked for again)
                if let Some((_, was)) = known.filter(|_| as_known) {
                    lib.same_picture(id, was)?;
                }
            }
        } else if at.is_some() {
            lib.set_place_in_file(id, false)?;
            beside += 1;
        }
        changed.push((t, o.before));
    }
    for a in accounts {
        crate::online::join(lib, &a);
    }
    Ok(beside)
}

/// Is the drive with a photo's folder there? (An empty folder that had photos is most likely only the
/// place its drive goes.)
pub fn is_connected(lib: &Library, t: &Target) -> bool {
    std::fs::read_dir(&t.root).is_ok_and(|mut d| d.next().is_some())
        || t.root.is_dir() && !lib.has_files(&t.account).unwrap_or(true)
}

/// What an error says about trying again: not when the file is gone though its drive is there.
fn gone(lib: &Library, t: &Target, file: &std::path::Path) -> bool {
    is_connected(lib, t) && file.symlink_metadata().is_err()
}

/// Takes a change back. Says how many came back, and when some couldn't, why, and what can be tried
/// again: what never will work isn't in there, or it would be in the way of all that was done before.
pub fn undo(
    lib: &Library,
    change: Change,
    trash: &std::path::Path,
) -> (usize, Option<(Change, String)>) {
    let (total, mut problem) = (change.len(), None);
    let mut never = 0;
    let left = match change {
        Change::Deleted(v) => {
            let mut left = Vec::new();
            // (in the empty place of a drive that isn't there they'd be lost from sight)
            let mut roots = std::collections::HashMap::new();
            for (t, _) in &v {
                roots
                    .entry(t.root.clone())
                    .or_insert_with(|| is_connected(lib, t));
            }
            let up = |t: &Target| t.path.rsplit_once('/').map_or("", |(d, _)| d).to_string();
            // (what the library has at their own path may well be they themselves, online)
            let names = names_for(None, v.iter().map(|x| &x.0), &up);
            let back = together(&v, 16, |(t, trashed)| {
                if !roots[&t.root] {
                    return Err(std::io::Error::other(tr!(
                        "The drive with that folder isn't connected."
                    )));
                }
                let name = names.get(&(t.account.clone(), t.path.clone()));
                files::restore(trashed, name.map(String::as_str)).map(|at| (scan::facts(&at), at))
            });
            for ((t, trashed), back) in v.into_iter().zip(back) {
                match back {
                    Ok((facts, at)) => {
                        if let (Ok(rel), Ok(f)) = (at.strip_prefix(&t.root), facts) {
                            let rel = crate::storage::key(rel);
                            if rel != t.path {
                                let _ = lib.yours_follow(&t.account, &t.path, &rel, f.like());
                            } else {
                                let _ = lib.returned(&t.account, &rel, f.like());
                            }
                            let _ = scan::put(lib, &t.account, &rel, &f);
                        }
                    }
                    Err(e) => {
                        first(&mut problem, e);
                        if gone(lib, &t, &trashed.file) {
                            never += 1;
                        } else {
                            left.push((t, trashed));
                        }
                    }
                }
            }
            Change::Deleted(left)
        }
        Change::DeletedOnline(here, far) => {
            let all = here.len();
            let (back, left) = undo(lib, Change::Deleted(here), trash);
            let here = match left {
                Some((Change::Deleted(v), why)) => {
                    problem = Some(why);
                    v
                }
                _ => Vec::new(),
            };
            never += all - back - here.len();
            let back = together(&far, 4, |(_, f)| crate::online::call_back(f));
            let mut left = Vec::new();
            for ((t, f), now) in far.into_iter().zip(back) {
                match now {
                    Ok(now) => {
                        crate::online::back(lib, &f, &t.path, &now);
                        // (a folder: what's in it comes with the next look)
                        if now["folder"].is_object() {
                            crate::online::look_again();
                        }
                    }
                    Err(e) => {
                        let lost = e.status == 404;
                        if lost {
                            let _ = lib.not_in_cloud_bin(&t.account, &f.id);
                        }
                        problem.get_or_insert(if lost {
                            crate::storage::said_of(
                                &f.account,
                                tr!("OneDrive's recycle bin doesn't have it any more."),
                            )
                        } else {
                            e.words
                        });
                        if lost || !crate::online::can_restore(&f.account) {
                            never += 1;
                        } else {
                            left.push((t, f));
                        }
                    }
                }
            }
            Change::DeletedOnline(here, left)
        }
        Change::Added(here, far) => {
            let (mut here_left, mut left) = (Vec::new(), Vec::new());
            for t in here {
                match files::trash(&t.root.join(&t.path), &t.root, trash) {
                    Ok(_) => {
                        let _ = lib.deleted(&t.account, &t.path);
                    }
                    Err(e) => {
                        first(&mut problem, e);
                        if gone(lib, &t, &t.root.join(&t.path)) {
                            never += 1;
                            let _ = lib.deleted(&t.account, &t.path);
                        } else {
                            here_left.push(t);
                        }
                    }
                }
            }
            let gone = together(&far, 4, |(_, f)| crate::online::delete(f));
            for ((t, f), gone) in far.into_iter().zip(gone) {
                match gone {
                    Err(e) if e.status != 404 => {
                        problem.get_or_insert(e.words);
                        left.push((t, f));
                    }
                    _ => {
                        let _ = lib.cloud_news(&t.account, &[News::Gone(f.id.clone())]);
                        let _ = lib.deleted(&t.account, &t.path);
                    }
                }
            }
            Change::Added(here_left, left)
        }
        Change::Moved(v) => {
            let mut left = Vec::new();
            // (the last one first: names given one after the other come free again)
            for (t, before) in v.into_iter().rev() {
                match files::put_back(&t.root, &t.path, &before) {
                    Ok(at) => {
                        let _ = lib.moved(&t.account, &t.path, &at);
                    }
                    Err(e) => {
                        first(&mut problem, e);
                        if gone(lib, &t, &t.root.join(&t.path)) {
                            never += 1;
                        } else {
                            left.push((t, before));
                        }
                    }
                }
            }
            Change::Moved(left)
        }
        Change::MovedOnline(here, far) => {
            let all = here.len();
            let (back, left) = undo(lib, Change::Moved(here), trash);
            let here = match left {
                Some((Change::Moved(v), why)) => {
                    problem = Some(why);
                    v
                }
                _ => Vec::new(),
            };
            never += all - back - here.len();
            let mut left = Vec::new();
            let accounts: std::collections::BTreeSet<String> =
                far.iter().map(|x| x.2.account.clone()).collect();
            for (t, before, f, parent) in far.into_iter().rev() {
                let (dir, name) = before.rsplit_once('/').unwrap_or(("", &before));
                match crate::online::rename(&f, name, &parent, true) {
                    Ok(now) => {
                        crate::online::moved(lib, &f, &t.path, dir, &now);
                    }
                    Err(e) => {
                        problem.get_or_insert(e.words);
                        if e.status == 404 {
                            never += 1;
                        } else {
                            left.push((t, before, f, parent));
                        }
                    }
                }
            }
            for a in accounts {
                crate::online::join(lib, &a);
            }
            Change::MovedOnline(here, left)
        }
        Change::Many(all) => {
            let mut left = Vec::new();
            for c in all.into_iter().rev() {
                let all = c.len();
                let (back, rest) = undo(lib, c, trash);
                never += all - back;
                if let Some((c, why)) = rest {
                    problem.get_or_insert(why);
                    never -= c.len();
                    left.extend((!c.is_empty()).then_some(c));
                }
            }
            left.reverse();
            Change::Many(left)
        }
        Change::MadeOnline(t, f) => match crate::online::delete(&f) {
            // (gone already: that's what was wanted)
            r if r.as_ref().err().is_none_or(|e| e.status == 404) => {
                let _ = lib.cloud_news(&t.account, &[News::Gone(f.id.clone())]);
                let _ = lib.deleted(&t.account, &t.path);
                Change::Moved(Vec::new())
            }
            r => {
                problem = r.err().map(|e| e.words);
                Change::MadeOnline(t, f)
            }
        },
        Change::EditedOnline(t, both, was, original) => {
            let done = std::fs::read(&was)
                .map_err(|e| (e.to_string(), true))
                .and_then(|b| {
                    // (not over what someone made of it since)
                    let (before, now) = &*both;
                    let write = |f: &Far| crate::online::write_over(lib, f, &b, before.modified);
                    // (as it was sent; else as it is after a place was written in it)
                    let since = since_online(now);
                    write(now)
                        .or_else(|e| match e.status {
                            412 if since != *now => write(&since),
                            _ => Err(e),
                        })
                        .map_err(|e| (e.words, [404, 412].contains(&e.status)))
                });
            match done {
                Ok(_) => {
                    if let Ok(Some(id)) = lib.id_of(&t.account, &t.path) {
                        let _ = lib.set_original(id, original.as_deref());
                    }
                    Change::Moved(Vec::new())
                }
                Err((e, for_good)) => {
                    problem = Some(e);
                    if for_good {
                        never += 1;
                        Change::Moved(Vec::new())
                    } else {
                        Change::EditedOnline(t, both, was, original)
                    }
                }
            }
        }
        // (none of them is chosen, nor kept apart)
        Change::Apart(ids) => match lib.set_stacked(&ids, Some(-1)) {
            Ok(()) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::Apart(ids)
            }
        },
        Change::Private(ids, on) => match lib.set_private(&ids, !on) {
            Ok(_) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::Private(ids, on)
            }
        },
        Change::Marked(was) => match lib.marks_back(&was) {
            Ok(()) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::Marked(was)
            }
        },
        Change::Hearts(ids, on) => match lib.set_hearts(&ids, !on) {
            Ok(_) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::Hearts(ids, on)
            }
        },
        Change::NoReceipts(ids, not) => match lib.no_receipts(&ids, !not) {
            Ok(_) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::NoReceipts(ids, not)
            }
        },
        Change::Album(album, ids, in_it) => match lib.set_in_album(album, &ids, !in_it) {
            Ok(_) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::Album(album, ids, in_it)
            }
        },
        Change::AlbumInside(album, was) => match lib.set_album_inside(album, was) {
            Ok(()) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::AlbumInside(album, was)
            }
        },
        Change::AlbumGone(album) => match lib.set_album_gone(album, false) {
            Ok(()) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::AlbumGone(album)
            }
        },
        Change::Places(before, kept) => match tell_places(lib, before.clone(), &kept) {
            Ok((.., left)) if left.these.is_empty() => Change::Moved(Vec::new()),
            Ok((.., mut left)) => {
                let all = left.these.len();
                (left.these).retain(|(t, _)| !matches!(lib.id_of(&t.account, &t.path), Ok(None)));
                never += all - left.these.len();
                problem = Some(left.why.unwrap_or_else(|| {
                    tr!("The photo couldn't be changed, so its location stays")
                }));
                Change::Places(left.these, kept)
            }
            Err(e) => {
                problem = Some(e.to_string());
                Change::Places(before, kept)
            }
        },
        Change::People(before) => match lib.people_back(&before) {
            Ok(()) => Change::Moved(Vec::new()),
            Err(e) => {
                problem = Some(e.to_string());
                Change::People(before)
            }
        },
        Change::Made(t) => match files::trash(&t.root.join(&t.path), &t.root, trash) {
            Ok(_) => {
                let _ = lib.deleted(&t.account, &t.path);
                Change::Moved(Vec::new())
            }
            Err(e) => {
                first(&mut problem, e);
                if gone(lib, &t, &t.root.join(&t.path)) {
                    never += 1;
                    Change::Moved(Vec::new())
                } else {
                    Change::Made(t)
                }
            }
        },
        Change::Edited(t, was, original, wrote) => {
            match same(&t, &wrote).and_then(|()| put_content(lib, &t, &was)) {
                Ok(id) => {
                    let _ = lib.set_original(id, original.as_deref());
                    as_then(lib, id, &was);
                    Change::Moved(Vec::new())
                }
                Err(e) => {
                    let for_good = e.kind() == std::io::ErrorKind::InvalidData
                        || !was.exists()
                        || gone(lib, &t, &t.root.join(&t.path));
                    first(&mut problem, e);
                    if for_good {
                        never += 1;
                        Change::Moved(Vec::new())
                    } else {
                        Change::Edited(t, was, original, wrote)
                    }
                }
            }
        }
    };
    let back = total - left.len() - never;
    (back, problem.map(|p| (left, p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn nothing_comes_back_where_a_drive_is_missing() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash) = (d.path().join("drive"), d.path().join("Trash"));
        fs::create_dir_all(root.join("Trips")).unwrap();
        let lib = Library::in_memory().unwrap();
        for p in ["Trips/1.jpg", "2.jpg"] {
            fs::write(root.join(p), p).unwrap();
            scan::add(&lib, "a", &root.join(p), p).unwrap();
        }
        let t = Target {
            account: "a".into(),
            root: root.clone(),
            path: "Trips/1.jpg".into(),
        };
        let (mut c, _) = delete(&lib, vec![t], &trash);
        // (unplugged: its place is gone, or an empty folder)
        let away = d.path().join("away");
        fs::rename(&root, &away).unwrap();
        for empty in [false, true] {
            if empty {
                fs::create_dir(&root).unwrap();
            }
            let (back, left) = undo(&lib, c, &trash);
            assert_eq!(back, 0);
            c = left.expect("kept for later").0;
            assert!(!root.join("Trips").exists());
        }
        // (and there again)
        fs::remove_dir(&root).unwrap();
        fs::rename(&away, &root).unwrap();
        let (back, left) = undo(&lib, c, &trash);
        assert!(back == 1 && left.is_none() && root.join("Trips/1.jpg").exists());
    }

    #[test]
    fn an_edit_comes_back_after_a_place_was_written_and_what_never_can_is_let_go() {
        let d = tempfile::tempdir().unwrap();
        let (root, kept) = (d.path().join("root"), d.path().join("kept"));
        fs::create_dir_all(&root).unwrap();
        let lib = Library::in_memory().unwrap();
        let t = |p: &str| Target {
            account: "a".into(),
            root: root.clone(),
            path: p.into(),
        };
        let picture = |v: u8| {
            let mut b = std::io::Cursor::new(Vec::new());
            image::RgbImage::from_pixel(20, 10, image::Rgb([v; 3]))
                .write_to(&mut b, image::ImageFormat::Jpeg)
                .unwrap();
            b.into_inner()
        };
        let (file, plain) = (root.join("1.jpg"), picture(20));
        fs::write(&file, &plain).unwrap();
        scan::add(&lib, "a", &file, "1.jpg").unwrap();
        let edit = |v| save_over(&lib, t("1.jpg"), &picture(v), &kept).0;
        let one = Some((47.6, -122.4));
        let first = edit(200);
        let (done, ..) = tell_places(&lib, vec![(t("1.jpg"), one)], &kept).unwrap();
        assert!(
            undo(&lib, Change::Places(done, kept.clone()), d.path())
                .1
                .is_none()
        );
        assert_eq!(undo(&lib, first, d.path()).0, 1);
        assert_eq!(fs::read(&file).unwrap(), plain);

        // (changed by another app: left as it is, and not tried again)
        let c = edit(200);
        fs::write(&file, picture(90)).unwrap();
        let (back, left) = undo(&lib, c, d.path());
        assert_eq!((back, left.unwrap().0.len()), (0, 0));
        assert_eq!(fs::read(&file).unwrap(), picture(90));

        // (its place in the bin is empty; what's moved is gone)
        let (c, _) = delete(&lib, vec![t("1.jpg")], &d.path().join("Trash"));
        if let Change::Deleted(v) = &c {
            fs::remove_file(&v[0].1.file).unwrap();
        }
        let (back, left) = undo(&lib, c, d.path());
        assert_eq!((back, left.unwrap().0.len()), (0, 0));
        fs::write(root.join("2.jpg"), &plain).unwrap();
        let c = Change::Moved(vec![(t("3.jpg"), "4.jpg".into())]);
        assert_eq!(undo(&lib, c, d.path()).1.unwrap().0.len(), 0);
        // (added, and one of them was deleted by another app)
        let c = Change::Added(vec![t("3.jpg"), t("2.jpg")], Vec::new());
        let (back, left) = undo(&lib, c, &d.path().join("Trash"));
        assert_eq!((back, left.unwrap().0.len()), (1, 0));
        assert!(!root.join("2.jpg").exists());
    }

    #[test]
    fn what_comes_of_a_private_photo_is_private() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash) = (d.path().join("root"), d.path().join("Trash"));
        fs::create_dir_all(&root).unwrap();
        let lib = Library::in_memory().unwrap();
        let t = || Target {
            account: "a".into(),
            root: root.clone(),
            path: "1.jpg".into(),
        };
        let add = |p: &str, what: &str| {
            fs::write(root.join(p), what).unwrap();
            scan::add(&lib, "a", &root.join(p), p).unwrap();
            lib.id_of("a", p).unwrap().unwrap()
        };
        let hidden = |p: &str| {
            let id = lib.id_of("a", p).unwrap().expect(p);
            lib.private().unwrap().contains(&id)
        };
        let id = add("1.jpg", "secret");
        add("2.jpg", "open");
        lib.set_private(&[id], true).unwrap();
        assert!(save_copy(&lib, t(), b"copy", "jpg").1.is_none());
        assert!(hidden("1 (edited).jpg") && !hidden("2.jpg"));
        // (deleted, and another one of that name came: both are what they were)
        let (c, _) = delete(&lib, vec![t()], &trash);
        add("1.jpg", "someone else's");
        assert_eq!(undo(&lib, c, &trash).0, 1);
        assert_eq!(fs::read(root.join("1 (2).jpg")).unwrap(), b"secret");
        assert!(hidden("1 (2).jpg") && !hidden("1.jpg"));
        // (a copy of an open one stays open)
        let t2 = Target {
            path: "2.jpg".into(),
            ..t()
        };
        save_copy(&lib, t2, b"copy", "jpg");
        assert!(!hidden("2 (edited).jpg"));
    }

    #[test]
    fn an_edit_online_is_known_after_places_were_written() {
        let far = |size, modified| Far {
            account: "since".into(),
            id: "1".into(),
            size,
            modified,
            name: "a.jpg".into(),
            video: false,
        };
        assert_eq!(since_online(&far(10, 100)).size, 10);
        placed_online(&far(10, 100), &far(12, 101));
        placed_online(&far(12, 101), &far(11, 102));
        let now = since_online(&far(10, 100));
        assert_eq!((now.size, now.modified), (11, 102));
        // (another version isn't)
        assert_eq!(since_online(&far(9, 100)).size, 9);
    }

    #[test]
    fn those_with_one_name_keep_it_when_it_is_taken() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash) = (d.path().join("root"), d.path().join("Trash"));
        fs::create_dir_all(root.join("Trips")).unwrap();
        let lib = Library::in_memory().unwrap();
        let t = |path: &str| Target {
            account: "a".into(),
            root: root.clone(),
            path: path.into(),
        };
        for p in ["1.jpg", "1.cr2", "2.jpg", "2.mov", "Trips/1.JPG"] {
            fs::write(root.join(p), p).unwrap();
            scan::add(&lib, "a", &root.join(p), p).unwrap();
        }
        let four = ["1.jpg", "1.cr2", "2.jpg", "2.mov"];
        let (c, problem) = move_to(&lib, four.map(t).to_vec(), "Trips");
        assert!(c.len() == 4 && problem.is_none());
        for (p, was) in [
            ("1 (2).jpg", "1.jpg"),
            ("1 (2).cr2", "1.cr2"),
            ("2.mov", "2.mov"),
        ] {
            let at = root.join("Trips").join(p);
            assert_eq!(fs::read_to_string(at).unwrap(), was);
        }
        undo(&lib, c, &trash);
        assert!(four.iter().all(|p| root.join(p).exists()));

        // from two folders at once, with the same names: each pair stays one
        fs::create_dir_all(root.join("A")).unwrap();
        fs::create_dir_all(root.join("B")).unwrap();
        for p in ["A/3.jpg", "B/3.jpg", "B/3.mov"] {
            fs::write(root.join(p), p).unwrap();
            scan::add(&lib, "a", &root.join(p), p).unwrap();
        }
        let three = ["A/3.jpg", "B/3.jpg", "B/3.mov"];
        let (c, _) = move_to(&lib, three.map(t).to_vec(), "New");
        for (p, was) in [
            ("3.jpg", "A/3.jpg"),
            ("3 (2).jpg", "B/3.jpg"),
            ("3 (2).mov", "B/3.mov"),
        ] {
            assert_eq!(fs::read_to_string(root.join("New").join(p)).unwrap(), was);
        }
        undo(&lib, c, &trash);

        // deleted, and one of the names is taken when they come back
        let (c, _) = delete(&lib, vec![t("B/3.jpg"), t("B/3.mov")], &trash);
        fs::write(root.join("B/3.jpg"), "new").unwrap();
        undo(&lib, c, &trash);
        assert!(root.join("B/3 (2).jpg").exists() && root.join("B/3 (2).mov").exists());
        // (the library still knows it, as when it's online too: that's no other photo)
        let (c, _) = delete(&lib, vec![t("A/3.jpg")], &trash);
        fs::write(root.join("A/other"), "").unwrap();
        let there = root.join("B/3.jpg");
        scan::add(&lib, "a", &there, "A/3.jpg").unwrap();
        undo(&lib, c, &trash);
        assert!(root.join("A/3.jpg").exists() && !root.join("A/3 (2).jpg").exists());

        // added from a camera, twice
        let card = d.path().join("card");
        fs::create_dir_all(&card).unwrap();
        let new = ["1.jpg", "1.cr2"].map(|n| {
            fs::write(card.join(n), format!("card {n}")).unwrap();
            New {
                file: card.join(n),
                dir: String::new(),
                size: 9,
            }
        });
        let a = add(&lib, &t(""), "Trips", &new, true, &|_| true);
        assert!(a.change.len() == 2 && a.same == 0);
        assert!(root.join("Trips/1 (2).jpg").exists() && root.join("Trips/1 (2).cr2").exists());
        let a = add(&lib, &t(""), "Trips", &new, true, &|_| true);
        assert!(a.change.is_empty() && a.same == 2);

        // renamed: only when all of them can be
        let (one, two) = (t("2.jpg"), t("2.mov"));
        assert!(may_be_called(&lib, &[&one, &two], "Beach"));
        fs::write(root.join("beach.MOV"), "x").unwrap();
        assert!(!may_be_called(&lib, &[&one, &two], "Beach"));
        assert!(may_be_called(&lib, &[&one, &two], "2"));
    }

    #[test]
    fn files_and_library_go_together_and_come_back() {
        let d = std::env::temp_dir().join(format!("ddp-changes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (root, trash) = (d.join("root"), d.join("Trash"));
        fs::create_dir_all(root.join("Trips")).unwrap();
        let lib = Library::in_memory().unwrap();
        let t = |path: &str| Target {
            account: "a".into(),
            root: root.clone(),
            path: path.into(),
        };
        for p in ["Trips/1.jpg", "Trips/2.jpg", "3.jpg"] {
            fs::write(root.join(p), p).unwrap();
            scan::add(&lib, "a", &root.join(p), p).unwrap();
        }
        let paths = || {
            let mut v: Vec<String> = lib
                .timeline()
                .unwrap()
                .into_iter()
                .map(|i| i.path)
                .collect();
            v.sort();
            v
        };
        let start = paths();
        assert_eq!(start.len(), 3);

        let (c, problem) = delete(
            &lib,
            vec![t("Trips/1.jpg"), t("gone.jpg"), t("3.jpg")],
            &trash,
        );
        assert_eq!(c.len(), 2);
        assert_eq!(problem.as_deref(), Some("The file isn't there any more."));
        assert_eq!(paths(), ["Trips/2.jpg"]);
        assert!(!root.join("3.jpg").exists());
        let (back, left) = undo(&lib, c, &trash);
        assert!(back == 2 && left.is_none());
        assert_eq!(paths(), start);
        assert_eq!(fs::read_to_string(root.join("3.jpg")).unwrap(), "3.jpg");

        let (c, problem) = move_to(&lib, vec![t("Trips/1.jpg"), t("3.jpg")], "Trips");
        assert!(c.len() == 1 && problem.is_none(), "one was there already");
        assert_eq!(paths(), ["Trips/1.jpg", "Trips/2.jpg", "Trips/3.jpg"]);
        undo(&lib, c, &trash);
        assert_eq!(paths(), start);

        let (c, _) = rename(&lib, t("3.jpg"), " Best one ");
        assert_eq!(paths()[0], "Best one.jpg");
        undo(&lib, c, &trash);
        assert_eq!(paths(), start);
        let (c, problem) = rename(&lib, t("3.jpg"), "  ");
        assert!(c.is_empty() && problem.is_some());
        assert_eq!(paths(), start);

        // a trash emptied in between: said, and not in the way of what was done before
        let (c, _) = delete(&lib, vec![t("3.jpg")], &trash);
        let there = files::trashed(std::slice::from_ref(&root), &trash);
        assert_eq!(there.len(), 1);
        fs::remove_file(&there[0].0.file).unwrap();
        let (back, left) = undo(&lib, c, &trash);
        assert!(back == 0 && left.is_some_and(|l| l.0.is_empty()));
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn many_go_at_once_and_all_come_back() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash) = (d.path().join("root"), d.path().join("trash"));
        let lib = Library::in_memory().unwrap();
        // (forty in two folders with the same names: each needs one of its own in the trash)
        let targets: Vec<Target> = (0..80)
            .map(|n| Target {
                account: "a".into(),
                root: root.clone(),
                path: format!("{}/{}.jpg", n % 2, n / 2),
            })
            .collect();
        for t in &targets {
            let f = t.root.join(&t.path);
            fs::create_dir_all(f.parent().unwrap()).unwrap();
            fs::write(&f, &t.path).unwrap();
            scan::add(&lib, "a", &f, &t.path).unwrap();
        }
        fs::remove_file(root.join("1/7.jpg")).unwrap();
        let (change, problem) = delete(&lib, targets.clone(), &trash);
        assert!(change.len() == 79 && problem.is_some());
        assert_eq!(
            lib.timeline().unwrap().len(),
            1,
            "the one that wasn't there"
        );
        let there = files::trashed(std::slice::from_ref(&root), &trash);
        assert_eq!(there.len(), 79);
        assert!(undo(&lib, change, &trash).1.is_none());
        for t in targets.iter().filter(|t| t.path != "1/7.jpg") {
            assert_eq!(fs::read_to_string(t.root.join(&t.path)).unwrap(), t.path);
        }
    }

    #[test]
    fn a_told_place_is_written_into_the_photo_and_taken_out_again() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        fs::create_dir_all(&root).unwrap();
        let lib = Library::in_memory().unwrap();
        let t = |p: &str| Target {
            account: "a".into(),
            root: root.clone(),
            path: p.into(),
        };
        image::RgbImage::from_pixel(40, 30, image::Rgb([9, 99, 200]))
            .save(root.join("1.jpg"))
            .unwrap();
        let plain = fs::read(root.join("1.jpg")).unwrap();
        fs::write(root.join("2.mp4"), "a video").unwrap();
        for p in ["1.jpg", "2.mp4"] {
            scan::add(&lib, "a", &root.join(p), p).unwrap();
        }
        let id = lib.id_of("a", "1.jpg").unwrap().unwrap();
        let says = || {
            let m = crate::engine::metadata::from_path(&root.join("1.jpg")).unwrap();
            m.latitude.map(|l| (l * 1000.0).round() / 1000.0)
        };
        let (one, two) = (Some((47.618551, -122.378055)), Some((51.5, -0.1)));
        let kept = d.path().join("kept");
        lib.pretend_looked_at(id);
        let (done, beside, _) =
            tell_places(&lib, vec![(t("1.jpg"), one), (t("2.mp4"), one)], &kept).unwrap();
        // (the picture is the same: who's in it needn't be looked for again)
        assert_eq!(lib.looked_at(id), 3);
        assert_eq!((done.len(), beside, says()), (2, 1, Some(47.619)));
        assert_eq!(fs::read(root.join("2.mp4")).unwrap(), b"a video");
        assert!(lib.place_in_file(id).unwrap() && lib.told_place(id).unwrap() == one);
        let (again, ..) = tell_places(&lib, vec![(t("1.jpg"), two)], &kept).unwrap();
        assert_eq!(says(), Some(51.5));
        undo(&lib, Change::Places(again, kept.clone()), d.path());
        assert_eq!((says(), lib.told_place(id).unwrap()), (Some(47.619), one));
        undo(&lib, Change::Places(done, kept.clone()), d.path());
        assert_eq!((says(), lib.told_place(id).unwrap()), (None, None));
        let now = fs::read(root.join("1.jpg")).unwrap();
        let shown = |b: &[u8]| image::load_from_memory(b).unwrap().into_rgb8();
        assert_eq!(shown(&now), shown(&plain));
        // (as it was before anything: kept)
        let copies = || {
            let mut v: Vec<_> = fs::read_dir(&kept).unwrap().flatten().collect();
            v.sort_by_key(|e| e.path());
            v
        };
        assert!(
            copies()
                .iter()
                .any(|c| fs::read(c.path()).unwrap() == plain)
        );

        // a place the photo came with, and it's wrong: another instead, and its own again
        let own = crate::engine::place_in::with_place(&plain, two).unwrap();
        fs::write(root.join("3.jpg"), &own).unwrap();
        scan::add(&lib, "a", &root.join("3.jpg"), "3.jpg").unwrap();
        let id = lib.id_of("a", "3.jpg").unwrap().unwrap();
        let says = || {
            let m = crate::engine::metadata::from_path(&root.join("3.jpg")).unwrap();
            (m.latitude.unwrap() * 1000.0).round() / 1000.0
        };
        let (done, ..) = tell_places(&lib, vec![(t("3.jpg"), one)], &kept).unwrap();
        assert_eq!((says(), lib.told_place(id).unwrap()), (47.619, one));
        undo(&lib, Change::Places(done, kept.clone()), d.path());
        assert_eq!((says(), lib.told_place(id).unwrap()), (51.5, None));

        // stopped after it was noted and before it was written: its own can still be put back
        lib.tell_places(&[(id, one)]).unwrap();
        lib.set_place_in_file(id, true).unwrap();
        assert_eq!(says(), 51.5);
        tell_places(&lib, vec![(t("3.jpg"), None)], &kept).unwrap();
        assert_eq!((says(), lib.told_place(id).unwrap()), (51.5, None));

        // an edited copy that has the place in it already isn't told it again
        let (told, ..) = tell_places(&lib, vec![(t("1.jpg"), one)], &kept).unwrap();
        assert_eq!(told.len(), 1);
        let bytes = fs::read(root.join("1.jpg")).unwrap();
        let (Change::Made(copy), None) = save_copy(&lib, t("1.jpg"), &bytes, "jpg") else {
            panic!("no copy");
        };
        let copy = lib.id_of("a", &copy.path).unwrap().unwrap();
        assert_eq!(lib.told_place(copy).unwrap(), None);

        // no copy can be kept: the photo isn't touched, and only Photos knows
        let before = fs::read(root.join("3.jpg")).unwrap();
        let (done, beside, left) =
            tell_places(&lib, vec![(t("3.jpg"), one)], &root.join("3.jpg")).unwrap();
        assert_eq!((done.len(), beside), (1, 1));
        assert_eq!(fs::read(root.join("3.jpg")).unwrap(), before);
        // (which is said, and it can be tried again: then it's in the photo)
        assert!(left.these == [(t("3.jpg"), one)] && left.why.is_some());
        let (done, beside, left) = tell_places(&lib, vec![(t("3.jpg"), one)], &kept).unwrap();
        assert_eq!((done.len(), beside, left.these.len()), (1, 0, 0));
        assert_ne!(fs::read(root.join("3.jpg")).unwrap(), before);
        // one that can't be put back isn't said to be
        let c = Change::Places(vec![(t("3.jpg"), None)], root.join("3.jpg"));
        let (back, left) = undo(&lib, c, d.path());
        assert!(back == 0 && matches!(left, Some((Change::Places(v, _), _)) if v.len() == 1));

        // the copies go after a month, and nothing else does
        let old = std::time::SystemTime::now() - KEPT - std::time::Duration::from_secs(9);
        fs::write(kept.join("else.jpg"), "x").unwrap();
        for e in copies().iter().skip(1) {
            let f = fs::File::options().write(true).open(e.path()).unwrap();
            f.set_modified(old).unwrap();
        }
        clear_kept(&kept);
        assert_eq!(copies().len(), 2);
    }

    #[test]
    fn a_newer_one_is_never_lost_to_an_edit_of_the_old() {
        let d = tempfile::tempdir().unwrap();
        let (root, kept) = (d.path().join("root"), d.path().join("kept"));
        fs::create_dir_all(&root).unwrap();
        let lib = Library::in_memory().unwrap();
        let f = root.join("1.jpg");
        fs::write(&f, "first").unwrap();
        scan::add(&lib, "a", &f, "1.jpg").unwrap();
        let t = || Target {
            account: "a".into(),
            root: root.clone(),
            path: "1.jpg".into(),
        };
        let read = content(&f);
        // (the sync client brings another PC's, while this edit is made)
        fs::write(&f, "theirs").unwrap();
        let (c, why) = save_over_read(&lib, t(), b"edit of first", &kept, read);
        assert!(c.is_empty() && why.is_some());
        assert_eq!(fs::read(&f).unwrap(), b"theirs");
        let id = lib.id_of("a", "1.jpg").unwrap().unwrap();
        assert!(lib.original(id).unwrap().is_none());
        let (c, why) = save_over_read(&lib, t(), b"edit", &kept, content(&f));
        assert!(!c.is_empty() && why.is_none());
    }

    #[test]
    fn whats_known_about_a_photo_is_true_again_once_its_back() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash, kept) = (
            d.path().join("root"),
            d.path().join("trash"),
            d.path().join("kept"),
        );
        fs::create_dir_all(&root).unwrap();
        let lib = Library::in_memory().unwrap();
        let f = root.join("1.jpg");
        fs::write(&f, "first").unwrap();
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(5000);
        files::set_date(&f, long_ago).unwrap();
        scan::add(&lib, "a", &f, "1.jpg").unwrap();
        let t = || Target {
            account: "a".into(),
            root: root.clone(),
            path: "1.jpg".into(),
        };
        let id = lib.id_of("a", "1.jpg").unwrap().unwrap();
        lib.pretend_looked_at(id);
        assert!((lib.looked_at(id) == 3));
        let (one, _) = save_over(&lib, t(), b"second", &kept);
        assert!(!(lib.looked_at(id) == 3), "another picture");
        let (two, _) = save_over(&lib, t(), b"third", &kept);
        undo(&lib, two, &trash);
        assert!(!(lib.looked_at(id) == 3), "still another one");
        undo(&lib, one, &trash);
        assert!((lib.looked_at(id) == 3));
        let _ = save_over(&lib, t(), b"second", &kept);
        assert!(!(lib.looked_at(id) == 3));
        to_original(&lib, t(), &kept);
        assert!(fs::read(&f).unwrap() == b"first" && (lib.looked_at(id) == 3));
    }

    #[test]
    fn edited_photos_are_saved_and_the_original_never_lost() {
        let d = tempfile::tempdir().unwrap();
        let (root, trash, kept) = (
            d.path().join("root"),
            d.path().join("Trash"),
            d.path().join("kept"),
        );
        fs::create_dir_all(root.join("Trips")).unwrap();
        let lib = Library::in_memory().unwrap();
        let f = root.join("Trips/1.jpg");
        fs::write(&f, "first").unwrap();
        scan::add(&lib, "a", &f, "Trips/1.jpg").unwrap();
        let t = || Target {
            account: "a".into(),
            root: root.clone(),
            path: "Trips/1.jpg".into(),
        };
        let has = |s: &str| fs::read_to_string(&f).unwrap() == s;
        let id = lib.id_of("a", "Trips/1.jpg").unwrap().unwrap();

        let here = Some((47.6, -122.4));
        lib.tell_places(&[(id, here)]).unwrap();
        let (c, p) = save_copy(&lib, t(), b"copy", "jpg");
        assert!(p.is_none() && has("first"));
        let copy = lib.id_of("a", "Trips/1 (edited).jpg").unwrap().unwrap();
        assert_eq!(lib.told_place(copy).unwrap(), here);
        assert!(root.join("Trips/1 (edited).jpg").exists());
        let (_, p) = save_copy(&lib, t(), b"copy 2", "jpg");
        assert!(p.is_none() && root.join("Trips/1 (edited) (2).jpg").exists());
        assert_eq!(lib.timeline().unwrap().len(), 3);
        assert_eq!(undo(&lib, c, &trash).0, 1);
        assert!(!root.join("Trips/1 (edited).jpg").exists() && has("first"));

        let (one, _) = save_over(&lib, t(), b"second", &kept);
        assert!(has("second"));
        let (two, _) = save_over(&lib, t(), b"third", &kept);
        assert!(has("third"));
        assert_eq!(lib.told_place(id).unwrap(), here, "kept through edits");
        assert_eq!(
            lib.id_of("a", "Trips/1.jpg").unwrap(),
            Some(id),
            "the same photo"
        );
        // changed elsewhere since: never written over
        let (c, _) = save_over(&lib, t(), b"fourth", &kept);
        fs::write(&f, "newer").unwrap();
        let (left, why) = undo(&lib, c, &trash).1.unwrap();
        assert!(has("newer") && left.is_empty() && why.contains("changed again"));
        fs::write(&f, "third").unwrap();
        let (back, _) = to_original(&lib, t(), &kept);
        assert!(has("first") && lib.original(id).unwrap().is_none());
        undo(&lib, back, &trash);
        assert!(has("third") && lib.original(id).unwrap().is_some());
        undo(&lib, two, &trash);
        assert!(has("second") && lib.original(id).unwrap().is_some());
        undo(&lib, one, &trash);
        assert!(has("first") && lib.original(id).unwrap().is_none());
        assert_eq!(
            fs::read_dir(root.join("Trips")).unwrap().count(),
            2,
            "no half-written files left"
        );
        assert!(
            save_over(
                &lib,
                Target {
                    path: "no.jpg".into(),
                    ..t()
                },
                b"x",
                &kept
            )
            .0
            .is_empty()
        );
    }
}
