// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What only you can make: favourites, albums, and where the originals of edited photos are. No
//! scan could build it again, so it's in a file of its own beside the library, with a copy of the
//! day before. It knows photos by where they are, and by size and time where one went when
//! another app moved it.

use drivedeck_core::tr;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};

use super::Library;

/// Each step brings an older file up to date, in order; never edit one that shipped.
const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE yours.files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    UNIQUE (account, path)
);
CREATE TABLE yours.hearts (file INTEGER PRIMARY KEY);
CREATE TABLE yours.albums (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    gone INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE yours.members (
    album INTEGER NOT NULL,
    file INTEGER NOT NULL,
    PRIMARY KEY (album, file)
) WITHOUT ROWID;
-- photos edited in their place: the file with the original, in Photos' own folder
CREATE TABLE yours.originals (file INTEGER PRIMARY KEY, kept TEXT NOT NULL);
",
    "
-- people: hidden 1 is left out, 2 is someone else now. And what they look like (or don't).
CREATE TABLE yours.people (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL DEFAULT '',
    hidden INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE yours.looks (person INTEGER NOT NULL, like BLOB NOT NULL, them INTEGER NOT NULL);
",
    "
-- where a photo that doesn't say was taken, as you told
CREATE TABLE yours.taken_at (file INTEGER PRIMARY KEY, lat REAL NOT NULL, lon REAL NOT NULL);
",
    "
-- 1: the photo itself says it too
ALTER TABLE yours.taken_at ADD COLUMN in_file INTEGER NOT NULL DEFAULT 0;
",
    "
-- photos that are the same or look it, and are meant to be there
CREATE TABLE yours.no_copies (key BLOB PRIMARY KEY) WITHOUT ROWID;
",
    "
-- of photos shown as one: the one you chose to show, and those you took apart
CREATE TABLE yours.stacked (file INTEGER PRIMARY KEY, top INTEGER NOT NULL);
",
    "
-- photos only seen in the private place, and what's kept of its password
CREATE TABLE yours.private (file INTEGER PRIMARY KEY);
CREATE TABLE yours.password (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    salt BLOB NOT NULL,
    rounds INTEGER NOT NULL,
    sum BLOB NOT NULL
);
",
    "
-- stars (0: none) and tags (has 0: not this one) you gave, whatever the photo itself says
CREATE TABLE yours.stars (file INTEGER PRIMARY KEY, stars INTEGER NOT NULL);
CREATE TABLE yours.tags (
    file INTEGER NOT NULL,
    tag TEXT NOT NULL,
    has INTEGER NOT NULL,
    PRIMARY KEY (file, tag)
) WITHOUT ROWID;
",
    "
-- an album a search fills (as JSON), the album it's in (0: none), and its place in your own order
ALTER TABLE yours.albums ADD COLUMN rule TEXT;
ALTER TABLE yours.albums ADD COLUMN inside INTEGER NOT NULL DEFAULT 0;
ALTER TABLE yours.albums ADD COLUMN place INTEGER;
",
    "
-- where the photo itself said it was taken, before you said otherwise
ALTER TABLE yours.taken_at ADD COLUMN own_lat REAL;
ALTER TABLE yours.taken_at ADD COLUMN own_lon REAL;
",
    "
-- what's the same on all your computers (library/choices.rs): each choice, when it was made and on
-- which one, and how it was here when that was last compared
CREATE TABLE yours.facts (
    account TEXT NOT NULL,
    key TEXT NOT NULL,
    value TEXT,
    at INTEGER NOT NULL,
    who TEXT NOT NULL,
    local TEXT,
    PRIMARY KEY (account, key)
) WITHOUT ROWID;
ALTER TABLE yours.albums ADD COLUMN uid TEXT;
ALTER TABLE yours.people ADD COLUMN uid TEXT;
",
    "
-- photos deleted in Photos: they weren't moved, so what's yours isn't handed to one just like it
CREATE TABLE yours.deleted (file INTEGER PRIMARY KEY) WITHOUT ROWID;
",
    "
-- photos that look like receipts, and aren't: you took them out
CREATE TABLE yours.no_receipts (file INTEGER PRIMARY KEY);
",
    "
-- the category you gave (0: none), whatever it looks like
CREATE TABLE yours.kinds (file INTEGER PRIMARY KEY, kind INTEGER NOT NULL);
",
    "
-- people and pets you pointed out, where two were taken for one (library/people.rs): where in the
-- photo (as it was then), and what they're like. was: the frame that had both, and has only this
-- one since
CREATE TABLE IF NOT EXISTS yours.pointed (
    file INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,
    sure REAL NOT NULL,
    like BLOB NOT NULL,
    was_x REAL, was_y REAL, was_w REAL, was_h REAL
);
CREATE INDEX IF NOT EXISTS yours.pointed_file ON pointed (file);
-- (a test version of January 2027 had this one as its 14th step, and never the one with the categories)
CREATE TABLE IF NOT EXISTS yours.kinds (file INTEGER PRIMARY KEY, kind INTEGER NOT NULL);
",
];

/// Behind the path of a deleted photo when another one has its name now. (No file is called so.)
const ASIDE: &str = "\u{1}deleted";

/// `n`: there can be more than one, each put aside for the next.
fn aside(path: &str, n: usize) -> String {
    match n {
        0 => format!("{path}{ASIDE}"),
        n => format!("{path}{ASIDE}{n}"),
    }
}

/// Is this what's kept of a deleted photo, and not where a file is?
pub(super) fn is_aside(path: &str) -> bool {
    path.contains(ASIDE)
}

/// A photo in the private place, wherever it is or was.
pub(super) struct Private {
    pub path: String,
    /// Its size and time.
    pub like: (u64, i64),
    pub deleted: bool,
}

/// What the timeline can be narrowed to, and what an album can hold by itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rule {
    pub query: String,
    /// 1 photos, 2 videos.
    pub kind: i32,
    /// So many or more.
    pub stars: u8,
    /// One category (engine/category.rs); 0: any, `NO_CATEGORY`: those without one.
    pub category: u8,
    /// One account or added folder.
    pub only: Option<String>,
    /// (account, "Trips/North/"), and whether without its subfolders.
    pub folder: Option<(String, String)>,
    pub only_here: bool,
    pub person: Option<i64>,
}

impl Rule {
    fn to_json(&self) -> String {
        json!({
            "query": self.query, "kind": self.kind, "stars": self.stars, "only": self.only,
            "category": self.category,
            "folder": self.folder, "only_here": self.only_here, "person": self.person,
        })
        .to_string()
    }

    fn from_json(text: &str) -> Self {
        let v: Value = serde_json::from_str(text).unwrap_or_default();
        let text = |v: &Value| v.as_str().map(String::from);
        Rule {
            query: text(&v["query"]).unwrap_or_default(),
            kind: v["kind"].as_i64().unwrap_or(0).clamp(0, 2) as i32,
            stars: v["stars"].as_u64().unwrap_or(0).min(5) as u8,
            category: v["category"].as_u64().unwrap_or(0).min(255) as u8,
            only: text(&v["only"]),
            folder: text(&v["folder"][0]).zip(text(&v["folder"][1])),
            only_here: v["only_here"].as_bool().unwrap_or(false),
            person: v["person"].as_i64(),
        }
    }
}

/// Photos, each with where you said it was taken (None: nothing said).
pub type Told = Vec<(i64, Option<(f64, f64)>)>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Album {
    pub id: i64,
    pub name: String,
    /// The library's numbers of its photos.
    pub items: HashSet<i64>,
    /// What fills it, if not you.
    pub rule: Option<Rule>,
    /// The album it's in; 0: none.
    pub inside: i64,
    pub place: Option<i64>,
}

/// The file beside a library's.
pub fn beside(library: &Path) -> PathBuf {
    library.with_file_name("yours.sqlite")
}

/// Puts a damaged file aside for the copy, if there is one. True when that happened.
pub fn check(library: &Path) -> bool {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let file = beside(library);
    let copy = file.with_extension("copy.sqlite");
    if !file.exists() {
        return false;
    }
    let fine = rusqlite::Connection::open(&file)
        .and_then(|db| db.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)));
    let broken = match fine {
        Ok(s) => s != "ok",
        Err(e) => matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase)),
    };
    if broken {
        for end in ["", "-wal", "-shm"] {
            let name = |mid: &str| PathBuf::from(format!("{}{mid}{end}", file.display()));
            let _ = std::fs::rename(name(""), name(".old"));
        }
        let _ = std::fs::copy(&copy, &file);
        return true;
    }
    // (a new copy once a day)
    let day = std::time::Duration::from_secs(24 * 3600);
    let old = std::fs::metadata(&copy)
        .and_then(|m| m.modified())
        .ok()
        .is_none_or(|t| t.elapsed().is_ok_and(|e| e > day));
    if old {
        let new = file.with_extension("new.sqlite");
        let _ = std::fs::remove_file(&new);
        let made = rusqlite::Connection::open(&file)
            .and_then(|db| db.execute("VACUUM INTO ?1", [new.to_string_lossy()]));
        if made.is_ok() {
            let _ = std::fs::rename(&new, &copy);
        }
    }
    false
}

