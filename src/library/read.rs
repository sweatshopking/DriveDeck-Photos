// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The words that were read in the photos (engine/reading.rs), for search, and which of them are
//! receipts (receipt.rs). They stay on this computer: they aren't among what's shared with your others
//! (library/results.rs), and nothing is kept of what a private photo says.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use super::Library;
use super::people::{Of, ToLook};
use crate::engine::reading::{Line, VERSION};
use crate::receipt;

/// What was read, for the window.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Read {
    /// The words of each, a line to a line, as the search wants them (`places::plain`).
    pub words: HashMap<i64, String>,
    /// Those that are receipts, without the ones you said aren't.
    pub receipts: HashSet<i64>,
}

/// One line of the photo is one line here: where it is, in thousandths, and what it says.
fn written(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        let at = l.at.map(|v| (v * 1000.0).round() as i32);
        let text = l.text.replace(['\n', '\r'], " ");
        out += &format!("{} {} {} {} {text}\n", at[0], at[1], at[2], at[3]);
    }
    out
}

fn lines(written: &str) -> Vec<Line> {
    let line = |l: &str| {
        let mut p = l.splitn(5, ' ');
        let mut at = [0.0; 4];
        for v in &mut at {
            *v = p.next()?.parse::<f32>().ok()? / 1000.0;
        }
        let text = p.next()?.to_string();
        Some(Line { text, at })
    };
    written.lines().filter_map(line).collect()
}

/// Nothing is left of what a photo says once it's private, whichever way it became that. (Only for
/// this connection: something in one file can't change another one otherwise.)
pub(super) const FORGET_PRIVATE: &str = "
PRAGMA main.secure_delete = ON;
CREATE TEMP TRIGGER IF NOT EXISTS private_is_not_read AFTER INSERT ON yours.private BEGIN
    DELETE FROM texts WHERE item IN (
        SELECT i.id FROM yours.files f JOIN main.items i ON i.account = f.account AND i.path = f.path
        WHERE f.id = NEW.file);
END;
";

impl Library {
    /// Photos that weren't read yet, or changed since: the newest first, and never private ones.
    /// `online`: those that are only online as well.
    pub fn to_read(&self, online: bool) -> rusqlite::Result<Vec<ToLook>> {
        let private = self.private()?;
        self.batch(|l| {
            // (one that got here by a way that isn't known: a private photo moved by another app)
            for item in &private {
                l.db.prepare_cached("DELETE FROM main.texts WHERE item = ?1")?
                    .execute([item])?;
            }
            l.db.execute(
                "DELETE FROM main.texts WHERE item NOT IN (SELECT id FROM main.items)",
                [],
            )
        })?;
        let of = Of {
            videos: false,
            online,
        };
        let mut all = self.not_done("texts", VERSION, of)?;
        all.retain(|t| !private.contains(&t.item));
        Ok(all)
    }

