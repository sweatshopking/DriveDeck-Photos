// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The library: one SQLite file with every photo and video of every account, and what was read
//! from each (when and where it was taken, the camera…). It only ever mirrors the services: losing
//! it loses nothing, the next scan builds it again.

pub mod choices;
pub mod cloud;
pub mod compared;
pub mod marks;
pub mod nextcloud;
pub mod people;
pub mod read;
pub mod results;
pub mod scan;
pub mod seen;
pub mod sorted;
pub mod twins;
pub mod yours;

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
", "
-- what each spot is called (thousandths of a degree: photos taken close together share one).
-- list: which place list named it. exact: OpenStreetMap's answer, NULL = never asked, '' = nothing there
CREATE TABLE spots (
    lat INTEGER NOT NULL,
    lon INTEGER NOT NULL,
    list INTEGER NOT NULL DEFAULT 0,
    town TEXT NOT NULL DEFAULT '',
    near TEXT NOT NULL DEFAULT '',
    words TEXT NOT NULL DEFAULT '',
    exact TEXT,
    exact_words TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (lat, lon)
) WITHOUT ROWID;
", "
-- a photo's number is never given to another one: what's picked, on screen or about to be deleted
-- goes by it
CREATE TABLE items_new (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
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
INSERT INTO items_new (id, account, path, video, size, modified, remote_id, taken, taken_text, latitude, longitude, make, model, lens, f_number, exposure, iso, focal_length, width, height, orientation, hdr, meta_version)
    SELECT id, account, path, video, size, modified, remote_id, taken, taken_text, latitude, longitude, make, model, lens, f_number, exposure, iso, focal_length, width, height, orientation, hdr, meta_version FROM items;
DROP TABLE items;
ALTER TABLE items_new RENAME TO items;
CREATE INDEX items_when ON items (COALESCE(taken, modified) DESC);
CREATE INDEX items_place ON items (latitude, longitude) WHERE latitude IS NOT NULL;
", "
-- the time on the clock where it was taken, whatever the zone: 9 in the morning stays 9 in the morning
UPDATE items SET taken = CAST(strftime('%s', substr(taken_text, 1, 19)) AS INTEGER) WHERE taken_text IS NOT NULL;
", "
-- how long a video is
ALTER TABLE items ADD COLUMN seconds REAL;
", "
-- faces, once People is turned on: where in the photo (in parts of it), what they're like, whose
CREATE TABLE faces (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    item INTEGER NOT NULL,
    x REAL NOT NULL, y REAL NOT NULL, w REAL NOT NULL, h REAL NOT NULL,
    sure REAL NOT NULL,
    like BLOB NOT NULL,
    grp INTEGER
);
CREATE INDEX faces_item ON faces (item);
CREATE INDEX faces_grp ON faces (grp);
-- the photos that were looked at, as they were then
CREATE TABLE faced (item INTEGER PRIMARY KEY, version INTEGER NOT NULL, modified INTEGER NOT NULL);
", "
-- for finding duplicates: what a file is, byte for byte, and what it looks like (after how
-- looks were taken then; nothing more: nothing to tell it by), as it was then
CREATE TABLE compared (
    item INTEGER PRIMARY KEY,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    sum BLOB,
    look BLOB
);
", "
-- photos that move, and what belongs together: a burst, a Live Photo and its video. And stars
ALTER TABLE items ADD COLUMN moves INTEGER NOT NULL DEFAULT 0;
ALTER TABLE items ADD COLUMN burst TEXT;
ALTER TABLE items ADD COLUMN pair TEXT;
ALTER TABLE items ADD COLUMN stars INTEGER;
", "
-- what's in a photo, for search: a row of numbers, as it was then (empty: it can't be read)
CREATE TABLE seen (
    item INTEGER PRIMARY KEY,
    version INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    row BLOB NOT NULL
);
", "
-- the words a photo's notes sort it under, one a line
ALTER TABLE items ADD COLUMN tags TEXT;
CREATE INDEX items_marked ON items(id) WHERE stars IS NOT NULL OR tags IS NOT NULL;
", "
-- pets too, and people told apart better: all looked at again, so that old mix-ups don't stay
-- (the names, and what those named look like, are in yours)
DELETE FROM faces;
DELETE FROM faced;
ALTER TABLE faces ADD COLUMN kind INTEGER NOT NULL DEFAULT 0;
", "
-- results that other computers know too (library/results.rs): which part of this one's they're in
-- ('': they came from another), and the parts of others that were read
CREATE TABLE shared (
    item INTEGER NOT NULL,
    kind INTEGER NOT NULL,
    version INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    part TEXT NOT NULL,
    photo INTEGER NOT NULL,
    PRIMARY KEY (item, kind)
) WITHOUT ROWID;
CREATE TABLE parts (
    account TEXT NOT NULL,
    name TEXT NOT NULL,
    stamp TEXT NOT NULL,
    waiting INTEGER NOT NULL,
    here TEXT NOT NULL,
    PRIMARY KEY (account, name)
) WITHOUT ROWID;
", "
-- photos that are only online (library/cloud.rs): each account's own list, where the next look at
-- what changed starts, and what just went from this computer
ALTER TABLE items ADD COLUMN online INTEGER NOT NULL DEFAULT 0;
CREATE TABLE cloud (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    parent TEXT NOT NULL,
    name TEXT NOT NULL,
    photo INTEGER NOT NULL,
    video INTEGER NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    taken INTEGER,
    latitude REAL,
    longitude REAL,
    make TEXT,
    model TEXT,
    f_number REAL,
    exposure REAL,
    iso INTEGER,
    focal_length REAL,
    width INTEGER,
    height INTEGER,
    orientation INTEGER,
    seconds REAL,
    PRIMARY KEY (account, id)
) WITHOUT ROWID;
CREATE TABLE clouds (account TEXT PRIMARY KEY, next TEXT NOT NULL, top TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE cloud_held (
    account TEXT NOT NULL,
    path TEXT NOT NULL,
    until INTEGER NOT NULL,
    PRIMARY KEY (account, path)
) WITHOUT ROWID;
", "
-- was an account's online list read to its end once? (Till then it's read on from where it got to.)
ALTER TABLE clouds ADD COLUMN done INTEGER NOT NULL DEFAULT 1;
CREATE INDEX cloud_folder ON cloud (account, parent, name COLLATE NOCASE);
", "
-- what was deleted online: OneDrive's recycle bin has it for a while, and can't be asked what it has
CREATE TABLE cloud_bin (
    account TEXT NOT NULL,
    id TEXT NOT NULL,
    parent TEXT NOT NULL,
    name TEXT NOT NULL,
    photo INTEGER NOT NULL,
    video INTEGER NOT NULL,
    size INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    gone INTEGER NOT NULL,
    PRIMARY KEY (account, id)
) WITHOUT ROWID;
", "
-- of one that was moved or deleted in Photos: how it was, and how the online list has it since. It's
-- held for as long as the list still has it so
ALTER TABLE cloud_held ADD COLUMN size INTEGER;
ALTER TABLE cloud_held ADD COLUMN modified INTEGER;
ALTER TABLE cloud_held ADD COLUMN seen_size INTEGER;
ALTER TABLE cloud_held ADD COLUMN seen_modified INTEGER;
", "
-- where it was when it was deleted: a folder above it may get another name since
ALTER TABLE cloud_bin ADD COLUMN path TEXT;
", "
-- the words in a photo (library/read.rs), as it was then. told: how it was told whether it's a receipt
CREATE TABLE texts (
    item INTEGER PRIMARY KEY,
    version INTEGER NOT NULL,
    modified INTEGER NOT NULL,
    lines TEXT NOT NULL,
    told INTEGER NOT NULL,
    receipt INTEGER NOT NULL
);
", "
-- Nextcloud: how a folder was when all in it was read; the favourites both sides agreed on ('' says that
-- they were joined once); and which photos without a date were asked for it
CREATE TABLE cloud_etags (account TEXT NOT NULL, id TEXT NOT NULL, etag TEXT NOT NULL,
    PRIMARY KEY (account, id)) WITHOUT ROWID;
