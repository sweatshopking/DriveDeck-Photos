// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars, tags, and categories: those a photo's file came with, and yours, which count before them. The files
//! themselves are only changed for it once you turn that on, for stars and tags (changes/marked.rs).

use std::collections::{BTreeMap, HashMap};

use rusqlite::{OptionalExtension, params};

use super::Library;
use crate::engine::marks_in::{self, Say};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Marks {
    /// 1 to 5.
    pub stars: HashMap<i64, u8>,
    /// By name.
    pub tags: HashMap<i64, Vec<String>>,
    /// The category you gave; 0: none.
    pub kinds: HashMap<i64, u8>,
    /// The one it looks like.
    pub like: HashMap<i64, u8>,
}

impl Marks {
    /// Every tag there is, by name, with how many photos have it.
    pub fn all_tags(&self) -> Vec<(String, usize)> {
        let mut all: BTreeMap<String, (String, usize)> = BTreeMap::new();
        for t in self.tags.values().flatten() {
            all.entry(t.to_lowercase())
                .or_insert_with(|| (t.clone(), 0))
                .1 += 1;
        }
        all.into_values().collect()
    }

    /// What's known of a photo now about these things.
    pub fn about(&self, item: i64, these: &Say) -> Say {
        let tags = self.tags.get(&item).map_or(&[][..], Vec::as_slice);
        let now = |t: &String| match tags.iter().find(|n| same(n, t)) {
            Some(n) => (n.clone(), true),
            None => (t.clone(), false),
        };
        Say {
            stars: (these.stars).map(|_| self.stars.get(&item).copied().unwrap_or(0)),
            tags: these.tags.iter().map(|t| now(&t.0)).collect(),
        }
    }
}

/// What you said about a tag: its name, and whether the photo has it. None: nothing.
type Word = Option<(String, bool)>;

/// What you had said about photos before a change: None where nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    pub stars: Vec<(i64, Option<u8>)>,
    /// The tag, and what you had said about it, in the capitals it had then.
    pub tags: Vec<(i64, String, Word)>,
    /// What was known of each, whoever had said it: the file may say something else since.
    pub known: Vec<(i64, Say)>,
    /// It went into the files too, so it's taken back there as well.
    pub in_files: bool,
    pub kinds: Vec<(i64, Option<u8>)>,
}

impl Library {
    pub fn marks(&self) -> rusqlite::Result<Marks> {
        let mut m = Marks::default();
        let mut q = self.db.prepare(
            "SELECT id, stars, tags FROM main.items WHERE stars IS NOT NULL OR tags IS NOT NULL",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            if let Some(n) = r.get(1)? {
                m.stars.insert(id, n);
            }
            if let Some(t) = r.get::<_, Option<String>>(2)? {
                m.tags.insert(id, t.lines().map(String::from).collect());
            }
        }
        let mut q = self.db.prepare(
            "SELECT i.id, s.stars FROM yours.stars s JOIN yours.files f ON f.id = s.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            match r.get(1)? {
                0 => m.stars.remove(&r.get(0)?),
                n => m.stars.insert(r.get(0)?, n),
            };
        }
        let mut q = self.db.prepare(
            "SELECT i.id, t.tag, t.has FROM yours.tags t JOIN yours.files f ON f.id = t.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (tag, has): (String, bool) = (r.get(1)?, r.get(2)?);
            let of = m.tags.entry(r.get(0)?).or_default();
            of.retain(|t| !same(t, &tag));
            if has {
                of.push(tag);
            }
        }
        m.tags.retain(|_, t| !t.is_empty());
        for t in m.tags.values_mut() {
            t.sort_by_key(|t| t.to_lowercase());
        }
        let two = |sql: &str| -> rusqlite::Result<HashMap<i64, u8>> {
            let mut q = self.db.prepare(sql)?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
        };
        m.kinds = two(
            "SELECT i.id, k.kind FROM yours.kinds k JOIN yours.files f ON f.id = k.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        m.like = two("SELECT item, kind FROM main.seen WHERE kind > 0")?;
        Ok(m)
    }

