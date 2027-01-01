// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What's in the photos, as rows of numbers (engine/content.rs), for search.

use rusqlite::params;

use super::Library;
use super::people::{Of, ToLook};
use crate::engine::content::VERSION;

impl Library {
    /// Photos and videos not looked at yet, or changed since: the newest first.
    /// `online`: those that are only online as well.
    pub fn to_see(&self, online: bool) -> rusqlite::Result<Vec<ToLook>> {
        self.db.execute(
            "DELETE FROM seen WHERE item NOT IN (SELECT id FROM main.items)",
            [],
        )?;
        let of = Of {
            videos: true,
            online,
        };
        self.not_done("seen", VERSION, of)
    }

    /// `row`: empty for one that can't be read.
    pub fn put_seen(&self, t: &ToLook, row: &[u8]) -> rusqlite::Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO seen (item, version, modified, row) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![t.item, VERSION, t.modified, row])
            .map(|_| ())
    }

    pub fn seen(&self) -> rusqlite::Result<Vec<(i64, Vec<u8>)>> {
        self.db
            .prepare("SELECT item, row FROM seen WHERE version = ?1 AND length(row) > 0")?
            .query_map([VERSION], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Tells what kind of photo each is, where that's not told yet. Not on the window's thread.
    pub fn tell_kinds(&self) -> rusqlite::Result<()> {
        loop {
            let some: Vec<(i64, Vec<u8>)> = self
                .db
                .prepare_cached("SELECT item, row FROM seen WHERE kind IS NULL LIMIT 1000")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            if some.is_empty() {
                return Ok(());
            }
            let told: Vec<(i64, u8, Vec<u8>)> = some
                .into_iter()
                .map(|(item, row)| (item, crate::engine::category::suggest(&row), row))
                .collect();
            self.batch(|l| {
                // (one that was looked at again meanwhile is told the next time round)
                let mut put =
                    l.db.prepare_cached("UPDATE seen SET kind = ?2 WHERE item = ?1 AND row = ?3")?;
                told.iter()
                    .try_for_each(|(item, n, row)| put.execute(params![item, n, row]).map(|_| ()))
            })?;
        }
    }

    pub fn forget_seen(&self) -> rusqlite::Result<()> {
        self.db
            .execute_batch("DELETE FROM seen; VACUUM main; PRAGMA wal_checkpoint(TRUNCATE)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looks_again_only_at_what_changed() {
        let lib = Library::in_memory().unwrap();
        let add =
            "INSERT INTO items (account, path, size, modified, video) VALUES ('a', ?1, 1, 5, 0)";
        for p in ["1.jpg", "2.jpg"] {
            lib.db.execute(add, [p]).unwrap();
        }
        let todo = lib.to_see(false).unwrap();
        assert_eq!(todo.len(), 2);
        lib.put_seen(&todo[0], &[1, 2, 3]).unwrap();
        lib.put_seen(&todo[1], &[]).unwrap();
        assert!(lib.to_see(false).unwrap().is_empty());
        assert_eq!(lib.seen().unwrap(), [(todo[0].item, vec![1, 2, 3])]);
        lib.db
            .execute("UPDATE items SET modified = 6 WHERE path = '1.jpg'", [])
            .unwrap();
        assert_eq!(lib.to_see(false).unwrap().len(), 1);
        // what it looks like is told once, and again when it was looked at again
        lib.tell_kinds().unwrap();
        let told = |lib: &Library| -> i64 {
            lib.db
                .query_row("SELECT COUNT(kind) FROM seen", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(told(&lib), 2);
        lib.put_seen(&todo[0], &[3, 2, 1]).unwrap();
        assert_eq!(told(&lib), 1);
        // one that's only online is looked at once that's wanted, and never when it's private
        lib.db.execute("UPDATE items SET online = 1", []).unwrap();
        assert!(lib.to_see(false).unwrap().is_empty());
        let far = lib.to_see(true).unwrap();
        assert!(far.len() == 1 && far[0].online);
        lib.set_private(&[far[0].item], true).unwrap();
        assert!(lib.to_see(true).unwrap().is_empty());
        lib.db.execute("DELETE FROM items", []).unwrap();
        lib.to_see(false).unwrap();
        assert!(lib.seen().unwrap().is_empty());
    }
}
