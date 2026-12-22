// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Brings the library up to date with one service: new and changed files are read, files that
//! went are forgotten, unchanged ones are skipped (so a second scan takes seconds).

use drivedeck_core::tr;
use std::collections::HashSet;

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
    let mut seen = HashSet::with_capacity(entries.len());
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
            match read {
                Ok(m) => found.push((e, m, metadata::VERSION)),
                // (couldn't be read just now: what was known stays, and the next scan tries again)
                Err(_) if known.is_some() => {}
                Err(_) => found.push((e, Metadata::default(), 0)),
            }
        }
        if found.is_empty() {
            continue;
        }
        lib.batch(|lib| {
            for (e, m, version) in &found {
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
                counts.read += 1;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
        saved();
    }
    // (what couldn't be looked at isn't gone)
    let kept = [store.skipped(), &unread].concat();
    counts.forgotten = lib
        .batch(|lib| lib.forget_except(account, &seen, &kept))
        .map_err(|e| e.to_string())?;
    lib.follow(account).map_err(|e| e.to_string())?;
    Ok(counts)
}

/// What a file says of itself. (One so damaged that it trips the reader up doesn't end the scan.)
fn read(file: &std::path::Path, video: bool) -> std::io::Result<Metadata> {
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
    let meta = std::fs::metadata(file).map_err(|e| e.to_string())?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs() as i64);
    let video = crate::engine::file_types::is_supported_video(file);
    let (m, version) =
        read(file, video).map_or((Metadata::default(), 0), |m| (m, metadata::VERSION));
    lib.put(
        account,
        path,
        video,
        meta.len(),
        modified,
        None,
        &m,
        version,
    )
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