CREATE TABLE cloud_hearts (account TEXT NOT NULL, id TEXT NOT NULL,
    PRIMARY KEY (account, id)) WITHOUT ROWID;
CREATE TABLE cloud_read (account TEXT NOT NULL, id TEXT NOT NULL, size INTEGER NOT NULL, modified INTEGER NOT NULL,
    PRIMARY KEY (account, id)) WITHOUT ROWID;
-- photos that are the same as another one, in another account (library/twins.rs)
CREATE TABLE twins (item INTEGER PRIMARY KEY, of INTEGER NOT NULL);
CREATE INDEX twins_of ON twins (of);
", "
-- what kind of photo it looks like (engine/category.rs). None: not told yet
ALTER TABLE seen ADD COLUMN kind INTEGER;
", "
-- Quick sort (library/sorted.rs): what was said of a photo, as it was then
CREATE TABLE sorted (
    item INTEGER PRIMARY KEY,
    account TEXT NOT NULL,
    path TEXT NOT NULL,
    size INTEGER NOT NULL,
    bin INTEGER NOT NULL
);
"];

/// What a spot is called, as kept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SpotNames {
    pub list: i64,
    pub town: String,
    pub near: String,
    pub words: String,
    pub exact: Option<String>,
    pub exact_words: String,
}

