// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Brings the library up to date with one service: new and changed files are read, files that
//! went are forgotten, unchanged ones are skipped (so a second scan takes seconds).

use drivedeck_core::tr;
use std::collections::{HashMap, HashSet};

use super::Library;
use crate::engine::metadata::{self, Metadata};
use crate::engine::movie;
use crate::storage::{Entry, Storage};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub seen: usize,
    pub read: usize,
    pub forgotten: usize,
}

/// `saved` is told each time more of it can be shown.
pub fn scan(lib: &Library, store: &dyn Storage, saved: &mut dyn FnMut()) -> Result<Counts, String> {
    let mut entries: Vec<Entry> = Vec::new();
    let unread = store
        .list(&mut |e| entries.push(e))
        .map_err(|e| e.to_string())?;
    let account = store.id();
    let mut counts = Counts {
        seen: entries.len(),
        ..Counts::default()
    };
    // (what couldn't be looked at isn't gone)
    let kept = [store.skipped(), &unread].concat();
    let maybe = keep_private(lib, account, &entries, &kept).map_err(|e| e.to_string())?;
    let mut seen = HashSet::with_capacity(entries.len());
    let mut undated: Vec<(&Entry, u32)> = Vec::new();
    // (saved every few hundred files, so the timeline fills in while a first scan runs)
    for chunk in entries.chunks(500) {
        // (read first and written after, all at once: the library is never held while files are read)
        let mut found = Vec::new();
        for e in chunk {
            seen.insert(e.path.clone());
            let known = lib.known(account, &e.path).map_err(|e| e.to_string())?;
            if known.is_some_and(|(size, modified, version)| {
                size == e.size && modified == e.modified && version >= metadata::VERSION
            }) {
                continue;
            }
            let read = match &e.local {
                Some(p) => read(p, e.video),
                None => Ok(Metadata::default()),
            };
            let unread_yet = read.is_err();
            match read {
                Ok(m) => found.push((e, m, metadata::VERSION, known)),
                // (couldn't be read just now: what was known stays, and the next scan tries again)
                Err(_) if known.is_some() => {}
                Err(_) => found.push((e, Metadata::default(), 0, None)),
            }
            if unread_yet {
                undated.push((e, known.map_or(0, |k| k.2)));
            }
        }
        if found.is_empty() {
            continue;
        }
        lib.batch(|lib| {
            // (another computer may have said so since the scan began)
            let told = lib.told_private(account)?;
            for (e, m, version, known) in &found {
                // (Photos itself changed it while it was being read: it's newer than what was read)
                if lib.known(account, &e.path)? != *known {
                    continue;
                }
                let new = known.is_none();
                if !new {
                    lib.said_elsewhere(account, &e.path, m)?;
                }
                lib.put(
                    account,
                    &e.path,
                    e.video,
                    e.size,
                    e.modified,
                    e.remote_id.as_deref(),
                    m,
                    *version,
                )?;
                if maybe.contains(&e.path)
                    || (new
                        && told
                            .get(&super::choices::veiled(&e.path))
                            .is_some_and(|v| super::choices::is_it(v, e.size as i64, e.modified)))
                {
                    lib.hide_now(account, &e.path)?;
                }
                counts.read += 1;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        saved();
    }
    counts.forgotten = lib
        .batch(|lib| lib.forget_except(account, &seen, &kept))
        .map_err(|e| e.to_string())?;
    lib.follow(account).map_err(|e| e.to_string())?;
    date_those_online(lib, account, &undated, saved)?;
    Ok(counts)
}

/// What's only online can't be read, but its day may be known all the same: asked for once everything is shown, as it
/// takes a moment for each. The library remembers how often it was asked, as the version of what was read: less than any
/// real one, so it's read properly once it's here.
#[cfg(windows)]
fn date_those_online(
    lib: &Library,
    account: &str,
    those: &[(&Entry, u32)],
    saved: &mut dyn FnMut(),
) -> Result<(), String> {
    const OFTEN: u32 = 3;
    const DATED: u32 = 4;
    const { assert!(DATED < metadata::VERSION) };
    let ask: Vec<_> = (those.iter())
        .filter(|(e, asked)| *asked < OFTEN && !e.video)
        .filter_map(|(e, asked)| Some((*e, *asked, e.local.as_deref()?)))
        .filter(|(.., file)| crate::storage::files::is_online_only(file))
        .collect();
    for some in ask.chunks(100) {
        let found: Vec<_> = some
            .iter()
            .map(|(e, asked, file)| {
                let taken_local = crate::engine::only_online::taken(file);
                let version = if taken_local.is_some() {
                    DATED
                } else {
                    asked + 1
                };
                let about = Metadata {
                    taken_local,
                    ..Metadata::default()
                };
                (*e, about, version)
            })
            .collect();
        lib.batch(|lib| {
            found.iter().try_for_each(|(e, m, version)| {
                let (id, version) = (e.remote_id.as_deref(), *version);
                lib.put(
                    account, &e.path, e.video, e.size, e.modified, id, m, version,
                )
                .map(|_| ())
            })
        })
        .map_err(|e| e.to_string())?;
        saved();
    }
    Ok(())
}

#[cfg(not(windows))]
fn date_those_online(
    _: &Library,
    _: &str,
    _: &[(&Entry, u32)],
    _: &mut dyn FnMut(),
) -> Result<(), String> {
    Ok(())
}

/// Private photos that another app moved or renamed are private in their new place before anything
/// of it is shown. Gives the new files that may be one of them, where it's not certain which: those
/// are to be private too.
fn keep_private(
    lib: &Library,
    account: &str,
    entries: &[Entry],
    kept: &[String],
) -> rusqlite::Result<HashSet<String>> {
    let mut maybe = HashSet::new();
    let mut lost = lib.private_files(account)?;
    if lost.is_empty() {
        return Ok(maybe);
    }
    let there: HashMap<&str, (u64, i64)> = entries
        .iter()
        .map(|e| (e.path.as_str(), (e.size, e.modified)))
        .collect();
    // (another file may have its name now: two that changed names, or one saved over it)
    lost.retain(|l| there.get(l.path.as_str()) != Some(&l.like));
    let mut alike: HashMap<(u64, i64), Vec<&Entry>> =
        lost.iter().map(|l| (l.like, Vec::new())).collect();
    for e in entries {
        if let Some(v) = alike.get_mut(&(e.size, e.modified)) {
            v.push(e);
        }
    }
    for l in &lost {
        let mut new = Vec::new();
        for e in &alike[&l.like] {
            match lib.known(account, &e.path)? {
                None => new.push(&e.path),
                Some((size, modified, _)) if (size, modified) == l.like => {}
                // (it took the place of a photo that's known: hidden now, as reading it may fail)
                Some(_) => lib.batch(|lib| lib.hide_now(account, &e.path))?,
            }
        }
        // (what's just like it is private too, and it stays what it is, when it may still be there:
        // in a folder that's left out or that can't be read just now, or only online. Or when it was
        // deleted: the recycle bin has it)
        let stays = there.contains_key(l.path.as_str())
            || l.deleted
            || crate::storage::sources::is_out(kept, &l.path)
            || lib.far(account, &l.path)?.is_some();
        let one = lost.iter().filter(|o| o.like == l.like).count() == 1;
        match new[..] {
            [to] if one && !stays => lib.batch(|lib| lib.moved(account, &l.path, to))?,
            _ => maybe.extend(new.into_iter().cloned()),
        }
    }
    Ok(maybe)
}

/// What a file says of itself. (One so damaged that it trips the reader up doesn't end the scan.)
pub fn read(file: &std::path::Path, video: bool) -> std::io::Result<Metadata> {
    // (it would be fetched for that: it's read once it's here)
    crate::storage::files::only_if_here(file)?;
    let how = if video {
        movie::from_path
    } else {
        metadata::from_path
    };
    std::panic::catch_unwind(|| how(file))
        .unwrap_or_else(|_| Err(std::io::Error::other(tr!("it can't be read"))))
}

/// Reads one file into the library (it came back from the trash).
pub fn add(lib: &Library, account: &str, file: &std::path::Path, path: &str) -> Result<(), String> {
    put(lib, account, path, &facts(file)?)
}

/// Reads one again that another app changed since: what it says in its notes counts. (Unless it can't
/// be read, or isn't all there just now: what's known stays then.)
pub fn again(
    lib: &Library,
    account: &str,
    file: &std::path::Path,
    path: &str,
) -> Result<(), String> {
    let f = facts(file)?;
    if f.version == 0 || f.about.width.is_none() {
        return Err(tr!("it can't be read"));
    }
    lib.said_elsewhere(account, path, &f.about)
        .map_err(|e| e.to_string())?;
    put(lib, account, path, &f)
}

/// What the library keeps of a file.
pub struct Facts {
    video: bool,
    size: u64,
    modified: i64,
    about: Metadata,
    version: u32,
}

impl Facts {
    /// The file's size and time.
    pub fn like(&self) -> (i64, i64) {
        (self.size as i64, self.modified)
    }
}

/// A file's size and time, as the library has them.
pub fn like(meta: &std::fs::Metadata) -> (u64, i64) {
    let since = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).ok();
    let modified = meta.modified().ok().and_then(since);
    (meta.len(), modified.map_or(0, |d| d.as_secs() as i64))
}

/// Reads them, which is the slow part of adding one: it can be done for several at a time.
pub fn facts(file: &std::path::Path) -> Result<Facts, String> {
    let meta = std::fs::metadata(file).map_err(|e| e.to_string())?;
    let (size, modified) = like(&meta);
    let video = crate::engine::file_types::is_supported_video(file);
    let (about, version) =
        read(file, video).map_or((Metadata::default(), 0), |m| (m, metadata::VERSION));
    Ok(Facts {
        video,
        size,
        modified,
        about,
        version,
    })
}

pub fn put(lib: &Library, account: &str, path: &str, f: &Facts) -> Result<(), String> {
    lib.put(
        account, path, f.video, f.size, f.modified, None, &f.about, f.version,
    )
    .and_then(|()| lib.back_or_new(account))
    .and_then(|()| lib.places_again(account))
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Caps, Result};
    use std::sync::Mutex;

    /// Its files, and what of it can't be read.
    struct Fake(Mutex<Vec<Entry>>, Mutex<Vec<String>>);
    impl Storage for Fake {
        fn id(&self) -> &str {
            "fake"
        }
        fn name(&self) -> &str {
            "Fake"
        }
        fn caps(&self) -> Caps {
            Caps {
                list: true,
                ..Caps::default()
            }
        }
        fn list(&self, visit: &mut dyn FnMut(Entry)) -> Result<Vec<String>> {
            self.0.lock().unwrap().iter().cloned().for_each(visit);
            Ok(self.1.lock().unwrap().clone())
        }
    }
    fn entry(path: &str, size: u64, local: Option<std::path::PathBuf>) -> Entry {
        Entry {
            path: path.into(),
            size,
            modified: 100,
            local,
            remote_id: None,
            video: false,
        }
    }

    #[test]
    fn a_private_photo_stays_private_wherever_it_goes() {
        let lib = Library::in_memory().unwrap();
        let fake = Fake(
            Mutex::new(vec![entry("a.jpg", 1, None), entry("b.jpg", 2, None)]),
            Mutex::default(),
        );
        scan(&lib, &fake, &mut || {}).unwrap();
        let id = |p: &str| lib.id_of("fake", p).unwrap().unwrap();
        lib.set_private(&[id("a.jpg")], true).unwrap();
        lib.set_hearts(&[id("a.jpg")], true).unwrap();
        let seen = |lib: &Library| -> Vec<String> {
            let private = lib.private().unwrap();
            let all = lib.timeline().unwrap().into_iter();
            all.filter(|i| !private.contains(&i.id))
                .map(|i| i.path)
                .collect()
        };
        // renamed by another app: at no moment is it to be seen, and it's still a favourite
        *fake.0.lock().unwrap() = vec![
            entry("c/a2.jpg", 1, None),
            entry("b.jpg", 2, None),
            entry("new.jpg", 3, None),
        ];
        scan(&lib, &fake, &mut || {
            assert!(!seen(&lib).iter().any(|p| p.contains('a')));
        })
        .unwrap();
        assert_eq!(seen(&lib).len(), 2);
        assert!(lib.hearts().unwrap().contains(&id("c/a2.jpg")));
        // two that may be it: both
        *fake.0.lock().unwrap() = vec![
            entry("x.jpg", 1, None),
            entry("y.jpg", 1, None),
            entry("b.jpg", 2, None),
        ];
        scan(&lib, &fake, &mut || {}).unwrap();
        assert_eq!(seen(&lib), ["b.jpg"]);
    }

    /// A library with a.jpg (1 long, private and a favourite) and b.jpg (2 long).
    fn one_private() -> (Library, Fake) {
        let lib = Library::in_memory().unwrap();
        let fake = Fake(
            Mutex::new(vec![entry("a.jpg", 1, None), entry("b.jpg", 2, None)]),
            Mutex::default(),
        );
        scan(&lib, &fake, &mut || {}).unwrap();
        let a = lib.id_of("fake", "a.jpg").unwrap().unwrap();
        lib.set_private(&[a], true).unwrap();
        lib.set_hearts(&[a], true).unwrap();
        (lib, fake)
    }

    /// What's to be seen after a scan that finds these, and at each moment of it.
    fn seen_with(lib: &Library, fake: &Fake, files: &[(&str, u64)]) -> Vec<(String, u64)> {
        *fake.0.lock().unwrap() = files.iter().map(|f| entry(f.0, f.1, None)).collect();
        let seen = |lib: &Library| -> Vec<(String, u64)> {
            let private = lib.private().unwrap();
            let all = lib.timeline().unwrap().into_iter();
            let mut all: Vec<_> = all
                .filter(|i| !private.contains(&i.id))
                .map(|i| (lib.known("fake", &i.path).unwrap().unwrap().0, i.path))
                .map(|(size, path)| (path, size))
                .collect();
            all.sort();
            all
        };
        scan(lib, fake, &mut || {
            assert!(seen(lib).iter().all(|f| f.1 != 1), "{:?}", seen(lib));
        })
        .unwrap();
        seen(lib)
    }

    #[test]
    fn a_private_photo_whose_name_another_one_has_now_stays_private() {
        // the two changed names
        let (lib, fake) = one_private();
        let swapped = [("a.jpg", 2), ("b.jpg", 1)];
        assert!(seen_with(&lib, &fake, &swapped).iter().all(|f| f.1 != 1));
        assert!(seen_with(&lib, &fake, &swapped).iter().all(|f| f.1 != 1));
        // one moved on, and a new one came in its place
        let (lib, fake) = one_private();
        let moved = [("a.jpg", 3), ("b.jpg", 2), ("x/a.jpg", 1)];
        assert_eq!(seen_with(&lib, &fake, &moved), [("b.jpg".into(), 2)]);
        // it was saved over another one
        let (lib, fake) = one_private();
        assert_eq!(seen_with(&lib, &fake, &[("b.jpg", 1)]), []);
        assert_eq!(seen_with(&lib, &fake, &[("b.jpg", 1)]), []);
    }

    #[test]
    fn one_just_like_a_deleted_private_photo_is_private_and_the_bin_keeps_it_hidden() {
        let (lib, fake) = one_private();
        lib.deleted("fake", "a.jpg").unwrap();
        let back = [("b.jpg", 2), ("x/a.jpg", 1)];
        assert_eq!(seen_with(&lib, &fake, &back), [("b.jpg".into(), 2)]);
        let there = ("fake".to_string(), "a.jpg".to_string());
        assert!(lib.private_in_bin().unwrap().contains(&there));
        // (shown again by you: others like it are nothing new)
        let x = lib.id_of("fake", "x/a.jpg").unwrap().unwrap();
        lib.set_private(&[x], false).unwrap();
        *fake.0.lock().unwrap() = [("b.jpg", 2), ("x/a.jpg", 1), ("y.jpg", 1)]
            .map(|f| entry(f.0, f.1, None))
            .into();
        scan(&lib, &fake, &mut || {}).unwrap();
        assert!(lib.private().unwrap().is_empty());
    }

    #[test]
    fn a_copy_of_a_private_photo_thats_only_online_is_private_and_so_is_that_one() {
        let (lib, fake) = one_private();
        lib.db
            .execute(
                "UPDATE items SET online = 1, remote_id = '1' WHERE path = 'a.jpg'",
                [],
            )
            .unwrap();
        let files = [("b.jpg", 2), ("copy.jpg", 1)];
        assert_eq!(seen_with(&lib, &fake, &files), [("b.jpg".into(), 2)]);
        let id = |p: &str| lib.id_of("fake", p).unwrap().unwrap();
        assert_eq!(
            lib.private().unwrap(),
            HashSet::from([id("a.jpg"), id("copy.jpg")])
        );
        assert_eq!(lib.hearts().unwrap(), HashSet::from([id("a.jpg")]));
    }

    #[test]
    fn private_on_another_computer_is_private_before_its_seen() {
        let lib = Library::in_memory().unwrap();
        let said = format!(
            r#"["private","{}"]"#,
            crate::library::choices::veiled("a.jpg")
        );
        lib.say("fake", &said);
        let fake = Fake(
            Mutex::new(vec![entry("a.jpg", 1, None), entry("b.jpg", 2, None)]),
            Mutex::default(),
        );
        scan(&lib, &fake, &mut || {
            let id = lib.id_of("fake", "a.jpg").unwrap().unwrap();
            assert!(lib.private().unwrap().contains(&id));
        })
        .unwrap();
        assert_eq!(lib.private().unwrap().len(), 1);
    }

    #[test]
    fn a_private_photo_that_leaves_a_left_out_folder_stays_private() {
        let lib = Library::in_memory().unwrap();
        let a = entry("Trips/a.jpg", 1, None);
        let fake = Fake(Mutex::new(vec![a]), Mutex::default());
        scan(&lib, &fake, &mut || {}).unwrap();
        let id = |p: &str| lib.id_of("fake", p).unwrap().unwrap();
        lib.set_private(&[id("Trips/a.jpg")], true).unwrap();
        // the loose photos of Trips are left out, and another app moves it to where it's shown
        *fake.1.lock().unwrap() = vec!["Trips/*".into()];
        *fake.0.lock().unwrap() = vec![
            entry("Trips/North/a.jpg", 1, None),
            entry("Trips/North/b.jpg", 2, None),
        ];
        scan(&lib, &fake, &mut || {}).unwrap();
        let private = lib.private().unwrap();
        assert!(private.contains(&id("Trips/North/a.jpg")));
        assert!(!private.contains(&id("Trips/North/b.jpg")));
    }

    #[test]
    fn reads_new_skips_unchanged_forgets_gone() {
        let dir = std::env::temp_dir().join(format!("ddp-scan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.jpg");
        std::fs::write(&p, crate::engine::metadata::tests::sample_jpeg(true)).unwrap();
        let lib = Library::in_memory().unwrap();
        let fake = Fake(
            Mutex::new(vec![entry("a.jpg", 1, Some(p)), entry("b.jpg", 2, None)]),
            Mutex::default(),
        );
        assert_eq!(
            scan(&lib, &fake, &mut || {}).unwrap(),
            Counts {
                seen: 2,
                read: 2,
                forgotten: 0
            }
        );
        assert_eq!(
            lib.timeline().unwrap()[0].path,
            "a.jpg",
            "dated by its EXIF, so first"
        );
        assert_eq!(
            scan(&lib, &fake, &mut || {}).unwrap(),
            Counts {
                seen: 2,
                read: 0,
                forgotten: 0
            },
            "nothing changed"
        );
        let all = std::mem::take(&mut *fake.0.lock().unwrap());
        *fake.1.lock().unwrap() = vec![String::new()];
        let away = scan(&lib, &fake, &mut || {}).unwrap();
        assert_eq!(
            away.forgotten, 0,
            "its drive isn't connected: nothing is forgotten"
        );
        fake.1.lock().unwrap().clear();
        *fake.0.lock().unwrap() = all;
        fake.0
            .lock()
            .unwrap()
            .push(entry("later.jpg", 9, Some(dir.join("later.jpg"))));
        scan(&lib, &fake, &mut || {}).unwrap();
        std::fs::write(
            dir.join("later.jpg"),
            crate::engine::metadata::tests::sample_jpeg(true),
        )
        .unwrap();
        let again = scan(&lib, &fake, &mut || {}).unwrap();
        assert_eq!(again.read, 1, "what couldn't be read is tried again");
        fake.0.lock().unwrap().retain(|e| e.path != "later.jpg");
        scan(&lib, &fake, &mut || {}).unwrap();
        fake.0.lock().unwrap().retain(|e| e.path == "a.jpg");
        fake.0.lock().unwrap()[0].size = 5;
        assert_eq!(
            scan(&lib, &fake, &mut || {}).unwrap(),
            Counts {
                seen: 1,
                read: 1,
                forgotten: 1
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