    pub fn put_read(&self, t: &ToLook, read: &[Line]) -> rusqlite::Result<()> {
        // (it became private while it was read)
        let private = self
            .db
            .prepare_cached(
                "SELECT 1 FROM yours.private p JOIN yours.files f ON f.id = p.file
                 WHERE f.account = ?1 AND f.path = ?2",
            )?
            .exists(params![t.account, t.path])?;
        if private {
            return Ok(());
        }
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO main.texts (item, version, modified, lines, told, receipt)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                t.item,
                VERSION,
                t.modified,
                written(read),
                receipt::VERSION,
                receipt::is_one(read)
            ])
            .map(|_| ())
    }

    /// Everything that was read, but in private photos.
    pub fn read(&self) -> rusqlite::Result<Read> {
        self.tell_receipts()?;
        let mut out = Read::default();
        let mut q = self
            .db
            .prepare("SELECT item, lines FROM main.texts WHERE version = ?1 AND lines <> ''")?;
        let mut rows = q.query([VERSION])?;
        while let Some(r) = rows.next()? {
            let item = r.get(0)?;
            let text: Vec<String> = lines(r.get_ref(1)?.as_str()?)
                .into_iter()
                .map(|l| crate::places::plain(&l.text))
                .collect();
            out.words.insert(item, text.join("\n"));
        }
        for item in self.private()? {
            out.words.remove(&item);
        }
        out.receipts = self.receipts()?;
        Ok(out)
    }

    /// Those that are receipts, without private ones and those you took out.
    pub fn receipts(&self) -> rusqlite::Result<HashSet<i64>> {
        let mut all: HashSet<i64> = self
            .db
            .prepare_cached("SELECT item FROM main.texts WHERE version = ?1 AND receipt = 1")?
            .query_map([VERSION], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for item in self.private()? {
            all.remove(&item);
        }
        let mut not = self.db.prepare(
            "SELECT i.id FROM yours.no_receipts n JOIN yours.files f ON f.id = n.file
             JOIN main.items i ON i.account = f.account AND i.path = f.path",
        )?;
        for item in not.query_map([], |r| r.get(0))? {
            all.remove(&item?);
        }
        Ok(all)
    }

    /// Which are receipts, told anew where that was done in an older way.
    fn tell_receipts(&self) -> rusqlite::Result<()> {
        let old: Vec<(i64, String)> = self
            .db
            .prepare("SELECT item, lines FROM main.texts WHERE told <> ?1")?
            .query_map([receipt::VERSION], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if old.is_empty() {
            return Ok(());
        }
        self.batch(|l| {
            old.iter().try_for_each(|(item, text)| {
                l.db.prepare_cached(
                    "UPDATE main.texts SET told = ?2, receipt = ?3 WHERE item = ?1",
                )?
                .execute(params![
                    item,
                    receipt::VERSION,
                    receipt::is_one(&lines(text))
                ])
                .map(|_| ())
            })
        })
    }

    /// What one photo says, as it's written there: what's beside each other is in one line.
    pub fn text_of(&self, item: i64) -> rusqlite::Result<String> {
        if self.private()?.contains(&item) {
            return Ok(String::new());
        }
        let text: Vec<String> = self
            .db
            .prepare("SELECT lines FROM main.texts WHERE item = ?1 AND version = ?2")?
            .query_map(params![item, VERSION], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = String::new();
        let mut last: Option<[f32; 4]> = None;
        for l in lines(text.first().map_or("", String::as_str)) {
            let middle = |a: &[f32; 4]| a[1] + a[3] / 2.0;
            let beside = |a: &[f32; 4]| (middle(a) - middle(&l.at)).abs() < a[3].min(l.at[3]) / 2.0;
            if let Some(a) = &last {
                out.push(if beside(a) { ' ' } else { '\n' });
            }
            out += &l.text;
            last = Some(l.at);
        }
        Ok(out)
    }

    /// These aren't receipts, whatever they look like; or they are again.
    pub fn no_receipts(&self, items: &[i64], not: bool) -> rusqlite::Result<Vec<i64>> {
        self.flag("no_receipts", items, not)
    }

    pub fn forget_read(&self) -> rusqlite::Result<()> {
        self.db
            .execute_batch("DELETE FROM main.texts; VACUUM main; PRAGMA wal_checkpoint(TRUNCATE)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, at: [f32; 4]) -> Line {
        Line {
            text: text.into(),
            at,
        }
    }

    fn library(photos: &[&str]) -> Library {
        let lib = Library::in_memory().unwrap();
        for p in photos {
            let m = Default::default();
            lib.put("a", p, false, 1, 5, None, &m, 1).unwrap();
        }
        lib
    }

    #[test]
    fn what_is_read_is_kept_and_found() {
        let lib = library(&["1.jpg", "2.jpg"]);
        let todo = lib.to_read(false).unwrap();
        assert_eq!(todo.len(), 2);
        let said = [
            line("CAFÉ  Zoë", [0.1, 0.1, 0.3, 0.05]),
            line("$5", [0.7, 0.11, 0.1, 0.05]),
            line("Open\ndaily", [0.1, 0.2, 0.3, 0.05]),
        ];
        assert_eq!(lines(&written(&said))[0], said[0]);
        lib.put_read(&todo[0], &said).unwrap();
        lib.put_read(&todo[1], &[]).unwrap();
        assert!(lib.to_read(false).unwrap().is_empty());
        let read = lib.read().unwrap();
        assert_eq!(read.words[&todo[0].item], "cafe  zoe\n$5\nopen daily");
        assert!(read.words.len() == 1 && read.receipts.is_empty());
        assert_eq!(
            lib.text_of(todo[0].item).unwrap(),
            "CAFÉ  Zoë $5\nOpen daily"
        );
        lib.db.execute("UPDATE items SET modified = 6", []).unwrap();
        assert_eq!(lib.to_read(false).unwrap().len(), 2);
        lib.forget_read().unwrap();
        assert!(lib.read().unwrap().words.is_empty());
    }

    #[test]
    fn nothing_is_kept_of_what_a_private_photo_says() {
        let lib = library(&["1.jpg", "2.jpg", "3.jpg"]);
        let todo = lib.to_read(false).unwrap();
        let said = [line("secret", [0.0; 4])];
        lib.put_read(&todo[0], &said).unwrap();
        lib.set_private(&[todo[0].item, todo[1].item], true)
            .unwrap();
        let kept = || -> i64 {
            let all = "SELECT count(*) FROM texts";
            lib.db.query_row(all, [], |r| r.get(0)).unwrap()
        };
        assert_eq!(kept(), 0, "gone the moment it's private");
        // it was being read just then
        lib.put_read(&todo[1], &said).unwrap();
        assert_eq!(kept(), 0);
        assert_eq!(lib.to_read(true).unwrap(), todo[2..]);
        assert!(lib.text_of(todo[0].item).unwrap().is_empty());
        // shown again: it's read again
        lib.set_private(&[todo[0].item], false).unwrap();
        assert_eq!(lib.to_read(false).unwrap().len(), 2);
    }

    #[test]
    fn receipts_are_told_again_and_wrong_ones_taken_out() {
        let lib = library(&["1.jpg"]);
        let t = &lib.to_read(false).unwrap()[0];
        let row = |n: usize, a: &str, b: &str| {
            let y = n as f32 * 0.05;
            [line(a, [0.1, y, 0.2, 0.03]), line(b, [0.8, y, 0.1, 0.03])]
        };
        let all: Vec<Line> = [
            row(0, "Milk", "3.10"),
            row(1, "TOTAL", "3.10"),
            row(2, "CASH", "5.00"),
            row(3, "CHANGE", "1.90"),
            row(4, "24/12/2026", "GST 0.28"),
        ]
        .concat();
        lib.put_read(t, &all).unwrap();
        assert_eq!(lib.read().unwrap().receipts, [t.item].into());
        lib.db
            .execute("UPDATE texts SET told = 0, receipt = 0", [])
            .unwrap();
        assert_eq!(lib.read().unwrap().receipts, [t.item].into());
        lib.no_receipts(&[t.item], true).unwrap();
        assert!(lib.read().unwrap().receipts.is_empty());
        lib.no_receipts(&[t.item], false).unwrap();
        assert_eq!(lib.read().unwrap().receipts.len(), 1);
    }
}
