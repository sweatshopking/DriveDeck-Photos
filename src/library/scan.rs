// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Brings the library up to date with one service: new and changed files are read, files that
//! went are forgotten, unchanged ones are skipped (so a second scan takes seconds).

use std::collections::HashSet;

use super::Library;
use crate::engine::metadata::{self, Metadata};
use crate::storage::{Entry, Storage};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub seen: usize,
    pub read: usize,
    pub forgotten: usize,
}

pub fn scan(lib: &Library, store: &dyn Storage) -> Result<Counts, String> {
    let mut entries: Vec<Entry> = Vec::new();
    store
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
        lib.batch(|lib| {
            for e in chunk {
                seen.insert(e.path.clone());
                if let Some((size, modified, version)) = lib.known(account, &e.path)?
                    && size == e.size
                    && modified == e.modified
                    && version >= metadata::VERSION
                {
                    continue;
                }
                // (videos: their own reader comes with video playback; until then size and dates)
                let m = match (&e.local, e.video) {
                    (Some(p), false) => metadata::from_path(p).unwrap_or_default(),
                    _ => Metadata::default(),
                };
                lib.put(
                    account,
                    &e.path,
                    e.video,
                    e.size,
                    e.modified,
                    e.remote_id.as_deref(),
                    &m,
                    metadata::VERSION,
                )?;
                counts.read += 1;
            }
            Ok(())
        })
        .map_err(|e| e.to_string())?;
    }
    counts.forgotten = lib
        .batch(|lib| lib.forget_except(account, &seen, store.skipped()))
        .map_err(|e| e.to_string())?;
    Ok(counts)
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
    let m = if video {
        Metadata::default()
    } else {
        metadata::from_path(file).unwrap_or_default()
    };
    lib.put(
        account,
        path,
        video,
        meta.len(),
        modified,
        None,
        &m,
        metadata::VERSION,
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{Caps, Result};
    use std::sync::Mutex;

    struct Fake(Mutex<Vec<Entry>>);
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
        fn list(&self, visit: &mut dyn FnMut(Entry)) -> Result<()> {
            self.0.lock().unwrap().iter().cloned().for_each(visit);
            Ok(())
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
        let fake = Fake(Mutex::new(vec![
            entry("a.jpg", 1, Some(p)),
            entry("b.jpg", 2, None),
        ]));
        assert_eq!(
            scan(&lib, &fake).unwrap(),
            Counts {
                seen: 2,
                read: 2,
                forgotten: 0
            }
        );
        assert_eq!(
            lib.timeline(1, 0).unwrap()[0].path,
            "a.jpg",
            "dated by its EXIF, so first"
        );
        assert_eq!(
            scan(&lib, &fake).unwrap(),
            Counts {
                seen: 2,
                read: 0,
                forgotten: 0
            },
            "nothing changed"
        );
        fake.0.lock().unwrap().retain(|e| e.path == "a.jpg");
        fake.0.lock().unwrap()[0].size = 5;
        assert_eq!(
            scan(&lib, &fake).unwrap(),
            Counts {
                seen: 1,
                read: 1,
                forgotten: 1
            }
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
