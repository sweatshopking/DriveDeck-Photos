// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What was found in the photos, for your other computers: faces, what's in them, and what tells
//! duplicates apart. Written as parts, small databases that are only ever made whole and by one
//! computer, into the account's own folder. The others read them and take in what's about the very
//! same files. The library itself is never shared: two computers writing in one file lose things.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags, OptionalExtension, params};

use super::Library;
use crate::engine::{content, faces};

/// The parts' own version: another one is left alone.
const FORMAT: i64 = 1;
pub const ENDING: &str = "ddpresults";
/// How many photos go in one part.
const MOST: usize = 4000;
/// A part with fewer goes into the next one: a few new photos now and then don't leave a file each.
const FEW: i64 = 500;
/// Kinds of results.
const FACES: i64 = 1;
const SEEN: i64 = 2;
const COMPARED: i64 = 3;

fn version(kind: i64) -> u32 {
    match kind {
        FACES => faces::VERSION,
        SEEN => content::VERSION,
        _ => 0,
    }
}

const PART: &str = "
CREATE TABLE photos (id INTEGER PRIMARY KEY, path TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER NOT NULL);
CREATE TABLE faced (photo INTEGER PRIMARY KEY, version INTEGER NOT NULL);
CREATE TABLE faces (photo INTEGER NOT NULL, x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,
    sure REAL NOT NULL, like BLOB NOT NULL, kind INTEGER NOT NULL);
CREATE INDEX faces_photo ON faces (photo);
CREATE TABLE seen (photo INTEGER PRIMARY KEY, version INTEGER NOT NULL, row BLOB NOT NULL);
CREATE TABLE compared (photo INTEGER PRIMARY KEY, sum BLOB, look BLOB);
PRAGMA user_version = 1;
";

/// An account whose results are shared.
pub struct Shared<'a> {
    pub account: &'a str,
    /// Its folder on this computer.
    pub root: &'a Path,
    /// Where the parts are, in that folder.
    pub parts: &'a Path,
    /// This computer's name for its own parts.
    pub me: &'a str,
    /// The folders that are left out.
    pub out: &'a [String],
    pub faces: bool,
    pub seen: bool,
}

type Any = Box<dyn std::error::Error + Send + Sync>;

impl Shared<'_> {
    /// What this computer's parts of this account begin with. (Another account has parts too.)
    fn tag(&self) -> String {
        use sha2::Digest;
        let sum = sha2::Sha256::digest(self.account);
        let of: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
        format!("{}-{of}-", self.me)
    }

    fn all(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(self.parts)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == ENDING))
            .collect();
        v.sort();
        v
    }

    fn is_mine(&self, part: &Path) -> bool {
        name(part)
            .strip_prefix(self.me)
            .is_some_and(|r| r.starts_with('-'))
    }

    /// Puts a finished part in its place at once: a sync never sees half of one.
    fn put(&self, from: &Path, name: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(self.parts)?;
        // (a name OneDrive's client leaves alone)
        let near = self.parts.join(format!("~{name}.tmp"));
        std::fs::copy(from, &near)?;
        // (opened for writing: Windows only sees to it for one that may write)
        std::fs::File::options()
            .write(true)
            .open(&near)?
            .sync_all()?;
        std::fs::rename(&near, self.parts.join(name)).inspect_err(|_| {
            let _ = std::fs::remove_file(&near);
        })
    }
}

/// Is an account's folder there? (Where a drive isn't mounted there's an empty one, or none.)
pub fn root_there(root: &Path) -> bool {
    std::fs::read_dir(root).is_ok_and(|mut d| d.next().is_some())
}

