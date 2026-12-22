// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Deleting, moving and renaming photos: the files first (storage::files), then the library, and
//! what's needed to take each change back. The disk is always right: if the library couldn't be
//! told, the next scan sees it.

use std::path::PathBuf;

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
}

impl Change {
    pub fn len(&self) -> usize {
        match self {
            Change::Deleted(v) => v.len(),
            Change::Moved(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// The change, and the first reason any of it couldn't be done.
pub type Outcome = (Change, Option<String>);

fn first(problem: &mut Option<String>, e: std::io::Error) {
    problem.get_or_insert_with(|| match e.kind() {
        std::io::ErrorKind::NotFound => "The file isn't there any more.".into(),
        std::io::ErrorKind::PermissionDenied => "This PC doesn't allow changing it.".into(),
        std::io::ErrorKind::StorageFull => "The drive is full.".into(),
        _ => e.to_string(),
    });
}

pub fn delete(lib: &Library, targets: Vec<Target>, trash: &std::path::Path) -> Outcome {
    let (mut done, mut problem) = (Vec::new(), None);
    for t in targets {
        match files::trash(&t.root.join(&t.path), &t.root, trash) {
            Ok(trashed) => {
                let _ = lib.forget(&t.account, &t.path);
                done.push((t, trashed));
            }
            Err(e) => first(&mut problem, e),
        }
    }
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

/// Takes a change back. Says how many came back, and what's left when some couldn't.
pub fn undo(lib: &Library, change: Change) -> (usize, Option<(Change, String)>) {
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
                .timeline(99, 0)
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
        let (back, left) = undo(&lib, c);
        assert!(back == 2 && left.is_none());
        assert_eq!(paths(), start);
        assert_eq!(fs::read_to_string(root.join("3.jpg")).unwrap(), "3.jpg");

        let (c, problem) = move_to(&lib, vec![t("Trips/1.jpg"), t("3.jpg")], "Trips");
        assert!(c.len() == 1 && problem.is_none(), "one was there already");
        assert_eq!(paths(), ["Trips/1.jpg", "Trips/2.jpg", "Trips/3.jpg"]);
        undo(&lib, c);
        assert_eq!(paths(), start);

        let (c, _) = rename(&lib, t("3.jpg"), " Best one ");
        assert_eq!(paths()[0], "Best one.jpg");
        undo(&lib, c);
        assert_eq!(paths(), start);
        let (c, problem) = rename(&lib, t("3.jpg"), "  ");
        assert!(c.is_empty() && problem.is_some());
        assert_eq!(paths(), start);

        // a trash emptied in between: said, and what's left can be tried again
        let (c, _) = delete(&lib, vec![t("3.jpg")], &trash);
        fs::remove_file(trash.join("files/3.jpg")).unwrap();
        let (back, left) = undo(&lib, c);
        assert!(back == 0 && left.is_some_and(|l| l.0.len() == 1));
        fs::remove_dir_all(&d).unwrap();
    }
}
