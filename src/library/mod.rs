// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The library: one SQLite file with every photo and video of every account, and what was read
//! from each (when and where it was taken, the camera…). It only ever mirrors the services: losing
//! it loses nothing, the next scan builds it again.

pub mod scan;

use std::path::Path;

use rusqlite::{Connection, OptionalExtension, params};

use crate::engine::metadata::{Hdr, Metadata};

/// Each step brings an older library up to date, in order; never edit one that shipped.
const MIGRATIONS: &[&str] = &["
CREATE TABLE items (
    id INTEGER PRIMARY KEY,
    account TEXT NOT NULL,
    path TEXT NOT NULL,
    video INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    remote_id TEXT,
    -- when it was taken: Unix seconds (for order), and as written, with its zone when known
    taken INTEGER,
    taken_text TEXT,
    latitude REAL,
    longitude REAL,
    make TEXT,
    model TEXT,
    lens TEXT,
    f_number REAL,
    exposure REAL,
    iso INTEGER,
    focal_length REAL,
    width INTEGER,
    height INTEGER,
    orientation INTEGER,
    hdr TEXT,
    meta_version INTEGER NOT NULL DEFAULT 0,
    UNIQUE (account, path)
);
-- the timeline: newest first, by when taken, else when last changed
CREATE INDEX items_when ON items (COALESCE(taken, modified) DESC);
CREATE INDEX items_place ON items (latitude, longitude) WHERE latitude IS NOT NULL;
"];

pub struct Library {
    db: Connection,
}

/// One row of the timeline.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: i64,
    pub account: String,
    pub path: String,
    pub video: bool,
    pub size: u64,
    pub when: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub hdr: Option<Hdr>,
    /// EXIF orientation: 5-8 mean the picture is shown turned, so width and height swap.
    pub orientation: Option<u32>,
}

/// What the viewer's Details panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Details {
    pub taken_text: Option<String>,
    pub latitude: Option<f64>,
    pub longitude: Option<f64>,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens: Option<String>,
    pub f_number: Option<f64>,
    pub exposure: Option<f64>,
    pub iso: Option<u32>,
    pub focal_length: Option<f64>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size: u64,
}

impl Details {
    /// "f/1.8   1/250 s   ISO 50   26 mm", as much of it as is known.
    pub fn exposure_line(&self) -> String {
        let mut parts = Vec::new();
        if let Some(f) = self.f_number {
            parts.push(format!("f/{}", trim(f)));
        }
        if let Some(t) = self.exposure.filter(|t| *t > 0.0) {
            parts.push(if t < 0.5 {
                format!("1/{} s", (1.0 / t).round())
            } else {
                format!("{} s", trim(t))
            });
        }
        if let Some(iso) = self.iso {
            parts.push(format!("ISO {iso}"));
        }
        if let Some(mm) = self.focal_length {
            parts.push(format!("{} mm", trim(mm)));
        }
        parts.join("   ")
    }

    /// "PIXEL 9 · GOOGLE": the camera, without its maker twice.
    pub fn camera_line(&self) -> String {
        let model = self.model.clone().unwrap_or_default();
        let make = self.make.clone().unwrap_or_default();
        let s = if !make.is_empty()
            && !model.to_lowercase().starts_with(&make.to_lowercase())
            && !model.is_empty()
        {
            format!("{model} · {make}")
        } else if model.is_empty() {
            make
        } else {
            model
        };
        s.to_uppercase()
    }
}

/// 1.8 -> "1.8", 26.0 -> "26".
fn trim(v: f64) -> String {
    let s = format!("{v:.1}");
    s.strip_suffix(".0").map(str::to_string).unwrap_or(s)
}

impl Item {
    /// Width / height as shown (turned the right way up).
    pub fn ratio(&self) -> f32 {
        match (self.width, self.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                let r = w as f32 / h as f32;
                if matches!(self.orientation, Some(5..=8)) {
                    1.0 / r
                } else {
                    r
                }
            }
            _ => 1.5,
        }
    }
}

impl Library {
    pub fn open(file: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::setup(Connection::open(file)?)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::setup(Connection::open_in_memory()?)
    }

    fn setup(db: Connection) -> rusqlite::Result<Self> {
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let done: usize = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if done > MIGRATIONS.len() {
            // (a newer DriveDeck Photos made it: rebuilding is safer than guessing)
            return Err(rusqlite::Error::InvalidQuery);
        }
        for (i, step) in MIGRATIONS.iter().enumerate().skip(done) {
            let tx = db.unchecked_transaction()?;
            tx.execute_batch(step)?;
            tx.pragma_update(None, "user_version", i + 1)?;
            tx.commit()?;
        }
        Ok(Library { db })
    }