fn name(p: &Path) -> String {
    p.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// What a part says of one photo.
#[derive(Default)]
struct About {
    path: String,
    size: i64,
    modified: i64,
    faces: Option<Vec<FaceRow>>,
    seen: Option<Vec<u8>>,
    /// Its sum, and its look.
    compared: Option<Two>,
}

type Two = (Option<Vec<u8>>, Option<Vec<u8>>);
type FaceRow = ([f64; 5], Vec<u8>, i64);

fn face_row(r: &rusqlite::Row, from: usize) -> rusqlite::Result<FaceRow> {
    let mut at = [0.0; 5];
    for (i, v) in at.iter_mut().enumerate() {
        *v = r.get(from + i)?;
    }
    Ok((at, r.get(from + 5)?, r.get(from + 6)?))
}

/// Faces as they can be: anything else was damaged on its way.
fn sound((at, like, kind): &FaceRow) -> bool {
    let (numbers, rest) = like.as_chunks::<4>();
    at.iter().all(|v| v.is_finite())
        && !like.is_empty()
        && rest.is_empty()
        && like.len() <= 8192
        && (0..=9).contains(kind)
        && numbers.iter().all(|b| f32::from_le_bytes(*b).is_finite())
}

impl Library {
    /// Takes in what other computers found out, then writes what this one did. `new`: there was
    /// something for this one (also when writing failed).
    pub fn share_results(&self, s: &Shared, new: &mut bool) -> Result<(), Any> {
        // (forgotten here since, People was off for a while: to be taken in again)
        let lost = self.db.execute(
            "DELETE FROM main.shared WHERE part = '' AND (
                 (kind = 1 AND item NOT IN (SELECT item FROM main.faced))
                 OR (kind = 2 AND item NOT IN (SELECT item FROM main.seen)))",
            [],
        )?;
        if lost > 0 {
            self.db.execute("DELETE FROM main.parts", [])?;
        }
        self.take_in(s, new)?;
        self.own_again(s, new)?;
        self.take_back(s)?;
        while self.write_part(s)? {}
        Ok(())
    }

    /// Parts of this computer's that it doesn't know (its library was made again) are read and
    /// written anew; and what was in parts that someone deleted is written again.
    fn own_again(&self, s: &Shared, new: &mut bool) -> Result<(), Any> {
        if !root_there(s.root) {
            return Ok(());
        }
        let tag = s.tag();
        let known: HashSet<String> = self
            .db
            .prepare("SELECT DISTINCT part FROM main.shared")?
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for p in known.iter().filter(|p| p.starts_with(&tag)) {
            if !s.parts.join(p).try_exists()? {
                self.db
                    .execute("DELETE FROM main.shared WHERE part = ?1", [p])?;
            }
        }
        let private: HashSet<String> = (self.private_paths()?.into_iter())
            .filter(|(a, _)| a == s.account)
            .map(|(_, p)| p)
            .collect();
        for part in s.all().iter().filter(|p| s.is_mine(p)) {
            if !name(part).starts_with(&tag) {
                // (from when the account was somewhere else, or had no name in it: written anew)
                self.db
                    .execute("DELETE FROM main.shared WHERE part = ?1", [name(part)])?;
            } else if known.contains(&name(part)) {
                continue;
            }
            let Ok(all) = read_part(part) else { continue };
            let total = all.len() as i64;
            // (one that's private since: it's not to stay there)
            let told = all.iter().any(|a| private.contains(&a.path));
            let (any, waiting) = self.take(s, all, true)?;
            *new |= any;
            // (most aren't here: the first scan isn't through yet)
            if told || waiting * 2 <= total {
                std::fs::remove_file(part)?;
            }
        }
        Ok(())
    }

    /// Nothing of this computer's is shared any more.
    pub fn unshare_results(&self, s: &Shared) -> Result<(), Any> {
        for p in s.all().iter().filter(|p| s.is_mine(p)) {
            std::fs::remove_file(p)?;
        }
        // (only when nothing of another computer's is in it)
        let _ = std::fs::remove_dir(s.parts);
        self.db.execute(
            "DELETE FROM main.shared WHERE item IN (SELECT id FROM main.items WHERE account = ?1)
             OR item NOT IN (SELECT id FROM main.items)",
            [s.account],
        )?;
        self.db
            .execute("DELETE FROM main.parts WHERE account = ?1", [s.account])?;
        Ok(())
    }

    fn take_in(&self, s: &Shared, any: &mut bool) -> Result<(), Any> {
        let mut out = s.out.to_vec();
        out.sort();
        let parts = s.all();
        let theirs = parts.iter().filter(|p| !s.is_mine(p));
        for part in theirs {
            let Ok(m) = std::fs::metadata(part) else {
                continue;
            };
            let changed = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis());
            // (a folder that's shown again: its photos are to be taken in then)
            let stamp = format!("{} {changed} {} {} {out:?}", m.len(), s.faces, s.seen);
            // (what it says about photos that weren't here yet: again once there are others here)
            let here: String = self.db.query_row(
                "SELECT count(*) || ' ' || COALESCE(max(id), 0) FROM main.items WHERE account = ?1",
                [s.account],
                |r| r.get(0),
            )?;
            let known: Option<(String, i64, String)> = self
                .db
                .query_row(
                    "SELECT stamp, waiting, here FROM main.parts WHERE account = ?1 AND name = ?2",
                    params![s.account, name(part)],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if known
                .is_some_and(|(at, waiting, then)| at == stamp && (waiting == 0 || then == here))
            {
                continue;
            }
            // (half there, damaged, or made by a newer Photos: another time, if it changes)
            let Ok(all) = read_part(part) else { continue };
            let (new, waiting) = self.take(s, all, false)?;
            *any |= new;
            self.db.execute(
                "INSERT OR REPLACE INTO main.parts (account, name, stamp, waiting, here) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![s.account, name(part), stamp, waiting, here],
            )?;
        }
        Ok(())
    }

    /// Notes it for the same files here that weren't looked at yet. How many aren't here.
    /// (`own`: this computer found it itself, so it's to be written again.)
    fn take(&self, s: &Shared, all: Vec<About>, own: bool) -> rusqlite::Result<(bool, i64)> {
        type Here = (i64, String, i64, i64);
        let here: Vec<Here> = self
            .db
            .prepare("SELECT id, path, size, modified FROM main.items WHERE account = ?1")?
            .query_map([s.account], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let by_path: HashMap<&str, &Here> = here.iter().map(|h| (h.1.as_str(), h)).collect();
        let mut by_file: HashMap<(i64, i64), Vec<&Here>> = HashMap::new();
        for h in &here {
            by_file.entry((h.2, h.3)).or_default().push(h);
        }
        let (mut any, mut waiting) = (false, 0);
        for some in all.chunks(200) {
            self.batch(|_| {
                for a in some {
                    // (the same file; or it's the only one like it, and has another name here)
                    let same = by_path
                        .get(a.path.as_str())
                        .filter(|h| h.2 == a.size && (h.3 - a.modified).abs() <= 2)
                        .copied();
                    let same = same.or_else(|| match by_file.get(&(a.size, a.modified)) {
                        Some(v) if v.len() == 1 => Some(v[0]),
                        _ => None,
                    });
                    let Some(&(item, ref path, size, modified)) = same else {
                        waiting += 1;
                        continue;
                    };
                    if crate::storage::sources::is_out(s.out, path) {
                        continue;
                    }
                    any |= self.take_one(s, a, (item, size, modified), own)?;
                }
                Ok(())
            })?;
        }
        Ok((any, waiting))
    }

    fn take_one(
        &self,
        s: &Shared,
        a: &About,
        (item, size, modified): (i64, i64, i64),
        own: bool,
    ) -> rusqlite::Result<bool> {
        let mut any = false;
        let mut note = |kind: i64| {
            any = true;
            if own {
                return Ok(0);
            }
            // (it came from elsewhere: not written again)
            self.db.execute(
                "INSERT OR REPLACE INTO main.shared (item, kind, version, modified, part, photo) VALUES (?1, ?2, ?3, ?4, '', 0)",
                params![item, kind, version(kind), modified],
            )
        };
        let has = |sql: &str, version: u32| {
            self.db
                .prepare_cached(sql)?
                .exists(params![item, version, modified])
        };
        if let Some(found) = a.faces.as_ref().filter(|_| s.faces)
            && !has(
                "SELECT 1 FROM main.faced WHERE item = ?1 AND version = ?2 AND modified = ?3",
                faces::VERSION,
            )?
        {
            self.db
                .execute("DELETE FROM main.faces WHERE item = ?1", [item])?;
            for (at, like, kind) in found {
                self.db.prepare_cached(
                    "INSERT INTO main.faces (item, x, y, w, h, sure, like, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?.execute(params![item, at[0], at[1], at[2], at[3], at[4], like, kind])?;
            }
            self.db.execute(
                "INSERT OR REPLACE INTO main.faced (item, version, modified) VALUES (?1, ?2, ?3)",
                params![item, faces::VERSION, modified],
            )?;
            note(FACES)?;
        }
        if let Some(row) = a.seen.as_ref().filter(|_| s.seen)
            && !has(
                "SELECT 1 FROM main.seen WHERE item = ?1 AND version = ?2 AND modified = ?3",
                content::VERSION,
            )?
        {
            self.db.execute(
                "INSERT OR REPLACE INTO main.seen (item, version, modified, row) VALUES (?1, ?2, ?3, ?4)",
                params![item, content::VERSION, modified, row],
            )?;
            note(SEEN)?;
        }
        if let Some((sum, look)) = &a.compared {
            let new = self.db.execute(
                "INSERT INTO main.compared (item, size, modified, sum, look) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (item) DO UPDATE SET size = excluded.size, modified = excluded.modified,
                     sum = excluded.sum, look = excluded.look
                 WHERE compared.size <> excluded.size OR compared.modified <> excluded.modified",
                params![item, size, modified, sum, look],
            )?;
            if new > 0 {
                note(COMPARED)?;
            }
        }
        Ok(any)
    }

    /// Takes out of this computer's own parts what isn't to be in them (any more): photos that are
    /// private, left out, changed or gone, and faces when People is off.
    fn take_back(&self, s: &Shared) -> Result<(), Any> {
        let (private, tag) = (self.private()?, s.tag());
        // (part, photo in it, kind)
        let mut gone: HashMap<String, Vec<(i64, i64)>> = HashMap::new();
        let mut rows: Vec<(i64, i64)> = Vec::new();
        {
            let mut q = self.db.prepare(
                "SELECT s.item, s.kind, s.part, s.photo, i.path, s.modified = i.modified, s.version
                 FROM main.shared s LEFT JOIN main.items i ON i.id = s.item
                 WHERE s.part <> '' AND (i.account = ?1 OR i.id IS NULL)",
            )?;
            let mut r = q.query([s.account])?;
            while let Some(r) = r.next()? {
                let (item, kind): (i64, i64) = (r.get(0)?, r.get(1)?);
                let path: Option<String> = r.get(4)?;
                let stays = path.is_some_and(|p| !crate::storage::sources::is_out(s.out, &p))
                    && r.get::<_, Option<bool>>(5)? == Some(true)
                    && r.get::<_, u32>(6)? == version(kind)
                    && !private.contains(&item)
                    && (kind != FACES || s.faces)
                    && (kind != SEEN || s.seen);
                if !stays {
                    let part: String = r.get(2)?;
                    // (not another account's)
                    if part.starts_with(&tag) && s.parts.join(&part).is_file() {
                        gone.entry(part).or_default().push((r.get(3)?, kind));
                        rows.push((item, kind));
                    }
                }
            }
        }
        for (part, what) in gone {
            let dir = tempfile::tempdir()?;
            let copy = dir.path().join("part");
            std::fs::copy(s.parts.join(&part), &copy)?;
            let left: i64 = {
                let db = Connection::open(&copy)?;
                let tx = db.unchecked_transaction()?;
                for (photo, kind) in what {
                    let tables: &[&str] = match kind {
                        FACES => &["faced", "faces"],
                        SEEN => &["seen"],
                        _ => &["compared"],
                    };
                    for t in tables {
                        tx.execute(&format!("DELETE FROM {t} WHERE photo = ?1"), [photo])?;
                    }
                }
                tx.execute(
                    "DELETE FROM photos WHERE id NOT IN (SELECT photo FROM faced)
                     AND id NOT IN (SELECT photo FROM seen) AND id NOT IN (SELECT photo FROM compared)",
                    [],
                )?;
                tx.commit()?;
                // (nothing of it stays behind in the file, unread)
                db.execute_batch("VACUUM")?;
                db.query_row("SELECT count(*) FROM photos", [], |r| r.get(0))?
            };
            if left == 0 {
                std::fs::remove_file(s.parts.join(&part))?;
            } else {
                s.put(&copy, &part)?;
            }
        }
        self.batch(|_| {
            for (item, kind) in rows {
                self.db.execute(
                    "DELETE FROM main.shared WHERE item = ?1 AND kind = ?2",
                    [item, kind],
                )?;
            }
            Ok(())
        })?;
        Ok(())
    }

    /// Writes one part with what isn't shared yet. True if there may be more.
    fn write_part(&self, s: &Shared) -> Result<bool, Any> {
        let private = self.private()?;
        let small: Option<String> = self
            .db
            .query_row(
                "SELECT s.part FROM main.shared s JOIN main.items i ON i.id = s.item
                 WHERE i.account = ?1 AND s.part <> '' GROUP BY s.part
                 HAVING count(DISTINCT s.item) < ?2 ORDER BY s.part DESC LIMIT 1",
                params![s.account, FEW],
                |r| r.get(0),
            )
            .optional()?
            .filter(|p: &String| s.parts.join(p).is_file());
        let sql = |table: &str, kind: i64, and: &str| {
            format!(
                "SELECT i.id, i.path, i.size, i.modified, s.item IS NULL FROM main.items i JOIN main.{table} t ON t.item = i.id
                 LEFT JOIN main.shared s ON s.item = i.id AND s.kind = {kind} AND s.modified = i.modified
                     AND s.version = {}
                 WHERE i.account = ?1 AND (s.item IS NULL OR s.part = ?2) AND t.modified = i.modified AND {and}",
                version(kind)
            )
        };
        let mut wanted = vec![(COMPARED, sql("compared", COMPARED, "t.size = i.size"))];
        if s.faces {
            let and = format!("t.version = {}", faces::VERSION);
            wanted.push((FACES, sql("faced", FACES, &and)));
        }
        if s.seen {
            let and = format!("t.version = {} AND length(t.row) > 0", content::VERSION);
            wanted.push((SEEN, sql("seen", SEEN, &and)));
        }
        let mut photos: HashMap<i64, (String, i64, i64, Vec<i64>)> = HashMap::new();
        let (mut more, mut any) = (false, false);
        for (kind, sql) in wanted {
            let mut q = self.db.prepare(&sql)?;
            let mut rows = q.query(params![s.account, small.as_deref().unwrap_or("?")])?;
            while let Some(r) = rows.next()? {
                let (id, path): (i64, String) = (r.get(0)?, r.get(1)?);
                if private.contains(&id) || crate::storage::sources::is_out(s.out, &path) {
                    continue;
                }
                if photos.len() >= MOST && !photos.contains_key(&id) {
                    more = true;
                    continue;
                }
                any |= r.get::<_, bool>(4)?;
                let new = (path, r.get(2)?, r.get(3)?, Vec::new());
                photos.entry(id).or_insert(new).3.push(kind);
            }
        }
        // (its drive isn't there: nothing is written where it would be)
        if !any || !photos.values().any(|p| s.root.join(&p.0).is_file()) {
            return Ok(false);
        }
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("part");
        let mut notes = Vec::new();
        {
            let db = Connection::open(&file)?;
            db.execute_batch(PART)?;
            let tx = db.unchecked_transaction()?;
            for (n, (id, (path, size, modified, kinds))) in photos.iter().enumerate() {
                let n = n as i64 + 1;
                tx.execute(
                    "INSERT INTO photos (id, path, size, modified) VALUES (?1, ?2, ?3, ?4)",
                    params![n, path, size, modified],
                )?;
                for kind in kinds {
                    self.copy_out(&tx, n, *id, *kind)?;
                    notes.push((*id, *kind, *modified, n));
                }
            }
            tx.commit()?;
        }
        let part = self.next_name(s);
        s.put(&file, &part)?;
        self.batch(|_| {
            for (item, kind, modified, photo) in &notes {
                self.db.prepare_cached(
                    "INSERT OR REPLACE INTO main.shared (item, kind, version, modified, part, photo) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?.execute(params![item, kind, version(*kind), modified, part, photo])?;
            }
            Ok(())
        })?;
        // (all of it is in the new one, or will be in the next)
        if let Some(small) = small {
            self.db
                .execute("DELETE FROM main.shared WHERE part = ?1", [&small])?;
            std::fs::remove_file(s.parts.join(small))?;
        }
        Ok(more)
    }

    fn next_name(&self, s: &Shared) -> String {
        let tag = s.tag();
        let taken: HashSet<String> = s.all().iter().map(|p| name(p)).collect();
        (1..)
            .map(|n| format!("{tag}{n:04}.{ENDING}"))
            .find(|n| !taken.contains(n))
            .unwrap_or_default()
    }

    fn copy_out(&self, to: &Connection, n: i64, item: i64, kind: i64) -> rusqlite::Result<()> {
        match kind {
            FACES => {
                to.execute(
                    "INSERT INTO faced (photo, version) VALUES (?1, ?2)",
                    params![n, faces::VERSION],
                )?;
                let mut q = self.db.prepare_cached(
                    "SELECT x, y, w, h, sure, like, kind FROM main.faces WHERE item = ?1",
                )?;
                for f in q.query_map([item], |r| face_row(r, 0))? {
                    let (at, like, kind) = f?;
                    to.execute(
                        "INSERT INTO faces (photo, x, y, w, h, sure, like, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                        params![n, at[0], at[1], at[2], at[3], at[4], like, kind],
                    )?;
                }
            }
            SEEN => {
                let row: Vec<u8> = self.db.query_row(
                    "SELECT row FROM main.seen WHERE item = ?1",
                    [item],
                    |r| r.get(0),
                )?;
                to.execute(
                    "INSERT INTO seen (photo, version, row) VALUES (?1, ?2, ?3)",
                    params![n, content::VERSION, row],
                )?;
            }
            _ => {
                let (sum, look): (Option<Vec<u8>>, Option<Vec<u8>>) = self.db.query_row(
                    "SELECT sum, look FROM main.compared WHERE item = ?1",
                    [item],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )?;
                to.execute(
                    "INSERT INTO compared (photo, sum, look) VALUES (?1, ?2, ?3)",
                    params![n, sum, look],
                )?;
            }
        }
        Ok(())
    }
}

/// Reads a whole part, or says no.
fn read_part(part: &Path) -> Result<Vec<About>, Any> {
    // (a copy: the sync may put another in its place meanwhile)
    let dir = tempfile::tempdir()?;
    let copy = dir.path().join("part");
    std::fs::copy(part, &copy)?;
    let db = Connection::open_with_flags(&copy, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let format: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let well: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if format != FORMAT || well != "ok" {
        return Err("not one that can be read".into());
    }
    let mut all: HashMap<i64, About> = HashMap::new();
    let mut q = db.prepare("SELECT id, path, size, modified FROM photos")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let about = About {
            path: r.get(1)?,
            size: r.get(2)?,
            modified: r.get(3)?,
            ..About::default()
        };
        all.insert(r.get(0)?, about);
    }
    let mut q = db.prepare("SELECT photo FROM faced WHERE version = ?1")?;
    let mut rows = q.query([faces::VERSION])?;
    while let Some(r) = rows.next()? {
        if let Some(a) = all.get_mut(&r.get(0)?) {
            a.faces = Some(Vec::new());
        }
    }
    let mut q = db.prepare("SELECT photo, x, y, w, h, sure, like, kind FROM faces")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let row = face_row(r, 1)?;
        if !sound(&row) {
            return Err("faces that can't be".into());
        }
        if let Some(f) = all.get_mut(&r.get(0)?).and_then(|a| a.faces.as_mut()) {
            f.push(row);
        }
    }
    let mut q = db.prepare("SELECT photo, row FROM seen WHERE version = ?1")?;
    let mut rows = q.query([content::VERSION])?;
    while let Some(r) = rows.next()? {
        let row: Vec<u8> = r.get(1)?;
        if row.len() != content::LONG {
            return Err("a row that can't be".into());
        }
        if let Some(a) = all.get_mut(&r.get(0)?) {
            a.seen = Some(row);
        }
    }
    let mut q = db.prepare("SELECT photo, sum, look FROM compared")?;
    let mut rows = q.query([])?;
    while let Some(r) = rows.next()? {
        let sum: Option<Vec<u8>> = r.get(1)?;
        if sum.as_ref().is_some_and(|s| s.len() != 32) {
            return Err("a sum that can't be".into());
        }
        if let Some(a) = all.get_mut(&r.get(0)?) {
            a.compared = Some((sum, r.get(2)?));
        }
    }
    Ok(all.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::faces::{Face, Kind};
    use crate::library::people::ToLook;

    /// A computer: its library, and the account's folder on it.
    struct Pc {
        lib: Library,
        root: tempfile::TempDir,
        me: &'static str,
    }

    impl Pc {
        fn new(me: &'static str, photos: &[(&str, i64, i64)]) -> Self {
            let pc = Pc {
                lib: Library::in_memory().unwrap(),
                root: tempfile::tempdir().unwrap(),
                me,
            };
            photos.iter().for_each(|p| pc.photo(*p));
            pc
        }
        fn photo(&self, (path, size, modified): (&str, i64, i64)) {
            let file = self.root.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, "x").unwrap();
            let m = Default::default();
            self.lib
                .put(self.me, path, false, size as u64, modified, None, &m, 1)
                .unwrap();
        }
        fn id(&self, path: &str) -> i64 {
            self.lib.id_of(self.me, path).unwrap().unwrap()
        }
        fn look(&self, path: &str) {
            let t = self.lib.to_look(false).unwrap();
            let t: Vec<ToLook> = t.into_iter().filter(|t| t.path == path).collect();
            let face = Face {
                kind: Kind::Person,
                x: 0.1,
                y: 0.2,
                w: 0.3,
                h: 0.4,
                sure: 0.9,
                like: faces::one_long(vec![1.0; faces::LONG]),
            };
            self.lib.put_faces(&t[0], &[face]).unwrap();
            self.lib.put_seen(&t[0], &[7; content::LONG]).unwrap();
        }
        fn share(&self, parts: &Path, out: &[&str], faces: bool) -> bool {
            let out: Vec<String> = out.iter().map(|o| o.to_string()).collect();
            self.with(parts, &out, faces, |s| {
                let mut new = false;
                self.lib.share_results(s, &mut new).unwrap();
                new
            })
        }
        fn with<R>(
            &self,
            parts: &Path,
            out: &[String],
            faces: bool,
            f: impl Fn(&Shared) -> R,
        ) -> R {
            f(&Shared {
                account: self.me,
                root: self.root.path(),
                parts,
                me: self.me,
                out,
                faces,
                seen: true,
            })
        }
        fn to_look(&self) -> Vec<String> {
            let mut v: Vec<String> = self
                .lib
                .to_look(false)
                .unwrap()
                .into_iter()
                .map(|t| t.path)
                .collect();
            v.sort();
            v
        }
    }

    /// Everything a folder of parts says, for looking for what mustn't be there.
    fn says(parts: &Path) -> String {
        let files = std::fs::read_dir(parts).into_iter().flatten().flatten();
        files
            .map(|f| String::from_utf8_lossy(&std::fs::read(f.path()).unwrap()).into_owned())
            .collect()
    }

    #[test]
    fn one_looks_and_the_other_knows() {
        let d = tempfile::tempdir().unwrap();
        let parts = d.path().join("Apps/Photos");
        let all = [("a.jpg", 10, 100), ("b.jpg", 20, 200), ("c.jpg", 30, 300)];
        let pc = Pc::new("pc", &all);
        ["a.jpg", "b.jpg", "c.jpg"].iter().for_each(|p| pc.look(p));
        assert!(!pc.share(&parts, &[], true));
        // b has another name there, c is another photo, and d isn't on the first
        let other = Pc::new(
            "surface",
            &[
                ("a.jpg", 10, 101),
                ("b2.jpg", 20, 200),
                ("c.jpg", 31, 300),
                ("d.jpg", 4, 4),
            ],
        );
        assert!(other.share(&parts, &[], true));
        assert_eq!(other.to_look(), ["c.jpg", "d.jpg"]);
        assert_eq!(other.lib.seen().unwrap().len(), 2);
        assert!(other.lib.sort_faces().unwrap());
        assert_eq!(other.lib.people().unwrap()[0].items.len(), 2);
        // what came from the first isn't written again, and nothing is taken in twice
        assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 1);
        assert!(!other.share(&parts, &[], true));
        // it looks at one, and the first gets that one as soon as it has the photo
        other.look("d.jpg");
        other.share(&parts, &[], true);
        assert!(!pc.share(&parts, &[], true));
        pc.photo(("d.jpg", 4, 4));
        assert!(pc.share(&parts, &[], true));
        assert_eq!(pc.to_look(), [""; 0]);
        // (a few more later: the small part goes into the new one)
        other.photo(("e.jpg", 5, 5));
        other.look("e.jpg");
        other.share(&parts, &[], true);
        assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 2);
        assert!(says(&parts).contains("e.jpg") && says(&parts).contains("d.jpg"));
        // no longer shared: only its own go
        other.with(&parts, &[], true, |s| other.lib.unshare_results(s).unwrap());
        let left: Vec<String> = std::fs::read_dir(&parts)
            .unwrap()
            .flatten()
            .map(|e| name(&e.path()))
            .collect();
        assert!(left.len() == 1 && left[0].starts_with("pc-"));
    }

    #[test]
    fn its_own_are_known_again_and_written_again() {
        let d = tempfile::tempdir().unwrap();
        let parts = d.path().join("p");
        let all = [("a.jpg", 10, 100), ("x/b.jpg", 20, 200)];
        let pc = Pc::new("pc", &all);
        ["a.jpg", "x/b.jpg"].iter().for_each(|p| pc.look(p));
        pc.share(&parts, &[], true);
        // a new library: nothing has to be looked at again, and a private one is taken out
        let new = Pc::new("pc", &all);
        new.lib.set_private(&[new.id("a.jpg")], true).unwrap();
        assert!(new.share(&parts, &[], true));
        assert_eq!(new.to_look(), [""; 0]);
        assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 1);
        assert!(!says(&parts).contains("a.jpg") && says(&parts).contains("b.jpg"));
        assert!(!new.share(&parts, &[], true));
        // someone deleted it all in OneDrive
        std::fs::remove_dir_all(&parts).unwrap();
        new.share(&parts, &[], true);
        assert!(says(&parts).contains("b.jpg"));
        // one by an older name is written anew, without what's private by now
        let one = std::fs::read_dir(&parts).unwrap().next().unwrap().unwrap();
        std::fs::rename(one.path(), parts.join("pc-0001.ddpresults")).unwrap();
        new.lib
            .db
            .execute("UPDATE main.shared SET part = 'pc-0001.ddpresults'", [])
            .unwrap();
        new.share(&parts, &[], true);
        assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 1);
        assert!(!parts.join("pc-0001.ddpresults").exists());
        assert!(!says(&parts).contains("a.jpg") && says(&parts).contains("b.jpg"));
        // left out on another when it read the part, and shown again there later
        let other = Pc::new("sf", &all);
        other.share(&parts, &["x/"], true);
        assert_eq!(other.to_look(), ["a.jpg", "x/b.jpg"]);
        assert!(other.share(&parts, &[], true));
        assert_eq!(other.to_look(), ["a.jpg"]);
    }

    #[test]
    fn two_accounts_keep_their_parts_apart() {
        let d = tempfile::tempdir().unwrap();
        let (one, two) = (d.path().join("1"), d.path().join("2"));
        let pc = Pc::new("pc", &[("a.jpg", 10, 100)]);
        let m = Default::default();
        pc.lib
            .put("work", "w.jpg", false, 5, 5, None, &m, 1)
            .unwrap();
        std::fs::write(pc.root.path().join("w.jpg"), "x").unwrap();
        pc.look("a.jpg");
        pc.look("w.jpg");
        let share = |account: &str, parts: &Path| {
            let s = Shared {
                account,
                root: pc.root.path(),
                parts,
                me: "pc",
                out: &[],
                faces: true,
                seen: true,
            };
            pc.lib.share_results(&s, &mut false).unwrap();
        };
        share("pc", &one);
        share("work", &two);
        // a new one in the first: its small part is written anew, and the other's stays known
        pc.photo(("b.jpg", 11, 100));
        pc.look("b.jpg");
        share("pc", &one);
        let w = pc.lib.id_of("work", "w.jpg").unwrap().unwrap();
        pc.lib.set_private(&[w], true).unwrap();
        share("work", &two);
        assert!(!says(&two).contains("w.jpg"));
        assert!(says(&one).contains("a.jpg") && says(&one).contains("b.jpg"));
    }

    #[test]
    fn private_left_out_changed_and_forgotten_ones_are_taken_out_again() {
        let d = tempfile::tempdir().unwrap();
        let parts = d.path().join("p");
        let names = ["secret.jpg", "gone.jpg", "new.jpg", "stays.jpg"];
        let pc = Pc::new("pc", &names.map(|n| (n, 10, n.len() as i64)));
        names.iter().for_each(|p| pc.look(p));
        pc.lib.set_private(&[pc.id("secret.jpg")], true).unwrap();
        pc.share(&parts, &[], true);
        assert!(!says(&parts).contains("secret.jpg"), "never written");
        assert!(says(&parts).contains("gone.jpg"));
        pc.lib.set_private(&[pc.id("gone.jpg")], true).unwrap();
        pc.photo(("new.jpg", 11, 999));
        pc.share(&parts, &[], true);
        let now = says(&parts);
        assert!(!now.contains("gone.jpg") && !now.contains("new.jpg"));
        assert!(now.contains("stays.jpg"));
        // People is off: what's in the photos stays, the faces go
        let faces = |parts: &Path| -> i64 {
            let one = std::fs::read_dir(parts).unwrap().flatten().next().unwrap();
            let db = Connection::open(one.path()).unwrap();
            db.query_row("SELECT count(*) FROM faces", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(faces(&parts), 1);
        pc.share(&parts, &[], false);
        assert_eq!(faces(&parts), 0);
        assert!(says(&parts).contains("stays.jpg"));
        pc.share(&parts, &["stays"], false);
        assert_eq!(std::fs::read_dir(&parts).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_newer_or_unfinished_part_does_nothing() {
        let d = tempfile::tempdir().unwrap();
        let parts = d.path().join("p");
        let pc = Pc::new("pc", &[("a.jpg", 10, 100)]);
        pc.look("a.jpg");
        pc.share(&parts, &[], true);
        let part = std::fs::read_dir(&parts).unwrap().next().unwrap();
        let part = part.unwrap().path();
        let good = std::fs::read(&part).unwrap();
        let other = Pc::new("surface", &[("a.jpg", 10, 100)]);
        std::fs::write(&part, &good[..good.len() / 2]).unwrap();
        assert!(!other.share(&parts, &[], true));
        std::fs::write(&part, "nonsense").unwrap();
        assert!(!other.share(&parts, &[], true));
        std::fs::write(&part, &good).unwrap();
        let set = |sql: &str| Connection::open(&part).unwrap().execute_batch(sql).unwrap();
        set("PRAGMA user_version = 2");
        assert!(!other.share(&parts, &[], true));
        set("PRAGMA user_version = 1; UPDATE faces SET like = x'0000c07f'");
        assert!(!other.share(&parts, &[], true));
        assert_eq!(other.to_look(), ["a.jpg"]);
        // (once it's whole again it's read)
        std::fs::write(&part, &good).unwrap();
        assert!(other.share(&parts, &[], true));
        // the drive isn't there: nothing is written
        let away = Pc::new("away", &[("a.jpg", 10, 100)]);
        away.look("a.jpg");
        std::fs::remove_file(away.root.path().join("a.jpg")).unwrap();
        away.share(&d.path().join("q"), &[], true);
        assert!(!d.path().join("q").exists());
    }
}