impl Library {
    /// `file`: "" for one in memory.
    pub(super) fn with_yours(self, file: &str) -> rusqlite::Result<Self> {
        let at = if file.is_empty() { ":memory:" } else { file };
        self.db.execute("ATTACH DATABASE ?1 AS yours", [at])?;
        self.db.execute_batch("PRAGMA yours.journal_mode = WAL")?;
        let done: usize = self
            .db
            .query_row("PRAGMA yours.user_version", [], |r| r.get(0))?;
        if done > MIGRATIONS.len() {
            return Err(rusqlite::Error::InvalidParameterName(tr!(
                "A newer DriveDeck Photos made your albums. Update Photos to open them."
            )));
        }
        for (i, step) in MIGRATIONS.iter().enumerate().skip(done) {
            // (the right to write from the start: it's waited for then)
            let tx = rusqlite::Transaction::new_unchecked(
                &self.db,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            // (two windows starting at once: only one does it)
            let now: usize = tx.query_row("PRAGMA yours.user_version", [], |r| r.get(0))?;
            if now > i {
                continue;
            }
            tx.execute_batch(step)?;
            tx.execute_batch(&format!("PRAGMA yours.user_version = {}", i + 1))?;
            tx.commit()?;
        }
        self.db.execute_batch(super::read::FORGET_PRIVATE)?;
        Ok(self)
    }

    /// This file's number for a photo of the library, new if it had none.
    pub(super) fn yours_id(&self, item: i64) -> rusqlite::Result<Option<i64>> {
        self.db.execute(
            "INSERT INTO yours.files (account, path, size, modified)
             SELECT account, path, size, modified FROM main.items WHERE id = ?1
             ON CONFLICT (account, path) DO UPDATE SET size = excluded.size, modified = excluded.modified",
            [item],
        )?;
        self.db
            .query_row(
                "SELECT f.id FROM yours.files f JOIN main.items i USING (account, path) WHERE i.id = ?1",
                [item],
                |r| r.get(0),
            )
            .optional()
    }

    /// All of this file as it is now, as another.
    pub fn copy_yours(&self, to: &Path) -> rusqlite::Result<()> {
        self.db
            .execute("VACUUM yours INTO ?1", [to.to_string_lossy()])
            .map(|_| ())
    }

    /// Is an account's folder really there, with its photos? (Not just where its drive would be.)
    pub fn is_there(&self, account: &str, root: &Path) -> bool {
        let some = |q: &mut rusqlite::Statement| -> rusqlite::Result<Vec<String>> {
            q.query_map([account], |r| r.get(0))?.collect()
        };
        self.db
            .prepare(
                "SELECT path FROM main.items WHERE account = ?1 AND online = 0 ORDER BY id DESC LIMIT 50",
            )
            .and_then(|mut q| some(&mut q))
            .is_ok_and(|v| v.iter().any(|p| root.join(p).is_file()))
    }

    /// The photos chosen to stand for their stack, and those that aren't to be stacked.
    pub fn stacked(&self) -> rusqlite::Result<(HashSet<i64>, HashSet<i64>)> {
        let (mut tops, mut apart) = (HashSet::new(), HashSet::new());
        let mut q = self.db.prepare(
            "SELECT i.id, s.top FROM yours.stacked s JOIN yours.files f ON f.id = s.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        for r in q.query_map([], |r| Ok((r.get(0)?, r.get::<_, bool>(1)?)))? {
            let (id, top) = r?;
            if top { &mut tops } else { &mut apart }.insert(id);
        }
        Ok((tops, apart))
    }

    /// Of these photos in one stack: `top` stands for them; None: they aren't one.
    pub fn set_stacked(&self, items: &[i64], top: Option<i64>) -> rusqlite::Result<()> {
        self.batch(|_| {
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                if top.is_none() || top == Some(item) {
                    self.db.execute(
                        "INSERT OR REPLACE INTO yours.stacked (file, top) VALUES (?1, ?2)",
                        params![file, top.is_some()],
                    )?;
                } else {
                    self.db
                        .execute("DELETE FROM yours.stacked WHERE file = ?1", [file])?;
                }
            }
            Ok(())
        })
    }