    /// 0: in none. None: what it looks like, as if nothing was said.
    pub fn set_kind(&self, items: &[i64], kind: Option<u8>) -> rusqlite::Result<Before> {
        self.batch(|_| {
            let mut was = Before::default();
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                let old: Option<u8> = self
                    .db
                    .query_row(
                        "SELECT kind FROM yours.kinds WHERE file = ?1",
                        [file],
                        |r| r.get(0),
                    )
                    .optional()?;
                if old != kind {
                    self.say_kind(file, kind)?;
                    was.kinds.push((item, old));
                }
            }
            Ok(was)
        })
    }

    fn say_kind(&self, file: i64, kind: Option<u8>) -> rusqlite::Result<()> {
        match kind {
            Some(n) => self.db.execute(
                "INSERT OR REPLACE INTO yours.kinds (file, kind) VALUES (?1, ?2)",
                params![file, n],
            ),
            None => self
                .db
                .execute("DELETE FROM yours.kinds WHERE file = ?1", [file]),
        }
        .map(|_| ())
    }

    /// 0: none, whatever the file says.
    pub fn set_stars(&self, items: &[i64], stars: u8) -> rusqlite::Result<Before> {
        self.batch(|_| {
            let mut was = Before::default();
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                let old: Option<u8> = self
                    .db
                    .query_row(
                        "SELECT stars FROM yours.stars WHERE file = ?1",
                        [file],
                        |r| r.get(0),
                    )
                    .optional()?;
                let says: Option<u8> = self.db.query_row(
                    "SELECT stars FROM main.items WHERE id = ?1",
                    [item],
                    |r| r.get(0),
                )?;
                let before = old.or(says).unwrap_or(0);
                if before == stars {
                    continue;
                }
                self.db.execute(
                    "INSERT OR REPLACE INTO yours.stars (file, stars) VALUES (?1, ?2)",
                    params![file, stars],
                )?;
                was.stars.push((item, old));
                let known = Say {
                    stars: Some(before),
                    tags: Vec::new(),
                };
                was.known.push((item, known));
            }
            Ok(was)
        })
    }

    pub fn set_tag(&self, items: &[i64], tag: &str, on: bool) -> rusqlite::Result<Before> {
        self.batch(|_| {
            let mut was = Before::default();
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                let old = self.yours_tag(file, tag)?;
                let says: Option<String> = self.db.query_row(
                    "SELECT tags FROM main.items WHERE id = ?1",
                    [item],
                    |r| r.get(0),
                )?;
                let says = says.unwrap_or_default();
                let says = says.lines().find(|t| same(t, tag));
                if old.as_ref().map_or(says.is_some(), |o| o.1) == on {
                    continue;
                }
                if let Some((name, _)) = &old {
                    self.no_word(file, name)?;
                }
                self.db.execute(
                    "INSERT INTO yours.tags (file, tag, has) VALUES (?1, ?2, ?3)",
                    params![file, tag, on],
                )?;
                // (in the capitals it had)
                let name = old.as_ref().filter(|o| o.1).map(|o| o.0.as_str());
                let name = name.or(says).unwrap_or(tag).to_string();
                let known = Say {
                    stars: None,
                    tags: vec![(name, !on)],
                };
                was.known.push((item, known));
                was.tags.push((item, tag.to_string(), old));
            }
            Ok(was)
        })
    }

    /// What you said about this tag, in whatever capitals.
    fn yours_tag(&self, file: i64, tag: &str) -> rusqlite::Result<Word> {
        let all: Vec<(String, bool)> = self
            .db
            .prepare_cached("SELECT tag, has FROM yours.tags WHERE file = ?1")?
            .query_map([file], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(all.into_iter().find(|t| same(&t.0, tag)))
    }

    fn no_word(&self, file: i64, tag: &str) -> rusqlite::Result<()> {
        self.db
            .execute(
                "DELETE FROM yours.tags WHERE file = ?1 AND tag = ?2",
                params![file, tag],
            )
            .map(|_| ())
    }

    pub fn marks_back(&self, was: &Before) -> rusqlite::Result<()> {
        self.batch(|_| {
            for (item, stars) in &was.stars {
                let Some(file) = self.yours_id(*item)? else {
                    continue;
                };
                match stars {
                    Some(n) => self.db.execute(
                        "INSERT OR REPLACE INTO yours.stars (file, stars) VALUES (?1, ?2)",
                        params![file, n],
                    )?,
                    None => self
                        .db
                        .execute("DELETE FROM yours.stars WHERE file = ?1", [file])?,
                };
            }
            for (item, kind) in &was.kinds {
                if let Some(file) = self.yours_id(*item)? {
                    self.say_kind(file, *kind)?;
                }
            }
            for (item, tag, had) in &was.tags {
                let Some(file) = self.yours_id(*item)? else {
                    continue;
                };
                self.no_word(file, tag)?;
                if let Some((tag, had)) = had {
                    self.db.execute(
                        "INSERT INTO yours.tags (file, tag, has) VALUES (?1, ?2, ?3)",
                        params![file, tag, had],
                    )?;
                }
            }
            Ok(())
        })?;
        // (the file may have been changed along with it: what it says now isn't what it said then)
        let now = self.marks()?;
        for (item, known) in &was.known {
            if now.about(*item, known) != *known {
                self.mark_as(*item, known)?;
            }
        }
        Ok(())
    }

    /// You say all of this about a photo.
    pub fn mark_as(&self, item: i64, this: &Say) -> rusqlite::Result<()> {
        if let Some(n) = this.stars {
            self.set_stars(&[item], n)?;
        }
        for (tag, on) in &this.tags {
            self.set_tag(&[item], tag, *on)?;
        }
        Ok(())
    }

    /// Photos on this computer whose file could say what you said about them, and doesn't: what.
    /// `there`: the accounts that can be reached now.
    pub fn marks_unwritten(
        &self,
        there: impl Fn(&str) -> bool,
    ) -> rusqlite::Result<Vec<(i64, Say)>> {
        let mut all: BTreeMap<i64, Say> = BTreeMap::new();
        let from = "JOIN yours.files f ON f.id = y.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path
             WHERE i.online = 0 AND i.video = 0";
        let can = |r: &rusqlite::Row| -> rusqlite::Result<bool> {
            let (account, path): (String, String) = (r.get("account")?, r.get("path")?);
            Ok(there(&account) && marks_in::can(std::path::Path::new(&path)))
        };
        let mut q = self.db.prepare(&format!(
            "SELECT i.id, y.stars, i.account, i.path FROM yours.stars y {from} AND y.stars <> COALESCE(i.stars, 0)"
        ))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            if can(r)? {
                all.entry(r.get(0)?).or_default().stars = Some(r.get(1)?);
            }
        }
        let mut q = self.db.prepare(&format!(
            "SELECT i.id, y.tag, y.has, COALESCE(i.tags, ''), i.account, i.path FROM yours.tags y {from}"
        ))?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let (tag, has): (String, bool) = (r.get(1)?, r.get(2)?);
            let says: String = r.get(3)?;
            if says.lines().any(|t| same(t, &tag)) != has && can(r)? {
                all.entry(r.get(0)?).or_default().tags.push((tag, has));
            }
        }
        Ok(all.into_iter().collect())
    }

    /// A scan found a photo's file changed: where it said what you said, and says something else now,
    /// that was said in another app since, and counts. (When it says nothing of the kind any more,
    /// its notes were most likely lost on the way: yours stay.) Before the library has the new ones.
    pub fn said_elsewhere(
        &self,
        account: &str,
        path: &str,
        m: &crate::engine::metadata::Metadata,
    ) -> rusqlite::Result<()> {
        let old: Option<(i64, Option<u8>, Option<String>)> = self
            .db
            .query_row(
                "SELECT f.id, i.stars, i.tags FROM main.items i JOIN yours.files f USING (account, path)
                 WHERE i.account = ?1 AND i.path = ?2 AND i.online = 0",
                [account, path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let Some((file, stars, tags)) = old else {
            return Ok(());
        };
        let was = stars.unwrap_or(0);
        if let Some(now) = m.stars.filter(|now| *now != was) {
            self.db.execute(
                "UPDATE yours.stars SET stars = ?3 WHERE file = ?1 AND stars = ?2",
                params![file, was, now],
            )?;
        }
        if m.tags.is_empty() {
            return Ok(());
        }
        let was = tags.unwrap_or_default();
        let yours: Vec<(String, bool)> = self
            .db
            .prepare_cached("SELECT tag, has FROM yours.tags WHERE file = ?1")?
            .query_map([file], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (tag, has) in yours {
            let is = m.tags.iter().any(|t| same(t, &tag));
            if was.lines().any(|t| same(t, &tag)) == has && is != has {
                self.db.execute(
                    "UPDATE yours.tags SET has = ?3 WHERE file = ?1 AND tag = ?2",
                    params![file, tag, is],
                )?;
            }
        }
        Ok(())
    }

    /// Which of these tags you said nothing about yet, and whether you did about the stars.
    pub(super) fn unsaid(
        &self,
        item: i64,
        tags: &[String],
    ) -> rusqlite::Result<(bool, Vec<String>)> {
        let file: Option<i64> = self
            .db
            .prepare_cached(
                "SELECT f.id FROM yours.files f JOIN main.items i USING (account, path) WHERE i.id = ?1",
            )?
            .query_row([item], |r| r.get(0))
            .optional()?;
        let Some(file) = file else {
            return Ok((true, tags.to_vec()));
        };
        let stars = self
            .db
            .prepare_cached("SELECT 1 FROM yours.stars WHERE file = ?1")?
            .exists([file])?;
        let mut out = Vec::new();
        for t in tags {
            if self.yours_tag(file, t)?.is_none() {
                out.push(t.clone());
            }
        }
        Ok((!stars, out))
    }

    /// Only a photo's notes were changed just now, by Photos itself: what was found in the picture
    /// (the people, what's in it, the words) still holds. `was`: the file's time before.
    pub fn same_picture(&self, item: i64, was: i64) -> rusqlite::Result<()> {
        for table in ["faced", "seen", "texts"] {
            self.db.execute(
                &format!(
                    "UPDATE main.{table} SET modified = (SELECT modified FROM main.items WHERE id = ?1)
                     WHERE item = ?1 AND modified = ?2"
                ),
                [item, was],
            )?;
        }
        // (and whoever you pointed out in it is still where you said)
        self.db.execute(
            "UPDATE yours.pointed SET modified = (SELECT modified FROM main.items WHERE id = ?1)
             WHERE modified = ?2 AND file = (SELECT f.id FROM yours.files f
                 JOIN main.items i USING (account, path) WHERE i.id = ?1)",
            [item, was],
        )?;
        Ok(())
    }

    /// For tests: as if those had been looked for.
    #[cfg(test)]
    pub fn pretend_looked_at(&self, item: i64) {
        let all = [
            ("faced", "", ""),
            ("seen", ", row", ", x''"),
            ("texts", ", lines, told, receipt", ", '', 0, 0"),
        ];
        for (table, names, values) in all {
            let q = format!(
                "INSERT INTO main.{table} (item, version, modified{names}) SELECT id, 1, modified{values} FROM main.items WHERE id = ?1"
            );
            self.db.execute(&q, [item]).unwrap();
        }
    }

    /// How many of them still hold.
    #[cfg(test)]
    pub fn looked_at(&self, item: i64) -> usize {
        let holds = |table: &str| {
            let q = format!(
                "SELECT COUNT(*) FROM main.{table} t JOIN main.items i ON i.id = t.item WHERE i.id = ?1 AND t.modified = i.modified"
            );
            self.db
                .query_row(&q, [item], |r| r.get::<_, i64>(0))
                .unwrap()
                == 1
        };
        ["faced", "seen", "texts"]
            .iter()
            .filter(|t| holds(t))
            .count()
    }
}

/// Capitals don't make another tag.
pub fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::metadata::Metadata;

    #[test]
    fn a_category_is_what_you_say() {
        let lib = Library::in_memory().unwrap();
        for p in ["1.jpg", "2.jpg"] {
            lib.put("a", p, false, 1, 1, None, &Metadata::default(), 1)
                .unwrap();
        }
        let id = |p| lib.id_of("a", p).unwrap().unwrap();
        let (one, two) = (id("1.jpg"), id("2.jpg"));
        let a = lib.set_kind(&[one, two], Some(3)).unwrap();
        assert_eq!(a.kinds, [(one, None), (two, None)]);
        let b = lib.set_kind(&[one, two], Some(0)).unwrap();
        assert_eq!(lib.set_kind(&[one], Some(0)).unwrap(), Before::default());
        assert_eq!(
            lib.marks().unwrap().kinds,
            HashMap::from([(one, 0), (two, 0)])
        );
        lib.marks_back(&b).unwrap();
        assert_eq!(lib.marks().unwrap().kinds[&two], 3);
        let c = lib.set_kind(&[one], None).unwrap();
        assert!(!lib.marks().unwrap().kinds.contains_key(&one));
        lib.marks_back(&c).unwrap();
        assert_eq!(lib.marks().unwrap().kinds[&one], 3);
        lib.marks_back(&a).unwrap();
        assert!(lib.marks().unwrap().kinds.is_empty());
    }

    #[test]
    fn yours_count_before_the_file_s() {
        let lib = Library::in_memory().unwrap();
        let put = |p: &str, m: &Metadata| {
            lib.put("a", p, false, 1, p.len() as i64, None, m, 1)
                .unwrap();
            lib.id_of("a", p).unwrap().unwrap()
        };
        let says = Metadata {
            stars: Some(4),
            tags: vec!["Beach".into(), "Zoë".into()],
            ..Metadata::default()
        };
        let one = put("1.jpg", &says);
        let two = put("22.jpg", &Metadata::default());
        let first = lib.marks().unwrap();
        assert_eq!(first.stars, HashMap::from([(one, 4)]));
        assert_eq!(first.tags[&one], ["Beach", "Zoë"]);
        // (the first has as many already)
        let a = lib.set_stars(&[one, two], 4).unwrap();
        assert_eq!(a.stars, [(two, None)]);
        let b = lib.set_stars(&[one, two], 0).unwrap();
        assert_eq!(b.stars, [(one, None), (two, Some(4))]);
        assert!(lib.marks().unwrap().stars.is_empty());
        lib.marks_back(&b).unwrap();
        assert_eq!(
            lib.marks().unwrap().stars,
            HashMap::from([(one, 4), (two, 4)])
        );
        lib.marks_back(&a).unwrap();
        let c = lib.set_tag(&[one, two], "beach", true).unwrap();
        assert_eq!(c.tags, [(two, "beach".into(), None)]);
        assert_eq!(lib.marks().unwrap().all_tags().len(), 2);
        let d = lib.set_tag(&[one, two], "BEACH", false).unwrap();
        assert_eq!(d.tags.len(), 2);
        assert_eq!(lib.marks().unwrap().all_tags(), [("Zoë".to_string(), 1)]);
        lib.marks_back(&d).unwrap();
        lib.marks_back(&c).unwrap();
        assert_eq!(lib.marks().unwrap(), first);
    }
}
