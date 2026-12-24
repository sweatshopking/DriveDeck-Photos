// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What finding duplicates needs of the library, and what it found out, so it's asked only once.

use rusqlite::params;

use super::Library;
use crate::copies::{Known, LOOKS, Look};

/// A file as the library has it: number, account, path, video, size, modified, width and height, and
/// whether it's only online.
pub type Row = (i64, String, String, bool, u64, i64, (u32, u32), bool);

impl Library {
    /// `online`: those that are only online as well, but no private ones, and none that another
    /// account has too: that isn't a copy, but the same one seen twice.
    pub fn to_compare(&self, online: bool) -> rusqlite::Result<Vec<Row>> {
        let private = self.private()?;
        let mut all: Vec<Row> = self
            .db
            .prepare(
                "SELECT id, account, path, video, size, modified, width, height, orientation, online
                 FROM items WHERE online = 0 OR ?1 AND remote_id NOT IN
                     (SELECT id FROM cloud GROUP BY id HAVING count(*) > 1)
                 ORDER BY COALESCE(taken, modified) DESC, id",
            )?
            .query_map([online], |r| {
                let (w, h) = (r.get::<_, Option<u32>>(6)?, r.get::<_, Option<u32>>(7)?);
                let (w, h) = (w.unwrap_or(0), h.unwrap_or(0));
                let turned = r.get::<_, Option<u32>>(8)?.is_some_and(|o| o >= 5);
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, i64>(4)?.max(0) as u64,
                    r.get(5)?,
                    if turned { (h, w) } else { (w, h) },
                    r.get(9)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        all.retain(|r| !(r.7 && private.contains(&r.0)));
        Ok(all)
    }

    /// What's known of the files that haven't changed since.
    pub fn compared(&self) -> rusqlite::Result<Known> {
        self.db.execute(
            "DELETE FROM compared WHERE NOT EXISTS (SELECT 1 FROM items i WHERE i.id = item
                 AND i.size = compared.size AND i.modified = compared.modified)",
            [],
        )?;
        let mut known = Known::default();
        let mut q = self.db.prepare("SELECT item, sum, look FROM compared")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let id = r.get(0)?;
            if let Some(sum) = r.get::<_, Option<[u8; 32]>>(1)? {
                known.sums.insert(id, sum);
            }
            if let Some(look) = r.get::<_, Option<Vec<u8>>>(2)? {
                // (how they were taken, then the look, if there was one)
                if let Some((&LOOKS, look)) = look.split_first() {
                    known.looks.insert(id, Look::from_bytes(look));
                }
            }
        }
        Ok(known)
    }

    /// Writes down what's new in it. `files`: the size and time each had when it was looked at.
    pub fn put_compared(
        &self,
        known: &mut Known,
        files: &std::collections::HashMap<i64, (u64, i64)>,
    ) -> rusqlite::Result<()> {
        let (sums, looks) = (
            std::mem::take(&mut known.new_sums),
            std::mem::take(&mut known.new_looks),
        );
        if sums.is_empty() && looks.is_empty() {
            return Ok(());
        }
        self.batch(|lib| {
            let mut put = lib.db.prepare(
                "INSERT INTO compared (item, size, modified, sum, look) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (item) DO UPDATE SET size = ?2, modified = ?3,
                     sum = COALESCE(?4, sum), look = COALESCE(?5, look)",
            )?;
            for id in sums {
                if let (Some((size, at)), Some(sum)) = (files.get(&id), known.sums.get(&id)) {
                    put.execute(params![id, *size as i64, at, sum, None::<Vec<u8>>])?;
                }
            }
            for id in looks {
                if let (Some((size, at)), Some(look)) = (files.get(&id), known.looks.get(&id)) {
                    let mut bytes = vec![LOOKS];
                    bytes.extend(look.iter().flat_map(Look::to_bytes));
                    put.execute(params![id, *size as i64, at, None::<[u8; 32]>, bytes])?;
                }
            }
            Ok(())
        })
    }

    #[cfg(test)]
    fn compared_rows(&self) -> i64 {
        self.db
            .query_row("SELECT count(*) FROM compared", [], |r| r.get(0))
            .unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::metadata::Metadata;
    use std::collections::HashMap;

    #[test]
    fn what_was_found_out_is_kept_until_the_file_changes() {
        let lib = Library::in_memory().unwrap();
        let put = |path: &str, size| {
            let m = Metadata::default();
            lib.put("a", path, false, size, 5, None, &m, 1).unwrap();
            lib.id_of("a", path).unwrap().unwrap()
        };
        let (a, b) = (put("a.jpg", 10), put("b.jpg", 20));
        let mut known = Known::default();
        known.sums.insert(a, [7; 32]);
        known.looks.insert(a, None);
        known.looks.insert(b, None);
        known.new_sums.push(a);
        known.new_looks.extend([a, b]);
        let files = HashMap::from([(a, (10, 5)), (b, (20, 5))]);
        lib.put_compared(&mut known, &files).unwrap();
        assert!(known.new_sums.is_empty() && known.new_looks.is_empty());
        let k = lib.compared().unwrap();
        assert_eq!(k.sums.get(&a), Some(&[7; 32]));
        assert_eq!(k.looks.len(), 2);
        put("a.jpg", 11);
        lib.forget("a", "b.jpg").unwrap();
        let k = lib.compared().unwrap();
        assert!(k.sums.is_empty() && k.looks.is_empty());
        assert_eq!(lib.compared_rows(), 0);
    }

    #[test]
    fn an_account_thats_there_twice_makes_no_copies() {
        let lib = Library::in_memory().unwrap();
        for (account, path, id) in [
            ("a", "1.jpg", "x"),
            ("a", "2.jpg", "y"),
            ("b", "1.jpg", "x"),
        ] {
            let m = Metadata::default();
            lib.put(account, path, false, 9, 5, Some(id), &m, 1)
                .unwrap();
            lib.db
                .execute(
                    "INSERT INTO cloud (account, id, parent, name, photo, video, size, modified)
                     VALUES (?1, ?2, 'top', ?3, 1, 0, 9, 5)",
                    [account, id, path],
                )
                .unwrap();
        }
        let of = |online| -> Vec<(String, String)> {
            let all = lib.to_compare(online).unwrap();
            all.into_iter().map(|r| (r.1, r.2)).collect()
        };
        // one of them is here, with the first account
        lib.db
            .execute("UPDATE items SET online = 1 WHERE id > 1", [])
            .unwrap();
        assert_eq!(of(false), [("a".into(), "1.jpg".into())]);
        assert_eq!(
            of(true),
            [("a".into(), "1.jpg".into()), ("a".into(), "2.jpg".into())]
        );
    }
}