    /// What the library knows of a file: (size, modified, meta_version), to skip unchanged ones.
    pub fn known(&self, account: &str, path: &str) -> rusqlite::Result<Option<(u64, i64, u32)>> {
        self.db
            .query_row(
                "SELECT size, modified, meta_version FROM items WHERE account = ?1 AND path = ?2",
                params![account, path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
    }

    /// Adds or updates one file and what was read from it.
    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &self,
        account: &str,
        path: &str,
        video: bool,
        size: u64,
        modified: i64,
        remote_id: Option<&str>,
        m: &Metadata,
        meta_version: u32,
    ) -> rusqlite::Result<()> {
        // (a time without a zone sorts as if it were UTC: off by hours at most, never by days)
        let taken = m
            .taken
            .map(|t| t.timestamp())
            .or(m.taken_local.map(|t| t.and_utc().timestamp()));
        let taken_text = m.taken.map(|t| t.to_rfc3339()).or(m
            .taken_local
            .map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()));
        self.db.execute(
            "INSERT INTO items (account, path, video, size, modified, remote_id, taken, taken_text, latitude, longitude,
                 make, model, lens, f_number, exposure, iso, focal_length, width, height, orientation, hdr, meta_version)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
             ON CONFLICT (account, path) DO UPDATE SET video = excluded.video, size = excluded.size,
                 modified = excluded.modified, remote_id = COALESCE(excluded.remote_id, remote_id), taken = excluded.taken,
                 taken_text = excluded.taken_text, latitude = excluded.latitude, longitude = excluded.longitude,
                 make = excluded.make, model = excluded.model, lens = excluded.lens, f_number = excluded.f_number,
                 exposure = excluded.exposure, iso = excluded.iso, focal_length = excluded.focal_length,
                 width = excluded.width, height = excluded.height, orientation = excluded.orientation,
                 hdr = excluded.hdr, meta_version = excluded.meta_version",
            params![
                account, path, video, size, modified, remote_id, taken, taken_text, m.latitude, m.longitude,
                m.make, m.model, m.lens, m.f_number, m.exposure, m.iso, m.focal_length, m.width, m.height,
                m.orientation, m.hdr.map(Hdr::as_str), meta_version
            ],
        )?;
        Ok(())
    }

    /// Forgets an account's files that weren't seen in its latest full listing.
    pub fn forget_except(
        &self,
        account: &str,
        seen: &std::collections::HashSet<String>,
    ) -> rusqlite::Result<usize> {
        let mut gone = Vec::new();
        {
            let mut q = self
                .db
                .prepare("SELECT path FROM items WHERE account = ?1")?;
            for p in q.query_map([account], |r| r.get::<_, String>(0))? {
                let p = p?;
                if !seen.contains(&p) {
                    gone.push(p);
                }
            }
        }
        // (no transaction of its own: a scan calls this inside its batch)
        for p in &gone {
            self.db.execute(
                "DELETE FROM items WHERE account = ?1 AND path = ?2",
                params![account, p],
            )?;
        }
        Ok(gone.len())
    }

    /// The timeline, newest first.
    pub fn timeline(&self, limit: usize, offset: usize) -> rusqlite::Result<Vec<Item>> {
        let mut q = self.db.prepare(
            "SELECT id, account, path, video, size, COALESCE(taken, modified), width, height, hdr, orientation FROM items
             ORDER BY COALESCE(taken, modified) DESC, id DESC LIMIT ?1 OFFSET ?2",
        )?;
        q.query_map(params![limit as i64, offset as i64], |r| {
            Ok(Item {
                id: r.get(0)?,
                account: r.get(1)?,
                path: r.get(2)?,
                video: r.get(3)?,
                size: r.get(4)?,
                when: r.get(5)?,
                width: r.get(6)?,
                height: r.get(7)?,
                hdr: r
                    .get::<_, Option<String>>(8)?
                    .as_deref()
                    .and_then(Hdr::parse),
                orientation: r.get(9)?,
            })
        })?
        .collect()
    }

    /// Each item's camera and lens, as written, for search.
    pub fn cameras(&self) -> rusqlite::Result<std::collections::HashMap<i64, String>> {
        let mut q = self.db.prepare(
            "SELECT id, COALESCE(make, '') || ' ' || COALESCE(model, '') || ' ' || COALESCE(lens, '') FROM items
             WHERE make IS NOT NULL OR model IS NOT NULL OR lens IS NOT NULL",
        )?;
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect()
    }

    /// Everything read from one item, for the viewer's details.
    pub fn details(&self, id: i64) -> rusqlite::Result<Option<Details>> {
        self.db
            .query_row(
                "SELECT taken_text, latitude, longitude, make, model, lens, f_number, exposure, iso, focal_length,
                        width, height, size FROM items WHERE id = ?1",
                [id],
                |r| {
                    Ok(Details {
                        taken_text: r.get(0)?,
                        latitude: r.get(1)?,
                        longitude: r.get(2)?,
                        make: r.get(3)?,
                        model: r.get(4)?,
                        lens: r.get(5)?,
                        f_number: r.get(6)?,
                        exposure: r.get(7)?,
                        iso: r.get(8)?,
                        focal_length: r.get(9)?,
                        width: r.get(10)?,
                        height: r.get(11)?,
                        size: r.get(12)?,
                    })
                },
            )
            .optional()
    }

    pub fn count(&self) -> rusqlite::Result<(u64, u64)> {
        self.db.query_row(
            "SELECT COUNT(*) - COALESCE(SUM(video), 0), COALESCE(SUM(video), 0) FROM items",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }

    /// For one batch of writes (a scan): far faster than one transaction per file.
    pub fn batch<T>(&self, f: impl FnOnce(&Self) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let tx = self.db.unchecked_transaction()?;
        let out = f(self)?;
        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn put_update_order_and_forget() {
        let lib = Library::in_memory().unwrap();
        let mut m = Metadata::default();
        lib.put("acc", "old.jpg", false, 10, 1_000, None, &m, 1)
            .unwrap();
        m.taken = chrono::DateTime::parse_from_rfc3339("2026-12-14T06:42:10+13:00").ok();
        m.hdr = Some(Hdr::GainMapJpeg);
        lib.put("acc", "new.jpg", false, 20, 5, Some("ID1"), &m, 1)
            .unwrap();
        lib.put(
            "acc",
            "clip.mp4",
            true,
            30,
            2_000,
            None,
            &Metadata::default(),
            1,
        )
        .unwrap();
        let t = lib.timeline(10, 0).unwrap();
        assert_eq!(
            t.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["new.jpg", "clip.mp4", "old.jpg"]
        );
        assert_eq!(
            t[0].when, 1_797_183_730,
            "by when taken, not when the file changed"
        );
        assert_eq!(t[0].hdr, Some(Hdr::GainMapJpeg));
        assert_eq!(lib.count().unwrap(), (2, 1));
        assert_eq!(lib.known("acc", "new.jpg").unwrap(), Some((20, 5, 1)));

        // an update keeps the remote id it had when the new listing has none
        lib.put("acc", "new.jpg", false, 21, 6, None, &m, 1)
            .unwrap();
        let id: Option<String> = lib
            .db
            .query_row(
                "SELECT remote_id FROM items WHERE path = 'new.jpg'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(id.as_deref(), Some("ID1"));

        let seen = ["new.jpg".to_string()].into_iter().collect();
        assert_eq!(lib.forget_except("acc", &seen).unwrap(), 2);
        assert_eq!(lib.count().unwrap(), (1, 0));
    }

    #[test]
    fn details_lines() {
        let d = Details {
            f_number: Some(1.8),
            exposure: Some(0.004),
            iso: Some(50),
            focal_length: Some(26.0),
            make: Some("Google".into()),
            model: Some("Pixel 9".into()),
            ..Details::default()
        };
        assert_eq!(d.exposure_line(), "f/1.8   1/250 s   ISO 50   26 mm");
        assert_eq!(d.camera_line(), "PIXEL 9 · GOOGLE");
        let d = Details {
            make: Some("Canon".into()),
            model: Some("Canon EOS R6".into()),
            exposure: Some(2.0),
            ..Details::default()
        };
        assert_eq!(
            (d.camera_line().as_str(), d.exposure_line().as_str()),
            ("CANON EOS R6", "2 s")
        );
        assert_eq!(Details::default().exposure_line(), "");
    }

    #[test]
    fn reopening_keeps_the_library_and_a_newer_one_is_refused() {
        let f = std::env::temp_dir().join(format!("ddp-lib-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&f);
        Library::open(&f)
            .unwrap()
            .put("a", "x.jpg", false, 1, 1, None, &Metadata::default(), 1)
            .unwrap();
        assert_eq!(Library::open(&f).unwrap().count().unwrap(), (1, 0));
        Connection::open(&f)
            .unwrap()
            .pragma_update(None, "user_version", 99)
            .unwrap();
        assert!(Library::open(&f).is_err());
        for ext in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", f.display()));
        }
    }
}
