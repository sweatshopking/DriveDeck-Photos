// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What's in the photos, as rows of numbers (engine/content.rs), for search.

use rusqlite::params;

use super::Library;
use super::people::ToLook;
use crate::engine::content::VERSION;

impl Library {
    /// Photos and videos not looked at yet, or changed since: the newest first.
    pub fn to_see(&self) -> rusqlite::Result<Vec<ToLook>> {
        self.db.execute(
            "DELETE FROM seen WHERE item NOT IN (SELECT id FROM main.items)",
            [],
        )?;
        self.db
            .prepare(
                "SELECT i.id, i.account, i.path, i.modified FROM main.items i
                 LEFT JOIN seen s ON s.item = i.id
                 WHERE i.online = 0 AND (s.item IS NULL OR s.version <> ?1 OR s.modified <> i.modified)
                 ORDER BY COALESCE(i.taken, i.modified) DESC",
            )?
            .query_map([VERSION], |r| {
                Ok(ToLook {
                    item: r.get(0)?,
                    account: r.get(1)?,
                    path: r.get(2)?,
                    modified: r.get(3)?,
                })
            })?
            .collect()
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
        let todo = lib.to_see().unwrap();
        assert_eq!(todo.len(), 2);
        lib.put_seen(&todo[0], &[1, 2, 3]).unwrap();
        lib.put_seen(&todo[1], &[]).unwrap();
        assert!(lib.to_see().unwrap().is_empty());
        assert_eq!(lib.seen().unwrap(), [(todo[0].item, vec![1, 2, 3])]);
        lib.db
            .execute("UPDATE items SET modified = 6 WHERE path = '1.jpg'", [])
            .unwrap();
        assert_eq!(lib.to_see().unwrap().len(), 1);
        lib.db.execute("DELETE FROM items", []).unwrap();
        lib.to_see().unwrap();
        assert!(lib.seen().unwrap().is_empty());
    }
}