pub struct Library {
    db: Connection,
}

/// One row of the timeline.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Item {
    pub id: i64,
    pub account: String,
    pub path: String,
    pub video: bool,
    pub size: u64,
    /// When the file was changed last.
    pub modified: i64,
    pub when: i64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub hdr: Option<Hdr>,
    /// EXIF orientation: 5-8 mean the picture is shown turned, so width and height swap.
    pub orientation: Option<u32>,
    /// How long a video is, when it says.
    pub seconds: Option<f64>,
    /// It has a few seconds of video inside.
    pub moves: bool,
    /// What it belongs with: the shots of a burst, a Live Photo's other half.
    pub burst: Option<String>,
    pub pair: Option<String>,
    pub model: Option<String>,
    /// `when` is when it was taken, not only when the file was last changed.
    pub dated: bool,
    /// Only the day of `when` is known, not the time.
    pub only_day: bool,
    /// Not on this computer: only online.
    pub online: bool,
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

/// The names from column `i` on.
fn spot_names(r: &rusqlite::Row, i: usize) -> rusqlite::Result<SpotNames> {
    Ok(SpotNames {
        list: r.get(i)?,
        town: r.get(i + 1)?,
        near: r.get(i + 2)?,
        words: r.get(i + 3)?,
        exact: r.get(i + 4)?,
        exact_words: r.get(i + 5)?,
    })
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

/// A moment as this computer's clock shows it, counted like `Item::when`.
fn here(ts: i64) -> i64 {
    use chrono::{Offset, TimeZone};
    chrono::Local
        .timestamp_opt(ts, 0)
        .single()
        .map_or(ts, |t| ts + i64::from(t.offset().fix().local_minus_utc()))
}

/// When a photo or video is from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub when: i64,
    pub dated: bool,
    pub only_day: bool,
}

/// `taken`: what it says itself. `changed`: when the file was last changed, on this computer's clock.
pub fn moment(path: &str, taken: Option<i64>, changed: i64) -> Moment {
    const DAY: i64 = 86_400;
    let m = |when, dated, only_day| Moment {
        when,
        dated,
        only_day,
    };
    match (taken, whatsapp(path)) {
        (Some(t), _) => m(t, true, false),
        (None, None) => m(changed, false, false),
        // (the file is from that day: then it knows the time too)
        (None, Some((day, _))) if changed.div_euclid(DAY) == day => m(changed, true, false),
        // (around noon, in the order they came)
        (None, Some((day, n))) => m(day * DAY + DAY / 2 + n.min(DAY / 2 - 1), true, true),
    }
}

