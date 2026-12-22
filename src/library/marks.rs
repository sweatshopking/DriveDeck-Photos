// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Stars and tags: those a photo's file came with, and yours, which count before them. The files
//! themselves are never changed for it.

use std::collections::{BTreeMap, HashMap};

use rusqlite::{OptionalExtension, params};

use super::Library;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Marks {
    /// 1 to 5.
    pub stars: HashMap<i64, u8>,
    /// By name.
    pub tags: HashMap<i64, Vec<String>>,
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
}

/// What you said about a tag: its name, and whether the photo has it. None: nothing.
type Word = Option<(String, bool)>;

/// What you had said about photos before a change: None where nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    pub stars: Vec<(i64, Option<u8>)>,
    /// The tag, and what you had said about it, in the capitals it had then.
    pub tags: Vec<(i64, String, Word)>,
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
        Ok(m)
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
                if old.or(says).unwrap_or(0) == stars {
                    continue;
                }
                self.db.execute(
                    "INSERT OR REPLACE INTO yours.stars (file, stars) VALUES (?1, ?2)",
                    params![file, stars],
                )?;
                was.stars.push((item, old));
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
                let says = says.is_some_and(|s| s.lines().any(|t| same(t, tag)));
                if old.as_ref().map_or(says, |o| o.1) == on {
                    continue;
                }
                if let Some((name, _)) = &old {
                    self.no_word(file, name)?;
                }
                self.db.execute(
                    "INSERT INTO yours.tags (file, tag, has) VALUES (?1, ?2, ?3)",
                    params![file, tag, on],
                )?;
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
        })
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