    /// The photos in the private place.
    pub fn private(&self) -> rusqlite::Result<HashSet<i64>> {
        self.db
            .prepare(
                "SELECT i.id FROM yours.private p JOIN yours.files f ON f.id = p.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path",
            )?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    /// Where they are, or were: a deleted one is still private.
    pub fn private_paths(&self) -> rusqlite::Result<HashSet<(String, String)>> {
        let mut all = self.private_ever()?;
        all.retain(|(_, p)| !is_aside(p));
        Ok(all)
    }

    /// Is what's at this path private?
    pub(super) fn is_private(&self, account: &str, path: &str) -> rusqlite::Result<bool> {
        self.db
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM yours.private p JOIN yours.files f ON f.id = p.file
                 WHERE f.account = ?1 AND f.path = ?2)",
            )?
            .query_row([account, path], |r| r.get(0))
    }

    fn private_ever(&self) -> rusqlite::Result<HashSet<(String, String)>> {
        self.db
            .prepare(
                "SELECT f.account, f.path FROM yours.private p JOIN yours.files f ON f.id = p.file",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// For the recycle bin: also those another photo has the name of now.
    pub fn private_in_bin(&self) -> rusqlite::Result<HashSet<(String, String)>> {
        let all = self.private_ever()?.into_iter();
        Ok(all
            .map(|(a, p)| match p.split_once(ASIDE) {
                Some((was, _)) => (a, was.to_string()),
                None => (a, p),
            })
            .collect())
    }

    /// Those of one account, as they were last seen. (Not a deleted one that has one just like it
    /// here for all to see: another one of those is nothing new.)
    pub(super) fn private_files(&self, account: &str) -> rusqlite::Result<Vec<Private>> {
        self.db
            .prepare(
                "SELECT f.path, COALESCE(i.size, f.size), COALESCE(i.modified, f.modified), d.file IS NOT NULL
                 FROM yours.private p JOIN yours.files f ON f.id = p.file
                 LEFT JOIN yours.deleted d ON d.file = f.id
                 LEFT JOIN main.items i ON i.account = f.account AND i.path = f.path AND d.file IS NULL
                 WHERE f.account = ?1 AND (d.file IS NULL OR NOT EXISTS (SELECT 1 FROM main.items o
                     WHERE o.account = f.account AND o.size = f.size AND o.modified = f.modified
                       AND NOT EXISTS (SELECT 1 FROM yours.files y JOIN yours.private h ON h.file = y.id
                           WHERE y.account = o.account AND y.path = o.path)))",
            )?
            .query_map([account], |r| {
                let path: String = r.get(0)?;
                Ok(Private {
                    like: (r.get(1)?, r.get(2)?),
                    deleted: r.get::<_, bool>(3)? || is_aside(&path),
                    path,
                })
            })?
            .collect()
    }

    /// Says which of them that changed.
    pub fn set_private(&self, items: &[i64], on: bool) -> rusqlite::Result<Vec<i64>> {
        let changed = self.flag("private", items, on)?;
        if !on {
            self.batch(|l| {
                for item in &changed {
                    // (nor is what was kept of it for the recycle bin when it moved)
                    l.db.prepare_cached(
                        "DELETE FROM yours.private WHERE file IN (SELECT f.id FROM yours.files f
                             JOIN yours.deleted d ON d.file = f.id JOIN main.items i
                             ON i.account = f.account AND i.size = f.size AND i.modified = f.modified
                             WHERE i.id = ?1 AND instr(f.path, ?2) > 0)",
                    )?
                    .execute(params![item, ASIDE])?;
                }
                Ok(())
            })?;
        }
        Ok(changed)
    }

    /// Makes one private in a batch that's running: it's never here without that.
    pub(super) fn hide_now(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        if let Some(item) = self.id_of(account, path)?
            && let Some(file) = self.yours_id(item)?
        {
            self.db.execute(
                "INSERT OR IGNORE INTO yours.private (file) VALUES (?1)",
                [file],
            )?;
            self.is_hidden(account, path)?;
        }
        Ok(())
    }

    /// A copy of a private photo is private too. Said by its path, before it's in the library.
    pub fn private_too(&self, account: &str, from: &str, to: &str) -> rusqlite::Result<()> {
        self.batch(|l| {
            // (an earlier copy of that name was undone: this is another one)
            l.make_way(account, to)?;
            l.db.execute(
                "INSERT INTO yours.files (account, path, size, modified)
                 SELECT f.account, ?3, 0, 0 FROM yours.files f JOIN yours.private p ON p.file = f.id
                 WHERE f.account = ?1 AND f.path = ?2 ON CONFLICT (account, path) DO NOTHING",
                [account, from, to],
            )?;
            l.db.execute(
                "INSERT OR IGNORE INTO yours.private (file) SELECT n.id FROM yours.files n
                 WHERE n.account = ?1 AND n.path = ?3 AND EXISTS (SELECT 1 FROM yours.files f
                     JOIN yours.private p ON p.file = f.id WHERE f.account = ?1 AND f.path = ?2)",
                [account, from, to],
            )?;
            Ok(())
        })
    }

    /// A deleted photo came back under another name, as there's a new one in its place: what's yours
    /// goes with it.
    /// (`like`: its size and time, to know which of several it is.)
    pub fn yours_follow(
        &self,
        account: &str,
        from: &str,
        to: &str,
        like: (i64, i64),
    ) -> rusqlite::Result<()> {
        self.batch(|l| l.back_elsewhere(account, from, to, like))
    }

    /// The same, in a batch that's running.
    pub(super) fn back_elsewhere(
        &self,
        account: &str,
        from: &str,
        to: &str,
        like: (i64, i64),
    ) -> rusqlite::Result<()> {
        let Some(kept) = self.kept_of(account, from, like)? else {
            return Ok(());
        };
        if kept != to {
            self.make_way(account, to)?;
            self.yours_moved(account, &kept, to)?;
        }
        self.db.execute(
            "DELETE FROM yours.deleted WHERE file IN
                 (SELECT id FROM yours.files WHERE account = ?1 AND path = ?2)",
            [account, to],
        )?;
        Ok(())
    }

    /// Where what's yours of a deleted photo is kept: the one just like it, else a private one, else
    /// the last one.
    fn kept_of(
        &self,
        account: &str,
        path: &str,
        like: (i64, i64),
    ) -> rusqlite::Result<Option<String>> {
        let first = aside(path, 0);
        self.db
            .prepare_cached(
                "SELECT f.path FROM yours.files f
                 WHERE f.account = ?1 AND (f.path >= ?3 AND f.path < ?3 || ':'
                     OR f.path = ?2 AND NOT EXISTS (SELECT 1 FROM main.items i
                         WHERE i.account = ?1 AND i.path = ?2))
                 ORDER BY f.size IS ?4 AND f.modified IS ?5 DESC,
                     EXISTS (SELECT 1 FROM yours.private p WHERE p.file = f.id) DESC,
                     f.path <> ?2 DESC, f.id DESC LIMIT 1",
            )?
            .query_row(params![account, path, first, like.0, like.1], |r| r.get(0))
            .optional()
    }

    pub fn password(&self) -> rusqlite::Result<Option<crate::private::Kept>> {
        self.db
            .query_row("SELECT salt, rounds, sum FROM yours.password", [], |r| {
                Ok(crate::private::Kept {
                    salt: r.get(0)?,
                    rounds: r.get(1)?,
                    sum: r.get(2)?,
                })
            })
            .optional()
    }

    pub fn set_password(&self, k: &crate::private::Kept) -> rusqlite::Result<()> {
        self.db
            .execute(
                "INSERT OR REPLACE INTO yours.password (id, salt, rounds, sum) VALUES (1, ?1, ?2, ?3)",
                params![k.salt, k.rounds, k.sum],
            )
            .map(|_| ())
    }

    /// The next one asked for is a new one.
    pub fn forget_password(&self) -> rusqlite::Result<bool> {
        Ok(self.db.execute("DELETE FROM yours.password", [])? > 0)
    }

    /// Lots of the same photo that are meant to be there.
    pub fn no_copies(&self) -> rusqlite::Result<HashSet<[u8; 32]>> {
        self.db
            .prepare("SELECT key FROM yours.no_copies")?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    pub fn set_no_copy(&self, key: &[u8; 32]) -> rusqlite::Result<()> {
        self.db
            .execute(
                "INSERT OR IGNORE INTO yours.no_copies (key) VALUES (?1)",
                [key],
            )
            .map(|_| ())
    }

    /// Shows them all again.
    pub fn forget_no_copies(&self) -> rusqlite::Result<()> {
        self.db
            .execute("DELETE FROM yours.no_copies", [])
            .map(|_| ())
    }

    /// An account has another name here from now on: what's yours goes along. The library reads its photos
    /// again.
    pub fn account_is_now(&self, was: &str, now: &str) -> rusqlite::Result<()> {
        self.forget_account(was)?;
        self.batch(|l| {
            l.db.execute("DELETE FROM main.items WHERE account = ?1", [was])?;
            // (one that both know is as the new one has it, but private stays private)
            l.db.execute(
                "INSERT OR IGNORE INTO yours.private (file) SELECT n.id FROM yours.files n
                 JOIN yours.files o ON o.path = n.path AND o.account = ?1
                 JOIN yours.private p ON p.file = o.id WHERE n.account = ?2",
                [was, now],
            )?;
            l.db.execute(
                "INSERT OR IGNORE INTO yours.hearts (file) SELECT n.id FROM yours.files n
                 JOIN yours.files o ON o.path = n.path AND o.account = ?1
                 JOIN yours.hearts p ON p.file = o.id WHERE n.account = ?2",
                [was, now],
            )?;
            l.db.execute(
                "UPDATE OR IGNORE yours.files SET account = ?2 WHERE account = ?1",
                [was, now],
            )
            .map(|_| ())
        })
    }

    pub fn hearts(&self) -> rusqlite::Result<HashSet<i64>> {
        self.db
            .prepare(
                "SELECT i.id FROM yours.hearts h JOIN yours.files f ON f.id = h.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path",
            )?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    /// Says which of them that changed.
    pub fn set_hearts(&self, items: &[i64], on: bool) -> rusqlite::Result<Vec<i64>> {
        self.flag("hearts", items, on)
            .inspect(|_| crate::online::hearts_changed())
    }

    /// `table`: one of the tables that only say which files.
    /// The same goes for the same photo in another account.
    pub(super) fn flag(&self, table: &str, items: &[i64], on: bool) -> rusqlite::Result<Vec<i64>> {
        let all = self.copies(items)?;
        let mut changed = self.flag_these(table, &all, on)?;
        if all.len() > items.len() {
            let asked: HashSet<i64> = items.iter().copied().collect();
            changed.retain(|i| asked.contains(i));
        }
        Ok(changed)
    }

    pub(super) fn flag_these(
        &self,
        table: &str,
        items: &[i64],
        on: bool,
    ) -> rusqlite::Result<Vec<i64>> {
        self.batch(|_| {
            let mut changed = Vec::new();
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                let n = self.db.execute(
                    &if on {
                        format!("INSERT OR IGNORE INTO yours.{table} (file) VALUES (?1)")
                    } else {
                        format!("DELETE FROM yours.{table} WHERE file = ?1")
                    },
                    [file],
                )?;
                if n > 0 {
                    changed.push(item);
                }
            }
            Ok(changed)
        })
    }

    /// By name.
    pub fn albums(&self) -> rusqlite::Result<Vec<Album>> {
        let mut of: HashMap<i64, HashSet<i64>> = HashMap::new();
        let mut q = self.db.prepare(
            "SELECT m.album, i.id FROM yours.members m JOIN yours.files f ON f.id = m.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        for r in q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))? {
            let (album, item): (i64, i64) = r?;
            of.entry(album).or_default().insert(item);
        }
        let mut all: Vec<Album> = self
            .db
            .prepare("SELECT id, name, rule, inside, place FROM yours.albums WHERE gone = 0")?
            .query_map([], |r| {
                Ok(Album {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    items: HashSet::new(),
                    rule: r.get::<_, Option<String>>(2)?.map(|t| Rule::from_json(&t)),
                    inside: r.get(3)?,
                    place: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for a in &mut all {
            a.items = of.remove(&a.id).unwrap_or_default();
        }
        all.sort_by_key(|a| (a.name.to_lowercase(), a.id));
        Ok(all)
    }

    pub fn new_album(&self, name: &str) -> rusqlite::Result<i64> {
        self.db
            .execute("INSERT INTO yours.albums (name) VALUES (?1)", [name])?;
        Ok(self.db.last_insert_rowid())
    }

    pub fn set_rule(&self, album: i64, rule: &Rule) -> rusqlite::Result<()> {
        self.db
            .execute(
                "UPDATE yours.albums SET rule = ?2 WHERE id = ?1",
                params![album, rule.to_json()],
            )
            .map(|_| ())
    }

    pub fn set_album_inside(&self, album: i64, inside: i64) -> rusqlite::Result<()> {
        self.db
            .execute(
                "UPDATE yours.albums SET inside = ?2, place = NULL WHERE id = ?1",
                [album, inside],
            )
            .map(|_| ())
    }

    pub fn order_albums(&self, albums: &[i64]) -> rusqlite::Result<()> {
        self.batch(|_| {
            for (place, album) in albums.iter().enumerate() {
                self.db.execute(
                    "UPDATE yours.albums SET place = ?2 WHERE id = ?1",
                    params![album, place as i64],
                )?;
            }
            Ok(())
        })
    }

    pub fn rename_album(&self, album: i64, name: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE yours.albums SET name = ?2 WHERE id = ?1",
            params![album, name],
        )?;
        Ok(())
    }

    /// Hides an album, or brings it back. (It's never really deleted: it takes no room.)
    pub fn set_album_gone(&self, album: i64, gone: bool) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE yours.albums SET gone = ?2 WHERE id = ?1",
            params![album, gone],
        )?;
        Ok(())
    }

    /// Puts photos in an album or takes them out. Says which of them that changed.
    pub fn set_in_album(
        &self,
        album: i64,
        items: &[i64],
        in_it: bool,
    ) -> rusqlite::Result<Vec<i64>> {
        self.batch(|_| {
            let mut changed = Vec::new();
            for &item in items {
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                let n = self.db.execute(
                    if in_it {
                        "INSERT OR IGNORE INTO yours.members (album, file) VALUES (?1, ?2)"
                    } else {
                        "DELETE FROM yours.members WHERE album = ?1 AND file = ?2"
                    },
                    [album, file],
                )?;
                if n > 0 {
                    changed.push(item);
                }
            }
            Ok(changed)
        })
    }

    /// The file with the original of a photo that was edited in its place.
    pub fn original(&self, item: i64) -> rusqlite::Result<Option<String>> {
        self.db
            .query_row(
                "SELECT o.kept FROM yours.originals o JOIN yours.files f ON f.id = o.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path WHERE i.id = ?1",
                [item],
                |r| r.get(0),
            )
            .optional()
    }

    /// Which photos were edited in their place.
    pub fn edited(&self) -> rusqlite::Result<HashSet<i64>> {
        self.db
            .prepare(
                "SELECT i.id FROM yours.originals o JOIN yours.files f ON f.id = o.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path",
            )?
            .query_map([], |r| r.get(0))?
            .collect()
    }

    /// Notes it, or with None that the photo is the original again.
    pub fn set_original(&self, item: i64, kept: Option<&str>) -> rusqlite::Result<()> {
        let Some(file) = self.yours_id(item)? else {
            return Ok(());
        };
        match kept {
            Some(k) => self.db.execute(
                "INSERT OR REPLACE INTO yours.originals (file, kept) VALUES (?1, ?2)",
                params![file, k],
            )?,
            None => self
                .db
                .execute("DELETE FROM yours.originals WHERE file = ?1", [file])?,
        };
        Ok(())
    }

    /// Where you said a photo was taken. None: you didn't, or it says so itself.
    pub fn told_place(&self, item: i64) -> rusqlite::Result<Option<(f64, f64)>> {
        self.db
            .query_row(
                "SELECT t.lat, t.lon FROM yours.taken_at t JOIN yours.files f ON f.id = t.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path
                 WHERE i.id = ?1 AND ABS(i.latitude - t.lat) < 1e-5 AND ABS(i.longitude - t.lon) < 1e-5",
                [item],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Where the photo itself said it was taken, before you said otherwise.
    pub fn own_place(&self, item: i64) -> rusqlite::Result<Option<(f64, f64)>> {
        self.db
            .query_row(
                "SELECT t.own_lat, t.own_lon FROM yours.taken_at t JOIN yours.files f ON f.id = t.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path WHERE i.id = ?1",
                [item],
                |r| Ok(r.get::<_, Option<f64>>(0)?.zip(r.get(1)?)),
            )
            .optional()
            .map(Option::flatten)
    }

    /// Whether the place you told is in the photo itself.
    pub fn place_in_file(&self, item: i64) -> rusqlite::Result<bool> {
        // (only looks: a photo that's opened leaves nothing behind)
        self.db
            .query_row(
                "SELECT t.in_file FROM yours.taken_at t JOIN yours.files f ON f.id = t.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path WHERE i.id = ?1",
                [item],
                |r| r.get(0),
            )
            .optional()
            .map(|v| v.unwrap_or(false))
    }

    pub fn set_place_in_file(&self, item: i64, is: bool) -> rusqlite::Result<()> {
        if let Some(file) = self.yours_id(item)? {
            self.db.execute(
                "UPDATE yours.taken_at SET in_file = ?2 WHERE file = ?1",
                params![file, is],
            )?;
        }
        Ok(())
    }

    /// Notes where photos were taken, or, with None, takes that back: then it's what the photo said
    /// itself, if it did. The changed ones, with what was noted before.
    pub fn tell_places(&self, items: &[(i64, Option<(f64, f64)>)]) -> rusqlite::Result<Told> {
        self.batch(|_| {
            let mut changed = Vec::new();
            for &(item, at) in items {
                let before = self.told_place(item)?;
                let now: Option<Option<(f64, f64)>> = self
                    .db
                    .query_row(
                        "SELECT latitude, longitude FROM main.items WHERE id = ?1",
                        [item],
                        |r| Ok(r.get::<_, Option<f64>>(0)?.zip(r.get(1)?)),
                    )
                    .optional()?;
                let Some(now) = now else { continue };
                // (written in a photo, a place is rounded a little)
                let near = |a: (f64, f64), b: (f64, f64)| {
                    (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
                };
                let says_it = match (now, at) {
                    (Some(now), Some(at)) => near(now, at),
                    (now, at) => now == at,
                };
                if before == at || (before.is_none() && says_it) {
                    continue;
                }
                // (what the photo says itself: there now, or noted when it was first told otherwise)
                let own = match before {
                    None => now,
                    Some(_) => self.own_place(item)?,
                };
                let Some(file) = self.yours_id(item)? else {
                    continue;
                };
                match at {
                    Some((lat, lon)) => self.db.execute(
                        "INSERT OR REPLACE INTO yours.taken_at (file, lat, lon, own_lat, own_lon)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        params![file, lat, lon, own.map(|o| o.0), own.map(|o| o.1)],
                    )?,
                    None => self
                        .db
                        .execute("DELETE FROM yours.taken_at WHERE file = ?1", [file])?,
                };
                let is = at.or(own);
                self.db.execute(
                    "UPDATE main.items SET latitude = ?2, longitude = ?3 WHERE id = ?1",
                    params![item, is.map(|a| a.0), is.map(|a| a.1)],
                )?;
                changed.push((item, before));
            }
            Ok(changed)
        })
    }

    /// What you told is put back in the library: a scan reads the files, which don't say it, or
    /// still say what you said is wrong.
    pub(super) fn places_again(&self, account: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE main.items SET (latitude, longitude) = (SELECT t.lat, t.lon FROM yours.taken_at t
                 JOIN yours.files f ON f.id = t.file
                 WHERE f.account = main.items.account AND f.path = main.items.path)
             WHERE account = ?1 AND path IN (SELECT f.path FROM yours.files f
                 JOIN yours.taken_at t ON t.file = f.id WHERE f.account = ?1
                 AND (main.items.latitude IS NULL OR (ABS(main.items.latitude - t.own_lat) < 1e-5
                      AND ABS(main.items.longitude - t.own_lon) < 1e-5)))",
            [account],
        )?;
        Ok(())
    }

    /// A photo is somewhere else now.
    pub(super) fn yours_moved(&self, account: &str, from: &str, to: &str) -> rusqlite::Result<()> {
        self.private_moved(account, from, to)?;
        // (what was known of a photo that used to be there isn't true of this one)
        self.db.execute(
            "DELETE FROM yours.files WHERE account = ?1 AND path = ?3
             AND EXISTS (SELECT 1 FROM yours.files WHERE account = ?1 AND path = ?2)",
            params![account, from, to],
        )?;
        self.db.execute(
            "UPDATE yours.files SET path = ?3 WHERE account = ?1 AND path = ?2",
            params![account, from, to],
        )?;
        Ok(())
    }

    /// Its size and time as the library has them: it may have been edited since they were noted.
    pub fn as_it_is(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE yours.files SET (size, modified) = (SELECT size, modified FROM main.items
                 WHERE account = ?1 AND path = ?2)
             WHERE account = ?1 AND path = ?2
                 AND EXISTS (SELECT 1 FROM main.items WHERE account = ?1 AND path = ?2)",
            [account, path],
        )?;
        Ok(())
    }

    /// Deleted in Photos (so not moved): out of the library, and what's yours waits for its return.
    pub fn deleted(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.as_it_is(account, path)?;
        self.db.execute(
            "INSERT OR IGNORE INTO yours.deleted (file)
             SELECT id FROM yours.files WHERE account = ?1 AND path = ?2",
            [account, path],
        )?;
        self.hold_until_gone(account, path)?;
        self.db.execute(
            "DELETE FROM main.items WHERE account = ?1 AND path = ?2",
            [account, path],
        )?;
        Ok(())
    }

    /// A deleted one was brought back where it was: it's that one, whatever its file says now.
    pub fn returned(&self, account: &str, path: &str, like: (i64, i64)) -> rusqlite::Result<()> {
        self.batch(|l| {
            if let Some(kept) = l.kept_of(account, path, like)?
                && kept != path
            {
                l.make_way(account, path)?;
                l.db.execute(
                    "UPDATE yours.files SET path = ?3 WHERE account = ?1 AND path = ?2",
                    [account, &kept, path],
                )?;
            }
            l.db.execute(
                "DELETE FROM yours.deleted WHERE file IN
                     (SELECT id FROM yours.files WHERE account = ?1 AND path = ?2)",
                [account, path],
            )?;
            Ok(())
        })
    }

    fn has_yours(&self, account: &str, path: &str) -> rusqlite::Result<bool> {
        self.db
            .prepare_cached("SELECT 1 FROM yours.files WHERE account = ?1 AND path = ?2")?
            .exists([account, path])
    }

    /// Another photo comes to this path: what's yours of the one that was there isn't about it. Of a
    /// deleted one it's put aside, for when it's brought back; of a private one always, as the bin
    /// mustn't show it, wherever it was deleted.
    pub(super) fn make_way(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        let keep = self
            .db
            .prepare(
                "SELECT 1 FROM yours.files f WHERE f.account = ?1 AND f.path = ?2
                 AND (EXISTS (SELECT 1 FROM yours.deleted d WHERE d.file = f.id)
                     OR EXISTS (SELECT 1 FROM yours.private p WHERE p.file = f.id))",
            )?
            .exists([account, path])?;
        if keep {
            let to = self.free_aside(account, path)?;
            self.private_moved(account, path, &to)?;
            self.db.execute(
                "UPDATE yours.files SET path = ?3 WHERE account = ?1 AND path = ?2",
                [account, path, &to],
            )?;
        } else {
            self.db.execute(
                "DELETE FROM yours.files WHERE account = ?1 AND path = ?2",
                [account, path],
            )?;
        }
        Ok(())
    }

    /// The one there may have been a second one, and the first one deleted by another app: it stays
    /// private in the recycle bin.
    fn was_private(&self, account: &str, from: &str, to: &str) -> rusqlite::Result<()> {
        let was = self.free_aside(account, from)?;
        self.db.execute(
            "INSERT INTO yours.files (account, path, size, modified)
             SELECT account, ?3, size, modified FROM yours.files WHERE account = ?1 AND path = ?2",
            [account, to, &was],
        )?;
        for t in ["private", "deleted"] {
            self.db.execute(
                &format!(
                    "INSERT INTO yours.{t} (file)
                     SELECT id FROM yours.files WHERE account = ?1 AND path = ?2"
                ),
                [account, &was],
            )?;
        }
        Ok(())
    }

    /// Where what's yours of a photo is put aside.
    fn free_aside(&self, account: &str, path: &str) -> rusqlite::Result<String> {
        let mut n = 0;
        while self.has_yours(account, &aside(path, n))? {
            n += 1;
        }
        Ok(aside(path, n))
    }

    /// There's a file again where one was deleted: that one, or another one of the same name.
    pub(super) fn back_or_new(&self, account: &str) -> rusqlite::Result<()> {
        let there: Vec<(i64, String, bool)> = self
            .db
            .prepare(
                "SELECT f.id, f.path, i.size = f.size AND i.modified = f.modified
                 FROM yours.deleted d JOIN yours.files f ON f.id = d.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path
                 WHERE f.account = ?1",
            )?
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (file, path, same) in there {
            if same {
                (self.db).execute("DELETE FROM yours.deleted WHERE file = ?1", [file])?;
            } else {
                self.make_way(account, &path)?;
            }
        }
        Ok(())
    }

    /// The places you told that aren't in the files themselves: only Photos knows them.
    pub fn told_here(&self) -> rusqlite::Result<HashMap<i64, (f64, f64)>> {
        self.db
            .prepare(
                "SELECT i.id, t.lat, t.lon FROM yours.taken_at t JOIN yours.files f ON f.id = t.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path WHERE t.in_file = 0",
            )?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect()
    }

    /// After a scan: photos that were moved or renamed outside Photos are found again, when just
    /// one other file has the same size and time. (Also a private one's new place that was hidden
    /// before anything was sure.) Says how many.
    pub fn follow(&self, account: &str) -> rusqlite::Result<usize> {
        let nothing_else = [
            "hearts",
            "members",
            "originals",
            "taken_at",
            "stacked",
            "stars",
            "tags",
            "kinds",
            "deleted",
            "pointed",
        ]
        .map(|t| format!("y.id NOT IN (SELECT file FROM yours.{t})"))
        .join(" AND ");
        self.batch(|_| {
            self.back_or_new(account)?;
            self.db.execute(
                "UPDATE yours.files SET (size, modified) = (SELECT i.size, i.modified FROM main.items i
                     WHERE i.account = yours.files.account AND i.path = yours.files.path)
                 WHERE account = ?1 AND EXISTS (SELECT 1 FROM main.items i
                     WHERE i.account = yours.files.account AND i.path = yours.files.path
                     AND (i.size != yours.files.size OR i.modified != yours.files.modified))",
                [account],
            )?;
            let lost: Vec<(String, String, u64, bool)> = self
                .db
                .prepare(&format!(
                    "SELECT f.path, MIN(i.path), COUNT(*), MAX(y.id IS NOT NULL) FROM yours.files f
                     JOIN main.items i ON i.account = f.account AND i.size = f.size AND i.modified = f.modified
                     LEFT JOIN yours.files y ON y.account = i.account AND y.path = i.path
                     WHERE f.account = ?1 AND f.id NOT IN (SELECT file FROM yours.deleted)
                       AND NOT EXISTS (SELECT 1 FROM main.items x WHERE x.account = f.account AND x.path = f.path)
                       AND (y.id IS NULL OR (f.id IN (SELECT file FROM yours.private)
                           AND y.id IN (SELECT file FROM yours.private) AND {nothing_else}))
                     GROUP BY f.id"
                ))?
                .query_map([account], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            let mut n = 0;
            for (from, to, _, hidden) in lost.iter().filter(|l| l.2 == 1) {
                // (two lost ones that look the same: neither is guessed)
                if lost.iter().filter(|l| l.1 == *to).count() == 1 {
                    self.yours_moved(account, from, to)?;
                    if *hidden {
                        self.was_private(account, from, to)?;
                    }
                    n += 1;
                }
            }
            self.places_again(account)?;
            Ok(n)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::metadata::Metadata;

    fn put(lib: &Library, path: &str, size: u64) -> i64 {
        lib.put("a", path, false, size, 7, None, &Metadata::default(), 1)
            .unwrap();
        lib.id_of("a", path).unwrap().unwrap()
    }

    /// Libraries of 0.1.1, of 0.1.2, and of the test version that had the 15th step as its 14th.
    #[test]
    fn libraries_of_earlier_versions_open_with_all_that_s_in_them() {
        let pointed = MIGRATIONS[14];
        let cases = [
            (19, MIGRATIONS[..13].to_vec()),
            (20, MIGRATIONS[..14].to_vec()),
            (19, [&MIGRATIONS[..13], &[pointed]].concat()),
        ];
        for (n, (library, yours)) in cases.into_iter().enumerate() {
            let d = tempfile::tempdir().unwrap();
            let file = d.path().join("library.db");
            let db = rusqlite::Connection::open(&file).unwrap();
            db.execute("ATTACH ?1 AS yours", [beside(&file).to_string_lossy()])
                .unwrap();
            for m in &super::super::MIGRATIONS[..library] {
                db.execute_batch(m).unwrap();
            }
            for m in &yours {
                db.execute_batch(m).unwrap();
            }
            if n == 2 {
                // (as it was there)
                db.execute_batch("DROP TABLE yours.kinds").unwrap();
            }
            db.execute_batch(&format!(
                "PRAGMA main.user_version = {library}; PRAGMA yours.user_version = {};
                 INSERT INTO items (id, account, path, size, modified, meta_version) VALUES (7, 'a', 'x.jpg', 5, 6, 1);
                 INSERT INTO yours.files (id, account, path, size, modified) VALUES (3, 'a', 'x.jpg', 5, 6);
                 INSERT INTO yours.hearts SELECT 3; INSERT INTO yours.stars (file, stars) VALUES (3, 4);
                 INSERT INTO yours.tags (file, tag, has) VALUES (3, 'sea', 1);",
                yours.len()
            ))
            .unwrap();
            if n == 1 {
                db.execute_batch("INSERT INTO yours.kinds VALUES (3, 2)")
                    .unwrap();
            }
            if n == 2 {
                db.execute_batch(
                    "INSERT INTO yours.pointed (file, modified, kind, x, y, w, h, sure, like)
                     VALUES (3, 6, 0, 0.1, 0.1, 0.2, 0.2, 1, x'00')",
                )
                .unwrap();
            }
            drop(db);
            // (the second time there's nothing left to do)
            for _ in 0..2 {
                let lib = Library::open(&file).unwrap();
                let m = lib.marks().unwrap();
                assert!(lib.hearts().unwrap().contains(&7), "{n}");
                assert_eq!((m.stars[&7], m.tags[&7].join(" ")), (4, "sea".into()));
                assert_eq!(m.kinds.get(&7), (n == 1).then_some(&2));
                let count = |t: &str| -> i64 {
                    let sql = format!("SELECT COUNT(*) FROM yours.{t}");
                    lib.db.query_row(&sql, [], |r| r.get(0)).unwrap()
                };
                assert_eq!(count("pointed"), i64::from(n == 2));
                let v = |of: &str| -> i64 {
                    let sql = format!("PRAGMA {of}.user_version");
                    lib.db.query_row(&sql, [], |r| r.get(0)).unwrap()
                };
                assert_eq!((v("main"), v("yours")), (20, 15));
            }
        }
    }

    #[test]
    fn private_photos_stay_private_when_they_move() {
        let lib = Library::in_memory().unwrap();
        let k = crate::private::Kept {
            salt: vec![1; 16],
            rounds: 2,
            sum: vec![3; 32],
        };
        assert_eq!(lib.password().unwrap(), None);
        lib.set_password(&k).unwrap();
        assert_eq!(lib.password().unwrap(), Some(k));
        lib.db
            .execute_batch(
                "INSERT INTO yours.files (account, path, size, modified) VALUES ('a', 'x.jpg', 5, 6);
                 INSERT INTO yours.private SELECT id FROM yours.files",
            )
            .unwrap();
        // (not in the library any more: still private, for the recycle bin)
        assert!(lib.private().unwrap().is_empty());
        let there = ("a".to_string(), "x.jpg".to_string());
        assert!(lib.private_paths().unwrap().contains(&there));
        assert!(lib.forget_password().unwrap() && !lib.forget_password().unwrap());
        assert!(lib.private_paths().unwrap().contains(&there));
    }

    #[test]
    fn the_second_copy_of_a_private_photo_is_private_too() {
        let lib = Library::in_memory().unwrap();
        let one = put(&lib, "1.jpg", 1);
        lib.set_private(&[one], true).unwrap();
        for size in [5, 6] {
            lib.private_too("a", "1.jpg", "1 (edited).jpg").unwrap();
            let copy = put(&lib, "1 (edited).jpg", size);
            lib.follow("a").unwrap();
            assert!(lib.private().unwrap().contains(&copy));
            lib.deleted("a", "1 (edited).jpg").unwrap();
        }
    }

    #[test]
    fn every_private_photo_of_one_name_is_remembered() {
        let lib = Library::in_memory().unwrap();
        let there = ("a".to_string(), "1.jpg".to_string());
        // (deleted on the website: only its item goes)
        for size in [1, 2] {
            let id = put(&lib, "1.jpg", size);
            lib.set_private(&[id], true).unwrap();
            lib.forget("a", "1.jpg").unwrap();
            put(&lib, "2.jpg", 9);
            lib.moved("a", "2.jpg", "1.jpg").unwrap();
            assert!(lib.private().unwrap().is_empty());
            assert!(lib.private_in_bin().unwrap().contains(&there));
            lib.deleted("a", "1.jpg").unwrap();
        }
        // each is itself again, whichever comes back first
        lib.returned("a", "1.jpg", (1, 7)).unwrap();
        let one = put(&lib, "1.jpg", 1);
        lib.yours_follow("a", "1.jpg", "1 (2).jpg", (2, 7)).unwrap();
        let two = put(&lib, "1 (2).jpg", 2);
        lib.follow("a").unwrap();
        assert_eq!(lib.private().unwrap(), HashSet::from([one, two]));
    }

    #[test]
    fn a_deleted_photo_hands_nothing_to_another_one() {
        let lib = Library::in_memory().unwrap();
        let (one, copy) = (put(&lib, "1.jpg", 1), put(&lib, "x/copy.jpg", 1));
        lib.set_private(&[one], true).unwrap();
        lib.deleted("a", "1.jpg").unwrap();
        assert_eq!(lib.follow("a").unwrap(), 0);
        assert!(!lib.private().unwrap().contains(&copy));
        let back = put(&lib, "1.jpg", 1);
        assert_eq!(lib.private().unwrap(), HashSet::from([back]));
        // (back, and moved by another app this time)
        lib.follow("a").unwrap();
        lib.forget("a", "1.jpg").unwrap();
        lib.forget("a", "x/copy.jpg").unwrap();
        let moved = put(&lib, "y/1.jpg", 1);
        assert_eq!(lib.follow("a").unwrap(), 1);
        assert_eq!(lib.private().unwrap(), HashSet::from([moved]));
        // (the camera starts counting again: another one of that name)
        lib.set_hearts(&[moved], true).unwrap();
        lib.deleted("a", "y/1.jpg").unwrap();
        let other = put(&lib, "y/1.jpg", 5);
        lib.follow("a").unwrap();
        assert!(lib.private().unwrap().is_empty() && lib.hearts().unwrap().is_empty());
        let there = ("a".to_string(), "y/1.jpg".to_string());
        assert!(!lib.private_paths().unwrap().contains(&there));
        assert!(lib.private_in_bin().unwrap().contains(&there));
        // (the first one is brought back, beside it)
        lib.yours_follow("a", "y/1.jpg", "y/1 (2).jpg", (1, 7))
            .unwrap();
        let first = put(&lib, "y/1 (2).jpg", 1);
        lib.follow("a").unwrap();
        assert_eq!(lib.private().unwrap(), HashSet::from([first]));
        assert_eq!(lib.hearts().unwrap(), HashSet::from([first]));
        // (or in its place again)
        lib.deleted("a", "y/1 (2).jpg").unwrap();
        put(&lib, "y/1 (2).jpg", 6);
        lib.follow("a").unwrap();
        lib.deleted("a", "y/1 (2).jpg").unwrap();
        lib.returned("a", "y/1 (2).jpg", (1, 7)).unwrap();
        let first = put(&lib, "y/1 (2).jpg", 1);
        lib.follow("a").unwrap();
        assert_eq!(lib.private().unwrap(), HashSet::from([first]));
        lib.deleted("a", "y/1 (2).jpg").unwrap();
        lib.set_hearts(&[other], false).unwrap();
        lib.deleted("a", "y/1.jpg").unwrap();
        // (another one takes the place of one that's gone: it's just itself)
        put(&lib, "2.jpg", 2);
        lib.moved("a", "2.jpg", "y/1.jpg").unwrap();
        assert!(lib.private().unwrap().is_empty());
        lib.moved("a", "2.jpg", "y/1.jpg").unwrap();
        let hearted = lib.id_of("a", "y/1.jpg").unwrap().unwrap();
        lib.set_hearts(&[hearted], true).unwrap();
        lib.moved("a", "2.jpg", "y/1.jpg").unwrap();
        assert_eq!(lib.hearts().unwrap().len(), 1, "said twice: still its own");
    }

    #[test]
    fn whats_yours_goes_to_the_new_place_of_a_private_photo_that_was_hidden_first() {
        let lib = Library::in_memory().unwrap();
        let one = put(&lib, "1.jpg", 1);
        lib.set_private(&[one], true).unwrap();
        lib.set_hearts(&[one], true).unwrap();
        lib.forget("a", "1.jpg").unwrap();
        let new = put(&lib, "x/1.jpg", 1);
        lib.hide_now("a", "x/1.jpg").unwrap();
        assert_eq!(lib.follow("a").unwrap(), 1);
        assert_eq!(lib.private().unwrap(), HashSet::from([new]));
        assert_eq!(lib.hearts().unwrap(), HashSet::from([new]));
        assert_eq!(lib.follow("a").unwrap(), 0, "once");
        // (it may have been a second one: the bin says nothing of the first)
        let there = |p: &str| ("a".to_string(), p.to_string());
        assert!(lib.private_in_bin().unwrap().contains(&there("1.jpg")));
        assert!(!lib.private_paths().unwrap().contains(&there("1.jpg")));
        // shown again: that's all forgotten
        lib.set_private(&[new], false).unwrap();
        assert!(lib.private_in_bin().unwrap().is_empty());
        // one with something of its own keeps it
        let two = put(&lib, "2.jpg", 2);
        let copy = put(&lib, "2 (2).jpg", 2);
        lib.set_private(&[two, copy], true).unwrap();
        lib.set_hearts(&[two], true).unwrap();
        lib.set_stars(&[copy], 3).unwrap();
        lib.forget("a", "2.jpg").unwrap();
        assert_eq!(lib.follow("a").unwrap(), 0);
        assert!(!lib.hearts().unwrap().contains(&copy));
    }

    #[test]
    fn a_private_photo_that_moves_is_told_as_it_was_last() {
        let lib = Library::in_memory().unwrap();
        let one = put(&lib, "1.jpg", 1);
        lib.set_private(&[one], true).unwrap();
        // (edited, and no scan since)
        put(&lib, "1.jpg", 5);
        lib.moved("a", "1.jpg", "2.jpg").unwrap();
        let size: i64 = lib
            .db
            .query_row("SELECT size FROM yours.files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(size, 5);
    }

    #[test]
    fn looking_at_a_photo_writes_nothing() {
        let lib = Library::in_memory().unwrap();
        let m = crate::engine::metadata::Metadata::default();
        lib.put("a", "1.jpg", false, 1, 1, None, &m, 1).unwrap();
        let id = lib.timeline().unwrap()[0].id;
        assert!(!lib.place_in_file(id).unwrap());
        assert!(lib.told_place(id).unwrap().is_none() && lib.original(id).unwrap().is_none());
        let n: i64 = (lib.db)
            .query_row("SELECT COUNT(*) FROM yours.files", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn a_place_you_told_stays_and_the_files_own_comes_back() {
        let lib = Library::in_memory().unwrap();
        let (one, own) = (put(&lib, "1.jpg", 1), put(&lib, "own.jpg", 2));
        let says = Metadata {
            latitude: Some(1.0),
            longitude: Some(2.0),
            ..Metadata::default()
        };
        lib.put("a", "own.jpg", false, 2, 7, None, &says, 1)
            .unwrap();
        let (c, d) = (Some((47.6, -122.4)), Some((51.5, -0.1)));
        let done = lib.tell_places(&[(one, c), (own, c), (99, c)]).unwrap();
        assert_eq!(done, [(one, None), (own, None)]);
        assert_eq!(lib.coordinates().unwrap()[&own], (47.6, -122.4));
        // (read again, and the file still says the wrong one: yours counts)
        lib.put("a", "own.jpg", false, 2, 7, None, &says, 1)
            .unwrap();
        lib.follow("a").unwrap();
        assert_eq!(lib.told_place(own).unwrap(), c);
        // (changed twice: what the photo said is still known, and comes back)
        lib.tell_places(&[(own, d)]).unwrap();
        assert_eq!(lib.own_place(own).unwrap(), Some((1.0, 2.0)));
        lib.tell_places(&[(own, None)]).unwrap();
        assert_eq!(lib.coordinates().unwrap()[&own], (1.0, 2.0));
        assert_eq!(
            (lib.told_place(one).unwrap(), lib.told_place(own).unwrap()),
            (c, None)
        );
        // (the file is read again, and moved by another app)
        lib.forget("a", "1.jpg").unwrap();
        let one = put(&lib, "x/1.jpg", 1);
        assert!(!lib.coordinates().unwrap().contains_key(&one));
        lib.follow("a").unwrap();
        assert_eq!(lib.coordinates().unwrap()[&one], (47.6, -122.4));
        // (changed, and back step by step)
        let was = lib.tell_places(&[(one, d)]).unwrap();
        assert_eq!(was, [(one, c)]);
        lib.tell_places(&was).unwrap();
        assert_eq!(lib.told_place(one).unwrap(), c);
        lib.tell_places(&[(one, None)]).unwrap();
        lib.follow("a").unwrap();
        assert!(!lib.coordinates().unwrap().contains_key(&one));
        // (the file says it itself now: that's what counts)
        lib.tell_places(&[(one, c)]).unwrap();
        lib.put("a", "x/1.jpg", false, 1, 8, None, &says, 1)
            .unwrap();
        lib.follow("a").unwrap();
        assert_eq!(lib.coordinates().unwrap()[&one], (1.0, 2.0));
        assert_eq!(lib.told_place(one).unwrap(), None);
    }

    #[test]
    fn an_album_keeps_what_fills_it_and_where_it_is() {
        let lib = Library::in_memory().unwrap();
        let (a, b) = (lib.new_album("A").unwrap(), lib.new_album("B").unwrap());
        let rule = Rule {
            query: "“dog” on\na beach".into(),
            kind: 2,
            stars: 4,
            category: 3,
            only: Some("a".into()),
            folder: Some(("a".into(), "Trips/".into())),
            only_here: true,
            person: Some(3),
        };
        lib.set_rule(b, &rule).unwrap();
        lib.set_album_inside(b, a).unwrap();
        lib.order_albums(&[b, a]).unwrap();
        let all = lib.albums().unwrap();
        assert_eq!((all[0].place, &all[0].rule), (Some(1), &None));
        assert_eq!((all[1].place, all[1].inside), (Some(0), a));
        assert_eq!(all[1].rule.as_ref(), Some(&rule));
        assert_eq!(Rule::from_json(&Rule::default().to_json()), Rule::default());
        assert_eq!(Rule::from_json("not json"), Rule::default());
    }

    #[test]
    fn favourites_and_albums_go_along_with_their_photos() {
        let lib = Library::in_memory().unwrap();
        let (one, two) = (put(&lib, "x/1.jpg", 1), put(&lib, "x/2.jpg", 2));
        assert_eq!(lib.set_hearts(&[one, two, 99], true).unwrap(), [one, two]);
        assert_eq!(lib.set_hearts(&[one], true).unwrap(), [] as [i64; 0]);
        assert_eq!(lib.set_hearts(&[two], false).unwrap(), [two]);
        let album = lib.new_album("Trip").unwrap();
        lib.set_in_album(album, &[one, two], true).unwrap();
        lib.moved("a", "x/1.jpg", "y/1.jpg").unwrap();
        assert_eq!(lib.hearts().unwrap(), HashSet::from([one]));
        // moved by another app: a new photo for the library
        lib.forget("a", "y/1.jpg").unwrap();
        assert_eq!(lib.albums().unwrap()[0].items, HashSet::from([two]));
        let new = put(&lib, "z/renamed.jpg", 1);
        assert_eq!(lib.follow("a").unwrap(), 1);
        assert_eq!(lib.hearts().unwrap(), HashSet::from([new]));
        assert_eq!(lib.albums().unwrap()[0].items, HashSet::from([new, two]));
        // gone, and two that could be it: not guessed
        lib.forget("a", "z/renamed.jpg").unwrap();
        put(&lib, "p.jpg", 1);
        put(&lib, "q.jpg", 1);
        assert_eq!(lib.follow("a").unwrap(), 0);
        assert!(lib.hearts().unwrap().is_empty());
        // back from the trash: still a favourite
        let back = put(&lib, "z/renamed.jpg", 1);
        assert_eq!(lib.hearts().unwrap(), HashSet::from([back]));
        lib.set_album_gone(album, true).unwrap();
        assert!(lib.albums().unwrap().is_empty());
        lib.set_album_gone(album, false).unwrap();
        assert_eq!(lib.albums().unwrap()[0].items.len(), 2);
    }

    #[test]
    fn they_outlive_a_damaged_library_and_damage_of_their_own() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("library.sqlite");
        {
            let lib = Library::open(&file).unwrap();
            let one = put(&lib, "1.jpg", 1);
            lib.set_hearts(&[one], true).unwrap();
        }
        assert!(!check(&file), "fine, and copied");
        std::fs::write(&file, "not a library at all, sorry about that").unwrap();
        let (lib, renewed) = Library::open_or_renew(&file);
        let lib = lib.unwrap();
        assert!(renewed);
        put(&lib, "1.jpg", 1);
        assert_eq!(lib.hearts().unwrap().len(), 1);
        drop(lib);
        std::fs::write(beside(&file), "damaged damaged damaged damaged").unwrap();
        assert!(check(&file));
        assert_eq!(Library::open(&file).unwrap().hearts().unwrap().len(), 1);
    }
}
