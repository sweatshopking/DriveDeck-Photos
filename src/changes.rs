// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting, moving and renaming photos: the files first (storage::files), then the library, and
//! what's needed to take each change back. The disk is always right: if the library couldn't be
//! told, the next scan sees it.

use drivedeck_core::tr;
use std::path::PathBuf;

use sha2::{Digest, Sha256};

use crate::library::{Library, scan};
use crate::storage::files::{self, Trashed};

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
    /// Each as it is now, and its path before.
    Moved(Vec<(Target, String)>),
    /// An edited copy was made.
    Made(Target),
    /// A photo's content was changed: the file with what it was, and the file with the original of
    /// that, if it wasn't the original itself. And what was written, to know it again.
    Edited(Target, PathBuf, Option<String>, [u8; 32]),
    /// Photos became favourites, or no longer are.
    Hearts(Vec<i64>, bool),
    /// Photos got stars or tags, or lost them: what was before.
    Marked(crate::library::marks::Before),
    /// Photos were put in an album, or taken out of it.
    Album(i64, Vec<i64>, bool),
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
            Change::Moved(v) => v.len(),
            Change::Hearts(v, _) | Change::Private(v, _) | Change::Album(_, v, _) => v.len(),
            Change::Places(v, _) => v.len(),
            Change::Marked(b) => b.stars.len() + b.tags.len(),
            Change::Made(_)
            | Change::Edited(..)
            | Change::AlbumGone(_)
            | Change::AlbumInside(..)
            | Change::People(_)
            | Change::Apart(_) => 1,
        }
    }

    /// As people count them: a Live Photo and its video are one.
    pub fn things(&self) -> usize {
        let paths: Vec<&Target> = match self {
            Change::Deleted(v) => v.iter().map(|x| &x.0).collect(),
            Change::Moved(v) => v.iter().map(|x| &x.0).collect(),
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
        let theirs = paths
            .iter()
            .filter(|t| video(t) && photos.contains(&name(t)));
        paths.len() - theirs.count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The change, and the first reason any of it couldn't be done.
pub type Outcome = (Change, Option<String>);

fn first(problem: &mut Option<String>, e: std::io::Error) {
    problem.get_or_insert_with(|| match e.kind() {
        std::io::ErrorKind::NotFound => tr!("The file isn't there any more."),
        std::io::ErrorKind::PermissionDenied => tr!("This PC doesn't allow changing it."),
        std::io::ErrorKind::StorageFull => tr!("The drive is full."),
        _ => e.to_string(),
    });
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
            .try_for_each(|(t, _)| l.forget(&t.account, &t.path))
    });
    (Change::Deleted(done), problem)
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

pub fn move_to(lib: &Library, targets: Vec<Target>, dir: &str) -> Outcome {
    moved(lib, targets, |t| files::move_to(&t.root, &t.path, dir))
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
    moved(lib, vec![target], |t| {
        files::rename(&t.root, &t.path, &name)
    })
}

fn nothing(why: impl ToString) -> Outcome {
    (Change::Moved(Vec::new()), Some(why.to_string()))
}

/// An edited photo as a new file beside the original.
pub fn save_copy(lib: &Library, mut target: Target, bytes: &[u8], ext: &str) -> Outcome {
    match files::write_beside(&target.root, &target.path, bytes, ext) {
        Ok(path) => {
            let _ = scan::add(lib, &target.account, &target.root.join(&path), &path);
            // (the place you told goes along)
            let id = |p: &str| lib.id_of(&target.account, p).ok().flatten();
            if let (Some(from), Some(to)) = (id(&target.path), id(&path))
                && let Ok(Some(at)) = lib.told_place(from)
            {
                let _ = lib.tell_places(&[(to, Some(at))]);
            }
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

/// A photo changed since by something else (another app, another PC) is never written over: that
/// newer version would be lost.
fn same(t: &Target, wrote: &[u8; 32]) -> std::io::Result<()> {
    let now: [u8; 32] = Sha256::digest(std::fs::read(t.root.join(&t.path))?).into();
    if now == *wrote {
        return Ok(());
    }
    Err(std::io::Error::other(tr!(
        "The photo was changed again since then, so it was left as it is."
    )))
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
    let done = (|| {
        std::fs::create_dir_all(kept)?;
        let now = std::fs::read(&file)?;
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
        files::write_over(&file, bytes)?;
        let _ = scan::add(lib, &target.account, &file, &target.path);
        Ok(was)
    })();
    match done {
        Ok(was) => (
            Change::Edited(target, was, original, Sha256::digest(bytes).into()),
            None,
        ),
        Err(e) => {
            if first_time {
                let _ = lib.set_original(id, None);
            }
            let mut problem = None;
            first(&mut problem, e);
            (Change::Moved(Vec::new()), problem)
        }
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

/// Writes a place into the photo: a copy of it is kept and checked first, and what's on the drive
/// afterwards is read again. If that isn't what it should be, the photo is put back.
fn write_place(
    file: &std::path::Path,
    at: Option<(f64, f64)>,
    kept: &std::path::Path,
) -> std::io::Result<()> {
    use std::io::{Error, Write};
    let was = std::fs::read(file)?;
    let new = crate::engine::place_in::with_place(&was, at).map_err(Error::other)?;
    if new == was {
        return Ok(());
    }
    std::fs::create_dir_all(kept)?;
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let name: String = name
        .chars()
        .skip(name.chars().count().saturating_sub(60))
        .collect();
    let now = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut n = 1;
    let copy = loop {
        let copy = kept.join(format!("before-{now}-{n}-{name}"));
        match std::fs::File::create_new(&copy) {
            Ok(mut f) => {
                f.write_all(&was)?;
                f.sync_all()?;
                break copy;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e),
        }
    };
    // (the copy is right, and the photo is still the one it's of)
    if std::fs::read(&copy)? != was || std::fs::read(file)? != was {
        return Err(Error::other(tr!("The file changed meanwhile. Try again.")));
    }
    files::write_over(file, &new)?;
    if std::fs::read(file)? != new {
        files::write_over(file, &was)?;
        return Err(Error::other(tr!("The original couldn't be kept.")));
    }
    Ok(())
}

/// Notes where photos were taken (None: what the photo said itself, if it did): in the photo itself
/// where that's possible, else beside it. The changed ones, with what was noted before, and for how
/// many it's only kept beside. `kept`: where photos stay as they were for a month.
#[allow(clippy::type_complexity)]
pub fn tell_places(
    lib: &Library,
    of: Vec<(Target, Option<(f64, f64)>)>,
    kept: &std::path::Path,
) -> rusqlite::Result<(Vec<(Target, Option<(f64, f64)>)>, usize)> {
    clear_kept(kept);
    let (mut changed, mut beside) = (Vec::new(), 0);
    // (a few at a time, each finished before the next: if the computer stops halfway, what Photos
    // knows and what the files say still belong together)
    let mut of = of.into_iter();
    loop {
        let some: Vec<_> = of.by_ref().take(16).collect();
        if some.is_empty() {
            break;
        }
        match tell_some(lib, some, kept, &mut changed) {
            Ok(n) => beside += n,
            // (what's done is done, and can be undone)
            Err(e) if changed.is_empty() => return Err(e),
            Err(_) => break,
        }
    }
    Ok((changed, beside))
}

fn tell_some(
    lib: &Library,
    of: Vec<(Target, Option<(f64, f64)>)>,
    kept: &std::path::Path,
    changed: &mut Vec<(Target, Option<(f64, f64)>)>,
) -> rusqlite::Result<usize> {
    struct Told {
        t: Target,
        id: i64,
        at: Option<(f64, f64)>,
        before: Option<(f64, f64)>,
        own: Option<(f64, f64)>,
        was_in: bool,
        write: bool,
    }
    let mut all = Vec::new();
    for (t, at) in of {
        let Some(id) = lib.id_of(&t.account, &t.path)? else {
            continue;
        };
        let was_in = lib.place_in_file(id)?;
        let own = lib.own_place(id)?;
        let before = lib.told_place(id)?;
        // (taken away: only from a photo it was put in)
        let write = crate::engine::place_in::can(&t.root.join(&t.path)) && (at.is_some() || was_in);
        if at.is_some() {
            if lib.tell_places(&[(id, at)])?.is_empty() {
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
        });
    }
    let written = together(&all, 8, |o| {
        let file = o.t.root.join(&o.t.path);
        o.write && write_place(&file, o.at.or(o.own), kept).is_ok()
    });
    let mut beside = 0;
    for (o, written) in all.into_iter().zip(written) {
        let Told { t, id, at, .. } = o;
        if !written && o.was_in {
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
            let _ = scan::add(lib, &t.account, &t.root.join(&t.path), &t.path);
        } else if at.is_some() {
            lib.set_place_in_file(id, false)?;
            beside += 1;
        }
        changed.push((t, o.before));
    }
    Ok(beside)
}

/// Takes a change back. Says how many came back, and what's left when some couldn't.
pub fn undo(
    lib: &Library,
    change: Change,
    trash: &std::path::Path,
) -> (usize, Option<(Change, String)>) {
    let (total, mut problem) = (change.len(), None);
    let left = match change {
        Change::Deleted(v) => {
            let mut left = Vec::new();
            for (t, trashed) in v {
                match files::restore(&trashed) {
                    Ok(at) => {
                        if let Ok(rel) = at.strip_prefix(&t.root) {
                            let _ = scan::add(lib, &t.account, &at, &rel.to_string_lossy());
                        }
                    }
                    Err(e) => {
                        first(&mut problem, e);
                        left.push((t, trashed));
                    }
                }
            }
            Change::Deleted(left)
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
                        left.push((t, before));
                    }
                }
            }
            Change::Moved(left)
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
            Ok(_) => Change::Moved(Vec::new()),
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
                let _ = lib.forget(&t.account, &t.path);
                Change::Moved(Vec::new())
            }
            Err(e) => {
                first(&mut problem, e);
                Change::Made(t)
            }
        },
        Change::Edited(t, was, original, wrote) => {
            match same(&t, &wrote).and_then(|()| put_content(lib, &t, &was)) {
                Ok(id) => {
                    let _ = lib.set_original(id, original.as_deref());
                    Change::Moved(Vec::new())
                }
                Err(e) => {
                    first(&mut problem, e);
                    Change::Edited(t, was, original, wrote)
                }
            }
        }
    };
    let back = total - left.len();
    (back, problem.map(|p| (left, p)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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

        // a trash emptied in between: said, and what's left can be tried again
        let (c, _) = delete(&lib, vec![t("3.jpg")], &trash);
        fs::remove_file(trash.join("files/3.jpg")).unwrap();
        let (back, left) = undo(&lib, c, &trash);
        assert!(back == 0 && left.is_some_and(|l| l.0.len() == 1));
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
        assert_eq!(fs::read_dir(trash.join("files")).unwrap().count(), 79);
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
        let (one, two) = (Some((-16.918551, 145.778055)), Some((51.5, -0.1)));
        let kept = d.path().join("kept");
        let (done, beside) =
            tell_places(&lib, vec![(t("1.jpg"), one), (t("2.mp4"), one)], &kept).unwrap();
        assert_eq!((done.len(), beside, says()), (2, 1, Some(-16.919)));
        assert_eq!(fs::read(root.join("2.mp4")).unwrap(), b"a video");
        assert!(lib.place_in_file(id).unwrap() && lib.told_place(id).unwrap() == one);
        let (again, _) = tell_places(&lib, vec![(t("1.jpg"), two)], &kept).unwrap();
        assert_eq!(says(), Some(51.5));
        undo(&lib, Change::Places(again, kept.clone()), d.path());
        assert_eq!((says(), lib.told_place(id).unwrap()), (Some(-16.919), one));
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
        let (done, _) = tell_places(&lib, vec![(t("3.jpg"), one)], &kept).unwrap();
        assert_eq!((says(), lib.told_place(id).unwrap()), (-16.919, one));
        undo(&lib, Change::Places(done, kept.clone()), d.path());
        assert_eq!((says(), lib.told_place(id).unwrap()), (51.5, None));

        // stopped after it was noted and before it was written: its own can still be put back
        lib.tell_places(&[(id, one)]).unwrap();
        lib.set_place_in_file(id, true).unwrap();
        assert_eq!(says(), 51.5);
        tell_places(&lib, vec![(t("3.jpg"), None)], &kept).unwrap();
        assert_eq!((says(), lib.told_place(id).unwrap()), (51.5, None));

        // an edited copy that has the place in it already isn't told it again
        let (told, _) = tell_places(&lib, vec![(t("1.jpg"), one)], &kept).unwrap();
        assert_eq!(told.len(), 1);
        let bytes = fs::read(root.join("1.jpg")).unwrap();
        let (Change::Made(copy), None) = save_copy(&lib, t("1.jpg"), &bytes, "jpg") else {
            panic!("no copy");
        };
        let copy = lib.id_of("a", &copy.path).unwrap().unwrap();
        assert_eq!(lib.told_place(copy).unwrap(), None);

        // no copy can be kept: the photo isn't touched, and only Photos knows
        let before = fs::read(root.join("3.jpg")).unwrap();
        let (done, beside) =
            tell_places(&lib, vec![(t("3.jpg"), one)], &root.join("3.jpg")).unwrap();
        assert_eq!((done.len(), beside), (1, 1));
        assert_eq!(fs::read(root.join("3.jpg")).unwrap(), before);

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

        let here = Some((-16.9, 145.8));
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
        fs::write(&f, "newer").unwrap();
        let (left, why) = undo(&lib, two, &trash).1.unwrap();
        assert!(has("newer") && left.len() == 1 && why.contains("changed again"));
        fs::write(&f, "third").unwrap();
        let two = left;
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
