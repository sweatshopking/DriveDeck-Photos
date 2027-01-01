// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars and tags put into the photos themselves, once that's turned on. The library has them first
//! and keeps them, so a file that can't be changed loses nothing. Each file is done as with places:
//! a copy of it is kept, and what's on the drive afterwards is read again.

use std::io::ErrorKind;
use std::path::Path;

use super::{Target, clear_kept, keep_under, rewrite, scan, together, why};
use crate::engine::marks_in::{self, Say};
use crate::library::Library;
use crate::storage::files::is_online_only;

/// How much the copies may take up together: the oldest go before that, as with stars there can be
/// thousands of them.
const MOST: u64 = 2 << 30;

#[derive(Debug, Default, PartialEq)]
pub struct Written {
    /// Those changed just now.
    pub done: usize,
    /// Those that couldn't be, and why, of the first.
    pub failed: usize,
    pub why: Option<String>,
    /// Another app had said something meanwhile.
    pub news: bool,
}

impl Written {
    pub fn add(&mut self, more: Written) {
        self.done += more.done;
        self.failed += more.failed;
        self.why = self.why.take().or(more.why);
        self.news |= more.news;
    }
}

/// Makes the files say what Photos knows about these things (`Say`: which; what it says about them is
/// looked up now, so the last word counts). Photos that are only online and kinds that can't hold it
/// are passed by. `kept`: where photos stay as they were for a while.
pub fn write(lib: &Library, of: &[(Target, Say)], kept: &Path) -> rusqlite::Result<Written> {
    clear_kept(kept);
    let mut out = Written::default();
    for some in of.chunks(16) {
        // (changed by another app, and no scan saw it yet: what it says there counts)
        for (t, _) in some {
            let file = t.root.join(&t.path);
            let known = lib.known(&t.account, &t.path)?.map(|k| (k.0, k.1));
            let now = std::fs::metadata(&file).ok().map(|m| scan::like(&m));
            if marks_in::can(&file)
                && !is_online_only(&file)
                && known.is_some()
                && now.is_some()
                && known != now
            {
                out.news |= scan::again(lib, &t.account, &file, &t.path).is_ok();
            }
        }
        let marks = lib.marks()?;
        let mut all = Vec::new();
        for (t, about) in some {
            let file = t.root.join(&t.path);
            let (Some(id), true) = (lib.id_of(&t.account, &t.path)?, marks_in::can(&file)) else {
                continue;
            };
            // (on Windows they're in the folder all the same, and reading one fetches it)
            if is_online_only(&file) || !file.exists() && lib.far(&t.account, &t.path)?.is_some() {
                continue;
            }
            let known = lib.known(&t.account, &t.path)?.map(|k| (k.0, k.1));
            all.push((t, file, id, known, marks.about(id, about)));
        }
        let done = together(&all, 8, |(_, file, _, known, say)| {
            let old = std::fs::symlink_metadata(file)?;
            // (it was made so that nobody changes it: that it could still be replaced isn't the point)
            if old.permissions().readonly() {
                return Err(ErrorKind::PermissionDenied.into());
            }
            let as_known = Some(scan::like(&old)) == *known;
            let new = rewrite(file, |was| marks_in::with_marks(was, say), kept)?;
            Ok((new, as_known))
        });
        for ((t, file, id, known, say), done) in all.iter().zip(done) {
            match done {
                Ok((true, as_known)) => {
                    out.done += 1;
                    let _ = scan::add(lib, &t.account, file, &t.path);
                    // (moved by another app before the next scan, it's known by its size and time)
                    lib.as_it_is(&t.account, &t.path)?;
                    if let Some((_, was)) = known.filter(|_| as_known) {
                        lib.same_picture(*id, was)?;
                    }
                    // (the same photo in another account isn't the same file till it's there too:
                    // what it knew before mustn't come back then)
                    for other in lib.stands_for(*id)? {
                        lib.mark_as(other, say)?;
                    }
                }
                Ok((false, _)) => {}
                Err(e) => {
                    out.failed += 1;
                    out.why.get_or_insert_with(|| why(&e));
                }
            }
        }
        keep_under(kept, MOST);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::changes::{Change, undo};
    use crate::engine::metadata;
    use std::fs;
    use std::path::PathBuf;

    struct Pc {
        d: tempfile::TempDir,
        root: PathBuf,
        kept: PathBuf,
        lib: Library,
    }

    impl Pc {
        fn new(files: &[&str]) -> Self {
            let d = tempfile::tempdir().unwrap();
            let (root, kept) = (d.path().join("root"), d.path().join("kept"));
            fs::create_dir_all(&root).unwrap();
            let lib = Library::in_memory().unwrap();
            for p in files {
                if p.ends_with(".mp4") {
                    fs::write(root.join(p), "a video").unwrap();
                } else {
                    image::RgbImage::from_pixel(40, 30, image::Rgb([9, 99, 200]))
                        .save(root.join(p))
                        .unwrap();
                }
                scan::add(&lib, "a", &root.join(p), p).unwrap();
            }
            Pc { d, root, kept, lib }
        }
        fn id(&self, p: &str) -> i64 {
            self.lib.id_of("a", p).unwrap().unwrap()
        }
        fn t(&self, p: &str) -> Target {
            Target {
                account: "a".into(),
                root: self.root.clone(),
                path: p.into(),
            }
        }
        fn says(&self, p: &str) -> (u8, Vec<String>) {
            let m = metadata::from_path(&self.root.join(p)).unwrap();
            (m.stars.unwrap_or(0), m.tags)
        }
        fn knows(&self, p: &str) -> (u8, Vec<String>) {
            let m = self.lib.marks().unwrap();
            let id = self.id(p);
            let n = m.stars.get(&id).copied().unwrap_or(0);
            (n, m.tags.get(&id).cloned().unwrap_or_default())
        }
        fn write(&self, p: &[&str], say: Say) -> Written {
            let of: Vec<_> = p.iter().map(|p| (self.t(p), say.clone())).collect();
            write(&self.lib, &of, &self.kept).unwrap()
        }
        fn bytes(&self, p: &str) -> Vec<u8> {
            fs::read(self.root.join(p)).unwrap()
        }
        fn copies(&self) -> Vec<PathBuf> {
            let all = fs::read_dir(&self.kept).into_iter().flatten().flatten();
            all.map(|e| e.path()).collect()
        }
    }

    fn stars() -> Say {
        Say {
            stars: Some(0),
            tags: vec![],
        }
    }

    fn tag(t: &str) -> Say {
        Say {
            stars: None,
            tags: vec![(t.into(), true)],
        }
    }

    fn words(t: &[&str]) -> Vec<String> {
        t.iter().map(|t| t.to_string()).collect()
    }

    #[test]
    fn what_you_said_is_in_the_file_and_undone_there_too() {
        let pc = Pc::new(&["1.jpg", "2.png", "3.mp4"]);
        let all = ["1.jpg", "2.png", "3.mp4"];
        let ids = all.map(|p| pc.id(p));
        let plain = pc.bytes("1.jpg");
        // (the file came with three, from another app)
        let three = Say {
            stars: Some(3),
            tags: vec![("Sea".into(), true)],
        };
        let came = marks_in::with_marks(&plain, &three).unwrap();
        fs::write(pc.root.join("1.jpg"), &came).unwrap();
        scan::add(&pc.lib, "a", &pc.root.join("1.jpg"), "1.jpg").unwrap();

        let a = pc.lib.set_stars(&ids, 5).unwrap();
        // only Photos knows it so far
        assert_eq!((pc.says("1.jpg").0, pc.knows("1.jpg").0), (3, 5));
        assert_eq!(pc.lib.marks_unwritten(|_| true).unwrap().len(), 2);
        assert_eq!(pc.write(&all, stars()).done, 2);
        for p in &all[..2] {
            assert_eq!((pc.says(p).0, pc.knows(p).0), (5, 5));
        }
        assert_eq!(pc.says("1.jpg").1, ["Sea"]);
        assert_eq!(pc.bytes("3.mp4"), b"a video");
        assert!(pc.lib.marks_unwritten(|_| true).unwrap().is_empty());
        // as they were: kept, both of them
        let copies = pc.copies();
        assert!(copies.len() == 2 && copies.iter().any(|c| fs::read(c).unwrap() == came));
        // (once more does nothing)
        assert_eq!(pc.write(&all, stars()), Written::default());

        let b = pc.lib.set_tag(&ids[..1], "sea", false).unwrap();
        let c = pc.lib.set_tag(&ids[..1], "Harbour", true).unwrap();
        let both = Say {
            stars: None,
            tags: vec![("sea".into(), true), ("Harbour".into(), true)],
        };
        pc.write(&["1.jpg"], both.clone());
        assert_eq!(pc.says("1.jpg"), (5, words(&["Harbour"])));

        // taken back, one after the other: Photos knows it at once, and then the file says it
        for was in [c, b] {
            assert!(undo(&pc.lib, Change::Marked(was), pc.d.path()).1.is_none());
        }
        assert_eq!(pc.knows("1.jpg").1, ["Sea"]);
        pc.write(&["1.jpg"], both);
        assert_eq!(pc.says("1.jpg").1, ["Sea"]);
        undo(&pc.lib, Change::Marked(a), pc.d.path());
        assert_eq!((pc.knows("1.jpg").0, pc.knows("2.png").0), (3, 0));
        pc.write(&all, stars());
        assert_eq!(
            (pc.says("1.jpg"), pc.says("2.png")),
            ((3, words(&["Sea"])), (0, vec![]))
        );
        let shown = |b: &[u8]| image::load_from_memory(b).unwrap().into_rgb8();
        assert_eq!(shown(&pc.bytes("1.jpg")), shown(&plain));
    }

    #[test]
    fn a_file_that_cant_be_changed_loses_nothing() {
        let pc = Pc::new(&["1.jpg", "2.jpg", "3.jpg"]);
        let all = ["1.jpg", "2.jpg", "3.jpg"];
        let ids = all.map(|p| pc.id(p));
        pc.lib.set_stars(&ids, 4).unwrap();
        let before = all.map(|p| pc.bytes(p));
        // made read-only; gone; and damaged since
        let may = fs::metadata(pc.root.join("1.jpg")).unwrap().permissions();
        let mut not = may.clone();
        not.set_readonly(true);
        fs::set_permissions(pc.root.join("1.jpg"), not).unwrap();
        fs::remove_file(pc.root.join("2.jpg")).unwrap();
        fs::write(pc.root.join("3.jpg"), &before[2][..40]).unwrap();
        let w = pc.write(&all, stars());
        assert_eq!((w.done, w.failed), (0, 3));
        assert!(w.why.is_some());
        assert_eq!(pc.bytes("1.jpg"), before[0]);
        assert_eq!(pc.bytes("3.jpg"), before[2][..40]);
        assert!(all.iter().all(|p| pc.knows(p).0 == 4));
        // it can be changed again: then it's made up for
        fs::set_permissions(pc.root.join("1.jpg"), may).unwrap();
        let left = pc.lib.marks_unwritten(|_| true).unwrap();
        assert!(left.iter().any(|l| l.0 == ids[0] && l.1.stars.is_some()));
        assert_eq!(pc.write(&["1.jpg"], left[0].1.clone()).done, 1);
        assert_eq!(pc.says("1.jpg").0, 4);
        // no copy can be kept: then it isn't touched
        pc.lib.set_stars(&ids[..1], 2).unwrap();
        let now = pc.bytes("1.jpg");
        let of = [(pc.t("1.jpg"), stars())];
        let w = write(&pc.lib, &of, &pc.root.join("1.jpg")).unwrap();
        assert!(w.failed == 1 && pc.bytes("1.jpg") == now);
    }

    /// OneDrive's own program would fetch it.
    #[cfg(windows)]
    #[test]
    fn one_thats_only_online_is_passed_by() {
        let pc = Pc::new(&["1.jpg"]);
        pc.lib.set_stars(&[pc.id("1.jpg")], 4).unwrap();
        crate::storage::files::tests::make_online_only(&pc.root.join("1.jpg"));
        assert_eq!(pc.write(&["1.jpg"], stars()), Written::default());
        assert!(pc.copies().is_empty() && pc.knows("1.jpg").0 == 4);
    }

    #[test]
    fn the_file_keeps_its_date_and_whats_known_of_the_picture() {
        let pc = Pc::new(&["1.jpg"]);
        let id = pc.id("1.jpg");
        let file = pc.root.join("1.jpg");
        let when = |f: &Path| fs::metadata(f).unwrap().modified().unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_500_000_000);
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        scan::add(&pc.lib, "a", &file, "1.jpg").unwrap();
        pc.lib.pretend_looked_at(id);
        assert_eq!(pc.lib.looked_at(id), 3);
        pc.lib.set_tag(&[id], "Sea", true).unwrap();
        assert_eq!(pc.write(&["1.jpg"], tag("Sea")).done, 1);
        // a second later, which is how sync sees that there's something new
        assert_eq!(when(&file), old + std::time::Duration::from_secs(1));
        assert_eq!(
            pc.lib.looked_at(id),
            3,
            "the faces in it needn't be looked for again"
        );
        // another app changed it, and the library doesn't know yet: then they're looked for again
        image::RgbImage::new(20, 20).save(&file).unwrap();
        pc.lib.set_tag(&[id], "Land", true).unwrap();
        assert_eq!(pc.write(&["1.jpg"], tag("Land")).done, 1);
        assert_eq!(pc.lib.looked_at(id), 0);
        assert!(pc.says("1.jpg").1.contains(&"Land".to_string()));
    }

    /// A folder the library is brought up to date with.
    struct Folder<'a>(&'a Path);
    impl crate::storage::Storage for Folder<'_> {
        fn id(&self) -> &str {
            "a"
        }
        fn name(&self) -> &str {
            "A"
        }
        fn caps(&self) -> crate::storage::Caps {
            crate::storage::Caps::default()
        }
        fn list(
            &self,
            visit: &mut dyn FnMut(crate::storage::Entry),
        ) -> crate::storage::Result<Vec<String>> {
            for e in fs::read_dir(self.0).unwrap().flatten() {
                let (size, modified) = scan::like(&e.metadata().unwrap());
                visit(crate::storage::Entry {
                    path: e.file_name().into_string().unwrap(),
                    size,
                    modified,
                    local: Some(e.path()),
                    remote_id: None,
                    video: false,
                });
            }
            Ok(Vec::new())
        }
    }

    #[test]
    fn what_another_app_says_later_counts_and_lost_notes_dont() {
        let pc = Pc::new(&["1.jpg", "2.jpg"]);
        let plain = pc.bytes("1.jpg");
        let ids = ["1.jpg", "2.jpg"].map(|p| pc.id(p));
        // (a while later, as the clock of a file counts in seconds)
        let later = std::cell::Cell::new(100);
        let save = |p: &str, new: &[u8]| {
            fs::write(pc.root.join(p), new).unwrap();
            later.set(later.get() + 100);
            let then = std::time::SystemTime::now() + std::time::Duration::from_secs(later.get());
            let file = fs::File::options().write(true).open(pc.root.join(p));
            file.unwrap().set_modified(then).unwrap();
        };
        let look = || scan::scan(&pc.lib, &Folder(&pc.root), &mut || {}).unwrap();
        pc.lib.set_stars(&ids, 3).unwrap();
        pc.lib.set_tag(&ids[..1], "Sea", true).unwrap();
        let all = Say {
            stars: Some(0),
            tags: vec![("Sea".into(), true)],
        };
        // (2.jpg isn't written: only Photos knows)
        pc.write(&["1.jpg"], all);
        let left = |p: &str| {
            let all = pc.lib.marks_unwritten(|_| true).unwrap();
            all.iter().any(|u| u.0 == pc.id(p))
        };
        assert!(!left("1.jpg") && left("2.jpg"));
        assert!(pc.lib.marks_unwritten(|a| a != "a").unwrap().is_empty());
        // another app gives other stars, and takes the tag away
        let other = Say {
            stars: Some(5),
            tags: vec![("Sea".into(), false), ("Sun".into(), true)],
        };
        for p in ["1.jpg", "2.jpg"] {
            let new = marks_in::with_marks(&pc.bytes(p), &other).unwrap();
            save(p, &new);
        }
        look();
        assert_eq!(pc.knows("1.jpg"), (5, words(&["Sun"])));
        assert!(!left("1.jpg"));
        // (never said the same: what you said in Photos still counts)
        assert!(pc.knows("2.jpg").0 == 3 && left("2.jpg"));
        // (none, and then some again)
        pc.lib.set_stars(&ids[..1], 0).unwrap();
        pc.write(&["1.jpg"], stars());
        let again = |n| Say {
            stars: Some(n),
            tags: vec![],
        };
        let new = marks_in::with_marks(&pc.bytes("1.jpg"), &again(4)).unwrap();
        save("1.jpg", &new);
        look();
        assert!(pc.knows("1.jpg").0 == 4 && !left("1.jpg"));
        // another app was quicker than the next look: what it said isn't lost when Photos writes
        let new = marks_in::with_marks(&pc.bytes("1.jpg"), &again(2)).unwrap();
        save("1.jpg", &new);
        pc.lib.set_tag(&ids[..1], "Land", true).unwrap();
        pc.write(&["1.jpg"], tag("Land"));
        assert_eq!(pc.knows("1.jpg"), (2, words(&["Land", "Sun"])));
        assert_eq!(pc.says("1.jpg"), (2, words(&["Sun", "Land"])));
        // it can't be read just now: what's known stays, and what you said too
        pc.lib.set_stars(&ids[..1], 0).unwrap();
        let whole = pc.bytes("1.jpg");
        save("1.jpg", b"");
        let w = pc.write(&["1.jpg"], stars());
        assert!(w.done == 0 && !w.news);
        save("1.jpg", &whole);
        look();
        assert!(pc.knows("1.jpg").0 == 0 && left("1.jpg"));
        pc.write(&["1.jpg"], stars());
        // only the tags were lost on the way: they stay
        let only = marks_in::with_marks(&plain, &again(5)).unwrap();
        save("1.jpg", &only);
        look();
        assert!(pc.knows("1.jpg").0 == 5 && pc.knows("1.jpg").1.contains(&"Land".into()));
        // a program that loses the notes: what you said stays
        pc.lib.set_stars(&ids[..1], 4).unwrap();
        pc.write(&["1.jpg"], stars());
        save("1.jpg", &plain);
        look();
        assert_eq!(pc.knows("1.jpg").0, 4);
    }

    #[test]
    fn renamed_by_another_app_right_after_its_still_the_same_photo() {
        let pc = Pc::new(&["1.jpg"]);
        let id = pc.id("1.jpg");
        pc.lib.set_hearts(&[id], true).unwrap();
        pc.lib.set_stars(&[id], 4).unwrap();
        pc.write(&["1.jpg"], stars());
        fs::rename(pc.root.join("1.jpg"), pc.root.join("9.jpg")).unwrap();
        scan::scan(&pc.lib, &Folder(&pc.root), &mut || {}).unwrap();
        assert!(pc.lib.hearts().unwrap().contains(&pc.id("9.jpg")));
    }

    #[test]
    fn the_copies_never_fill_the_drive() {
        let d = tempfile::tempdir().unwrap();
        for (n, name) in ["before-1", "before-2", "before-3", "else"]
            .iter()
            .enumerate()
        {
            let f = d.path().join(name);
            fs::write(&f, [0; 100]).unwrap();
            let at = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000 + n as u64);
            fs::File::options()
                .write(true)
                .open(&f)
                .unwrap()
                .set_modified(at)
                .unwrap();
        }
        let left = || {
            let mut v: Vec<_> = fs::read_dir(d.path()).unwrap().flatten().collect();
            v.sort_by_key(|e| e.file_name());
            v.iter()
                .map(|e| e.file_name().into_string().unwrap())
                .collect::<Vec<_>>()
        };
        keep_under(d.path(), 300);
        assert_eq!(left().len(), 4);
        keep_under(d.path(), 210);
        assert_eq!(left(), ["before-2", "before-3", "else"]);
        keep_under(&d.path().join("not there"), 0);
    }
}
