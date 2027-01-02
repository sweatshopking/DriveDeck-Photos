// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What was said of each photo in Quick sort. Only a note: nothing is deleted by it.

use rusqlite::params;
use std::collections::HashMap;

use super::Library;

impl Library {
    /// Each photo that was sorted: whether it may go. (Also after Photos wrote a place or stars into
    /// it, or moved it. No number is ever given to another photo.)
    pub fn quick_sorted(&self) -> rusqlite::Result<HashMap<i64, bool>> {
        self.db
            .prepare("SELECT s.item, s.bin FROM sorted s JOIN items i ON i.id = s.item")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// None: it isn't sorted after all.
    pub fn quick_sort(&self, all: &[i64], bin: Option<bool>) -> rusqlite::Result<()> {
        self.batch(|lib| {
            let mut out = lib.db.prepare("DELETE FROM sorted WHERE item = ?1")?;
            let mut put = lib
                .db
                .prepare("INSERT INTO sorted (item, bin) SELECT id, ?2 FROM items WHERE id = ?1")?;
            for id in all {
                out.execute([id])?;
                if let Some(bin) = bin {
                    put.execute(params![id, bin])?;
                }
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_is_kept_as_long_as_the_photo_is_there() {
        let lib = Library::in_memory().unwrap();
        for (id, path) in [(1, "a.jpg"), (2, "b.jpg"), (3, "c.jpg")] {
            lib.db
                .execute(
                    "INSERT INTO items (id, account, path, video, size, modified) VALUES (?1, 'a', ?2, 0, 10, 5)",
                    params![id, path],
                )
                .unwrap();
        }
        lib.quick_sort(&[1, 2], Some(true)).unwrap();
        lib.quick_sort(&[2, 3], Some(false)).unwrap();
        // (one that isn't there is no reason to stop)
        lib.quick_sort(&[9], Some(true)).unwrap();
        let all = HashMap::from([(1, true), (2, false), (3, false)]);
        assert_eq!(lib.quick_sorted().unwrap(), all);
        lib.quick_sort(&[3], None).unwrap();
        // edited, and moved: the same photo. Gone: no more of it, nor for the one that comes next
        lib.db
            .execute(
                "UPDATE items SET size = 11, path = 'd.jpg' WHERE id = 1",
                [],
            )
            .unwrap();
        assert_eq!(
            lib.quick_sorted().unwrap(),
            HashMap::from([(1, true), (2, false)])
        );
        lib.db
            .execute("DELETE FROM items WHERE id = 1", [])
            .unwrap();
        assert_eq!(lib.quick_sorted().unwrap(), HashMap::from([(2, false)]));
    }
}