/// "IMG-20260101-WA0013.jpg", "VID-20210629-WA0000.mp4": WhatsApp takes everything out of what it sends, but its name
/// has the day it was sent, and which one of that day it is. The day is counted from 1970.
fn whatsapp(path: &str) -> Option<(i64, i64)> {
    let name = path.rsplit('/').next()?;
    // (some apps leave the first part out: "20230501-WA0003.jpg")
    let from = match name.get(..4) {
        Some(k) if k.eq_ignore_ascii_case("IMG-") || k.eq_ignore_ascii_case("VID-") => 4,
        _ => 0,
    };
    let (date, rest) = name.get(from..from + 8).zip(name.get(from + 8..))?;
    if !date.bytes().all(|b| b.is_ascii_digit()) || !rest.get(..3)?.eq_ignore_ascii_case("-WA") {
        return None;
    }
    let digits = rest[3..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    let day = chrono::NaiveDate::parse_from_str(date, "%Y%m%d").ok()?;
    // (WhatsApp is from 2009, and nothing is from the future; a day more for other time zones)
    let sane = chrono::Datelike::year(&day) >= 2009
        && day <= chrono::Local::now().date_naive() + chrono::Days::new(1);
    let nth = rest[3..3 + digits].parse().unwrap_or(i64::MAX);
    let day = day.and_time(chrono::NaiveTime::MIN).and_utc().timestamp() / 86_400;
    sane.then_some((day, nth))
}

impl Library {
    pub fn open(file: &Path) -> rusqlite::Result<Self> {
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        Self::setup(Connection::open(file)?)?.with_yours(&yours::beside(file).to_string_lossy())
    }

    /// For the start: a library that's damaged, or made by a newer version, is put aside and a new
    /// one begun, which the next scan fills. True when that happened.
    pub fn open_or_renew(file: &Path) -> (rusqlite::Result<Self>, bool) {
        use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
        let e = match Self::open(file) {
            Ok(l) => return (Ok(l), false),
            Err(e) => e,
        };
        let broken = matches!(e, rusqlite::Error::InvalidQuery)
            || matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase));
        if !broken {
            return (Err(e), false);
        }
        for end in ["", "-wal", "-shm"] {
            let name = |mid: &str| {
                let mut n = file.as_os_str().to_owned();
                n.push(mid);
                n.push(end);
                std::path::PathBuf::from(n)
            };
            let _ = std::fs::rename(name(""), name(".old"));
        }
        (Self::open(file), true)
    }

    pub fn in_memory() -> rusqlite::Result<Self> {
        Self::setup(Connection::open_in_memory()?)?.with_yours("")
    }

    fn setup(db: Connection) -> rusqlite::Result<Self> {
        // (a long scan or a big save elsewhere is waited for, rather than given up on)
        db.busy_timeout(std::time::Duration::from_secs(30))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let done: usize = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if done > MIGRATIONS.len() {
            // (a newer DriveDeck Photos made it: see `open_or_renew`)
            return Err(rusqlite::Error::InvalidQuery);
        }
        for (i, step) in MIGRATIONS.iter().enumerate().skip(done) {
            let tx = rusqlite::Transaction::new_unchecked(
                &db,
                rusqlite::TransactionBehavior::Immediate,
            )?;
            // (two windows starting at once: only one does it)
            let now: usize = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
            if now > i {
                continue;
            }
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
        // (the time on the clock where it was taken, counted as if it were UTC)
        let taken = m
            .taken
            .map(|t| t.naive_local())
            .or(m.taken_local)
            .map(|t| t.and_utc().timestamp());
        let taken_text = m.taken.map(|t| t.to_rfc3339()).or(m
            .taken_local
            .map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()));
        self.db.execute(
            "INSERT INTO items (account, path, video, size, modified, remote_id, taken, taken_text, latitude, longitude,
                 make, model, lens, f_number, exposure, iso, focal_length, width, height, orientation, hdr, meta_version, seconds,
                 moves, burst, pair, stars, tags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26, ?27, ?28)
             ON CONFLICT (account, path) DO UPDATE SET video = excluded.video, size = excluded.size,
                 modified = excluded.modified, remote_id = COALESCE(excluded.remote_id, remote_id), taken = excluded.taken,
                 taken_text = excluded.taken_text, latitude = excluded.latitude, longitude = excluded.longitude,
                 make = excluded.make, model = excluded.model, lens = excluded.lens, f_number = excluded.f_number,
                 exposure = excluded.exposure, iso = excluded.iso, focal_length = excluded.focal_length,
                 width = excluded.width, height = excluded.height, orientation = excluded.orientation,
                 hdr = excluded.hdr, meta_version = excluded.meta_version, seconds = excluded.seconds,
                 moves = excluded.moves, burst = excluded.burst, pair = excluded.pair, stars = excluded.stars, tags = excluded.tags, online = 0",
            params![
                account, path, video, size, modified, remote_id, taken, taken_text, m.latitude, m.longitude,
                m.make, m.model, m.lens, m.f_number, m.exposure, m.iso, m.focal_length, m.width, m.height,
                m.orientation, m.hdr.map(Hdr::as_str), meta_version, m.seconds,
                m.moves, m.burst, m.pair, m.stars,
                (!m.tags.is_empty()).then(|| m.tags.join("\n"))
            ],
        )?;
        Ok(())
    }

    /// Forgets one file.
    pub fn forget(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.hold_back(account, path)?;
        self.db.execute(
            "DELETE FROM items WHERE account = ?1 AND path = ?2",
            params![account, path],
        )?;
        Ok(())
    }

    pub fn id_of(&self, account: &str, path: &str) -> rusqlite::Result<Option<i64>> {
        self.db
            .query_row(
                "SELECT id FROM items WHERE account = ?1 AND path = ?2",
                params![account, path],
                |r| r.get(0),
            )
            .optional()
    }

    /// Has this account photos on this computer?
    pub fn has_files(&self, account: &str) -> rusqlite::Result<bool> {
        self.db
            .prepare("SELECT 1 FROM items WHERE account = ?1 AND online = 0 LIMIT 1")?
            .exists([account])
    }

    /// Has it photos, and are they all only online?
    pub fn all_online(&self, account: &str) -> bool {
        self.db
            .query_row(
                "SELECT MIN(online) FROM items WHERE account = ?1",
                [account],
                |r| r.get::<_, Option<bool>>(0),
            )
            .is_ok_and(|all| all == Some(true))
    }

    /// Where it is now: its account and path.
    pub fn place_of(&self, id: i64) -> rusqlite::Result<Option<(String, String)>> {
        self.db
            .query_row("SELECT account, path FROM items WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
    }

    /// A file has another path now: what's known of it stays.
    pub fn moved(&self, account: &str, from: &str, to: &str) -> rusqlite::Result<()> {
        self.hold_until_gone(account, from)?;
        // (other computers are told which one was here, if it's private)
        self.as_it_is(account, from)?;
        if from != to && self.id_of(account, from)?.is_some() {
            // (what was known of a photo that used to be there isn't true of this one, also when
            // nothing is known of this one)
            self.make_way(account, to)?;
        }
        self.db.execute(
            "UPDATE OR REPLACE items SET path = ?3 WHERE account = ?1 AND path = ?2",
            params![account, from, to],
        )?;
        self.yours_moved(account, from, to)
    }

    /// Forgets an account's files that weren't seen in its latest full listing. `skipped`: folders
    /// left out of it, which weren't looked at: what's known of them is kept for when they're back.
    pub fn forget_except(
        &self,
        account: &str,
        seen: &std::collections::HashSet<String>,
        skipped: &[String],
    ) -> rusqlite::Result<usize> {
        let mut gone = Vec::new();
        {
            let mut q = self
                .db
                .prepare("SELECT path FROM items WHERE account = ?1 AND online = 0")?;
            for p in q.query_map([account], |r| r.get::<_, String>(0))? {
                let p = p?;
                if !seen.contains(&p) && !crate::storage::sources::is_out(skipped, &p) {
                    gone.push(p);
                }
            }
        }
        // (no transaction of its own: a scan calls this inside its batch)
        for p in &gone {
            self.hold_back(account, p)?;
            self.db.execute(
                "DELETE FROM items WHERE account = ?1 AND path = ?2",
                params![account, p],
            )?;
        }
        Ok(gone.len())
    }

    /// The timeline, newest first.
    pub fn timeline(&self) -> rusqlite::Result<Vec<Item>> {
        let mut q = self.db.prepare(
            "SELECT id, account, path, video, size, taken, width, height, hdr, orientation, modified, seconds,
                 moves, burst, pair, model, online FROM items",
        )?;
        let mut all = q
            .query_map([], |r| {
                let path: String = r.get(2)?;
                let at = moment(&path, r.get(5)?, here(r.get(10)?));
                Ok(Item {
                    id: r.get(0)?,
                    account: r.get(1)?,
                    path,
                    video: r.get(3)?,
                    size: r.get(4)?,
                    modified: r.get(10)?,
                    when: at.when,
                    width: r.get(6)?,
                    height: r.get(7)?,
                    hdr: r
                        .get::<_, Option<String>>(8)?
                        .as_deref()
                        .and_then(Hdr::parse),
                    orientation: r.get(9)?,
                    seconds: r.get(11)?,
                    moves: r.get(12)?,
                    burst: r.get(13)?,
                    pair: r.get(14)?,
                    model: r.get(15)?,
                    dated: at.dated,
                    only_day: at.only_day,
                    online: r.get(16)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        all.sort_by_key(|i| std::cmp::Reverse((i.when, i.id)));
        Ok(all)
    }

    /// Where each item was taken, for those that say.
    pub fn coordinates(&self) -> rusqlite::Result<std::collections::HashMap<i64, (f64, f64)>> {
        let mut q = self.db.prepare(
            "SELECT id, latitude, longitude FROM items WHERE latitude IS NOT NULL AND longitude IS NOT NULL",
        )?;
        q.query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect()
    }

    /// Every spot that has names.
    pub fn spots(&self) -> rusqlite::Result<std::collections::HashMap<(i32, i32), SpotNames>> {
        let mut q = self
            .db
            .prepare("SELECT lat, lon, list, town, near, words, exact, exact_words FROM spots")?;
        q.query_map([], |r| Ok(((r.get(0)?, r.get(1)?), spot_names(r, 2)?)))?
            .collect()
    }

    pub fn spot(&self, (lat, lon): (i32, i32)) -> rusqlite::Result<Option<SpotNames>> {
        self.db
            .query_row(
                "SELECT list, town, near, words, exact, exact_words FROM spots WHERE lat = ?1 AND lon = ?2",
                [lat, lon],
                |r| spot_names(r, 0),
            )
            .optional()
    }

    /// Keeps the place list's names for a spot (what OpenStreetMap said stays).
    pub fn put_spot(
        &self,
        (lat, lon): (i32, i32),
        list: i64,
        p: &crate::places::Place,
    ) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO spots (lat, lon, list, town, near, words) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT (lat, lon) DO UPDATE SET list = excluded.list, town = excluded.town, near = excluded.near,
                 words = excluded.words",
            params![lat, lon, list, p.town, p.near, p.words],
        )?;
        Ok(())
    }

    /// Keeps OpenStreetMap's answer for a spot.
    pub fn put_exact(
        &self,
        (lat, lon): (i32, i32),
        e: &crate::lookup::Exact,
    ) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO spots (lat, lon, exact, exact_words) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (lat, lon) DO UPDATE SET exact = excluded.exact, exact_words = excluded.exact_words",
            params![lat, lon, e.name, e.words],
        )?;
        Ok(())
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
        // (the right to write from the start: waiting for it works then, halfway it wouldn't)
        let tx = rusqlite::Transaction::new_unchecked(
            &self.db,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let out = f(self)?;
        tx.commit()?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_broken_library_is_put_aside_and_begun_again() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("library.db");
        std::fs::write(&f, [7u8; 5000]).unwrap();
        let (lib, renewed) = Library::open_or_renew(&f);
        assert!(renewed && lib.unwrap().timeline().unwrap().is_empty());
        assert!(dir.path().join("library.db.old").exists());
        assert!(!Library::open_or_renew(&f).1, "and only once");
    }

    #[test]
    fn a_photo_keeps_the_time_on_the_clock_where_it_was_taken() {
        let lib = Library::in_memory().unwrap();
        let at = chrono::NaiveDate::from_ymd_opt(2026, 12, 14)
            .unwrap()
            .and_hms_opt(18, 0, 0)
            .unwrap();
        let plain = Metadata {
            taken_local: Some(at),
            ..Metadata::default()
        };
        let zoned = Metadata {
            taken: chrono::DateTime::parse_from_rfc3339("2026-12-14T18:00:00+13:00").ok(),
            ..Metadata::default()
        };
        lib.put("a", "1.jpg", false, 1, 5, None, &plain, 1).unwrap();
        lib.put("a", "2.jpg", false, 1, 5, None, &zoned, 1).unwrap();
        for i in lib.timeline().unwrap() {
            assert_eq!(i.when, at.and_utc().timestamp());
        }
    }

    #[test]
    fn whatsapp_says_the_day_in_the_name() {
        let at = |day: (i32, u32, u32), h, m, s| {
            let d = chrono::NaiveDate::from_ymd_opt(day.0, day.1, day.2).unwrap();
            d.and_hms_opt(h, m, s).unwrap().and_utc().timestamp()
        };
        let copied = at((2024, 5, 1), 9, 0, 0);
        let day = |path: &str| {
            let m = moment(path, None, copied);
            assert_eq!(m.only_day, m.dated, "{path}");
            m.dated.then(|| m.when.div_euclid(86_400) * 86_400)
        };
        let is = |d| Some(at(d, 0, 0, 0));
        assert_eq!(day("VID-20210629-WA0000.mp4"), is((2021, 6, 29)));
        assert_eq!(day("a/b/IMG-20260101-WA0013.jpg"), is((2026, 1, 1)));
        assert_eq!(day("20230501-WA0003.jpg"), is((2023, 5, 1)));
        // (a copy, or one that was edited)
        assert_eq!(day("IMG-20260101-WA0013 (1).jpg"), is((2026, 1, 1)));
        assert_eq!(day("img-20260101-wa0013_edited.jpeg"), is((2026, 1, 1)));
        // others, no day at all, and days that can't be
        for no in [
            "IMG-20260101-0013.jpg",
            "20230501-0003.jpg",
            "IMG-VID-20230501-WA0003.jpg",
            "WA.jpg",
            "IMG-20260101-WA.jpg",
            "MyIMG-20260101-WA0013.jpg",
            "IMG-20261341-WA0013.jpg",
            "IMG-20050101-WA0013.jpg",
            "IMG-29990101-WA0013.jpg",
            "IMG-2026010-WA0013.jpg",
            "IMG-2026\u{e9}101-WA0013.jpg",
            "IMG-20260101-WA0013.jpg/a.jpg",
        ] {
            assert_eq!(day(no), None, "{no}");
        }
        // what it says itself comes first
        let name = "IMG-20260101-WA0013.jpg";
        let own = at((2025, 12, 30), 8, 0, 0);
        let m = moment(name, Some(own), copied);
        assert_eq!((m.when, m.dated, m.only_day), (own, true, false));
        // the file is from that day: it knows the time too
        let same = at((2026, 1, 1), 23, 59, 0);
        let m = moment(name, None, same);
        assert_eq!((m.when, m.dated, m.only_day), (same, true, false));
        // in the order they came
        let nth = |n: &str| moment(&format!("IMG-20260101-WA{n}.jpg"), None, copied).when;
        assert!(nth("0000") < nth("0001") && nth("0099") < nth("0100"));
        let last = nth("99999999999999999999999");
        assert_eq!(last.div_euclid(86_400), same.div_euclid(86_400));
    }

    #[test]
    fn one_of_whatsapp_goes_to_its_day_wherever_it_is() {
        let lib = Library::in_memory().unwrap();
        let (none, copied) = (Metadata::default(), 1_714_550_000);
        for (path, video) in [
            ("IMG-20260101-WA0013.jpg", false),
            ("VID-20210629-WA0000.mp4", true),
            ("other.jpg", false),
        ] {
            // (as they are in a library from before)
            lib.put("a", path, video, 9, copied, None, &none, 1)
                .unwrap();
        }
        lib.db
            .execute("UPDATE items SET online = 1 WHERE video = 1", [])
            .unwrap();
        let all = lib.timeline().unwrap();
        let of = |i: &Item| (i.path.clone(), i.dated, i.only_day, i.modified == copied);
        assert_eq!(
            all.iter().map(of).collect::<Vec<_>>(),
            [
                ("IMG-20260101-WA0013.jpg".to_string(), true, true, true),
                ("other.jpg".to_string(), false, false, true),
                ("VID-20210629-WA0000.mp4".to_string(), true, true, true),
            ]
        );
    }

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
        let t = lib.timeline().unwrap();
        assert_eq!(
            t.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["new.jpg", "clip.mp4", "old.jpg"]
        );
        assert_eq!(
            t[0].when, 1_797_230_530,
            "by when taken on the clock there, not when the file changed"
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
        assert_eq!(lib.forget_except("acc", &seen, &[]).unwrap(), 2);
        assert_eq!(lib.count().unwrap(), (1, 0));
    }

    #[test]
    fn spots_keep_both_kinds_of_name() {
        let lib = Library::in_memory().unwrap();
        let place = |t: &str| crate::places::Place {
            town: t.into(),
            words: t.into(),
            ..Default::default()
        };
        let exact = crate::lookup::Exact {
            name: "The Pier".into(),
            words: "The Pier".into(),
        };
        assert_eq!(lib.spot((1, 2)).unwrap(), None);
        lib.put_spot((1, 2), 5, &place("Old")).unwrap();
        assert_eq!(
            lib.spot((1, 2)).unwrap().unwrap().exact,
            None,
            "never asked"
        );
        lib.put_exact((1, 2), &exact).unwrap();
        lib.put_spot((1, 2), 6, &place("New")).unwrap();
        let s = lib.spot((1, 2)).unwrap().unwrap();
        assert_eq!((s.list, s.town.as_str()), (6, "New"));
        assert_eq!(
            s.exact.as_deref(),
            Some("The Pier"),
            "a newer list keeps it"
        );
        assert_eq!(lib.spots().unwrap()[&(1, 2)], s);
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

    #[test]
    fn a_number_is_never_used_twice_and_old_libraries_keep_theirs() {
        // (a library from before that rule)
        let db = Connection::open_in_memory().unwrap();
        for m in &MIGRATIONS[..2] {
            db.execute_batch(m).unwrap();
        }
        db.pragma_update(None, "user_version", 2).unwrap();
        db.execute_batch(
            "INSERT INTO items (id, account, path, size, modified, make, meta_version)
             VALUES (3, 'a', 'x.jpg', 5, 6, 'Cam', 2), (7, 'a', 'y.jpg', 1, 2, NULL, 2)",
        )
        .unwrap();
        let lib = Library::setup(db).and_then(|l| l.with_yours("")).unwrap();
        let ids = || {
            let t = lib.timeline().unwrap();
            t.into_iter()
                .map(|i| (i.path, i.id))
                .collect::<HashMap<_, _>>()
        };
        assert_eq!(
            ids(),
            HashMap::from([("x.jpg".into(), 3), ("y.jpg".into(), 7)])
        );
        assert_eq!(lib.known("a", "x.jpg").unwrap(), Some((5, 6, 2)));
        assert_eq!(
            lib.details(3).unwrap().unwrap().make.as_deref(),
            Some("Cam")
        );
        lib.forget("a", "y.jpg").unwrap();
        lib.put("a", "z.jpg", false, 1, 2, None, &Metadata::default(), 2)
            .unwrap();
        assert!(ids()["z.jpg"] > 7, "7 was y.jpg's");
        // renamed: the same photo, the same number
        lib.moved("a", "x.jpg", "w.jpg").unwrap();
        assert_eq!(ids()["w.jpg"], 3);
    }
}
