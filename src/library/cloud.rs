// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What an account holds online: its photos, and the folders they're in, as OneDrive lists them.
//! Those that aren't on this computer are items like any other, marked `online`: a heart, a name or
//! an album stays with a photo when its folder is synced to this computer, or isn't any more.

use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use super::{Library, choices};
use crate::engine::metadata::Metadata;

/// How long a photo that just went from this computer isn't brought back from the online list:
/// deleted here, it's gone there too once OneDrive has synced.
const HOLD: i64 = 20 * 60;
/// The list was seen without it. (No file is this big.)
const NOT_THERE: (i64, i64) = (-1, -1);

/// One thing of the online list.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cloud {
    pub id: String,
    pub parent: String,
    pub name: String,
    /// What a photo or video is; None: a folder.
    pub photo: Option<Photo>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Photo {
    pub video: bool,
    pub size: u64,
    pub modified: i64,
    pub about: Metadata,
}

// (made by the page of a list, and gone again)
#[allow(clippy::large_enum_variant)]
pub enum News {
    Is(Cloud),
    /// Deleted: it's in OneDrive's recycle bin.
    Gone(String),
    /// It's there, but isn't anything Photos shows.
    Other(String),
}

/// How long OneDrive keeps what's deleted.
const KEPT: i64 = 30 * 24 * 3600;

/// Something in OneDrive's recycle bin: a photo, or a folder that was deleted with photos in it.
#[derive(Debug, Clone, PartialEq)]
pub struct InBin {
    pub far: Far,
    pub path: String,
    pub gone: i64,
    pub folder: Option<Inside>,
}

/// A photo that's only online.
#[derive(Debug, Clone, PartialEq)]
pub struct Far {
    pub account: String,
    pub id: String,
    pub name: String,
    pub size: u64,
    pub modified: i64,
    pub video: bool,
}

/// Only online, its id there, size and time, and which of its details aren't known: when, where,
/// how wide, how it lies, the camera, how long.
type Had = (bool, Option<String>, u64, i64, [bool; 6]);

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What a folder of the online list holds: photos, videos and their bytes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Inside {
    pub photos: usize,
    pub videos: usize,
    pub bytes: u64,
}

const PHOTOS: &str = "SELECT id, parent, name, photo, video, size, modified, taken, latitude, longitude, make, model, f_number,
     exposure, iso, focal_length, width, height, orientation, seconds FROM cloud WHERE account = ?1";

/// A photo of the list, from a row of `PHOTOS`.
fn photo_of(
    r: &rusqlite::Row,
    id: String,
    parent: String,
    name: String,
) -> rusqlite::Result<Cloud> {
    let about = Metadata {
        taken_local: r
            .get::<_, Option<i64>>(7)?
            .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
            .map(|t| t.naive_utc()),
        latitude: r.get(8)?,
        longitude: r.get(9)?,
        make: r.get(10)?,
        model: r.get(11)?,
        f_number: r.get(12)?,
        exposure: r.get(13)?,
        iso: r.get(14)?,
        focal_length: r.get(15)?,
        width: r.get(16)?,
        height: r.get(17)?,
        orientation: r.get(18)?,
        seconds: r.get(19)?,
        ..Metadata::default()
    };
    Ok(Cloud {
        id,
        parent,
        name,
        photo: Some(Photo {
            video: r.get(4)?,
            size: r.get::<_, i64>(5)?.max(0) as u64,
            modified: r.get(6)?,
            about,
        }),
    })
}

impl Library {
    /// Where the next look at the list goes on, and the top folder.
    pub fn cloud_from(&self, account: &str) -> rusqlite::Result<Option<(String, String)>> {
        self.db
            .query_row(
                "SELECT next, top FROM clouds WHERE account = ?1",
                [account],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
    }

    /// Was the whole list read once?
    pub fn cloud_done(&self, account: &str) -> rusqlite::Result<bool> {
        self.db
            .query_row(
                "SELECT done FROM clouds WHERE account = ?1",
                [account],
                |r| r.get(0),
            )
            .optional()
            .map(|d| d.unwrap_or(false))
    }

    /// The names of the photos in a folder of the list, in order.
    pub fn cloud_names(&self, account: &str, parent: &str) -> rusqlite::Result<Vec<String>> {
        self.db
            .prepare_cached(
                "SELECT name FROM cloud WHERE account = ?1 AND parent = ?2 AND photo = 1
                 ORDER BY name COLLATE NOCASE",
            )?
            .query_map([account, parent], |r| r.get(0))?
            .collect()
    }

    /// The folder of one of the list, and its name.
    pub fn cloud_at(&self, account: &str, id: &str) -> rusqlite::Result<Option<(String, String)>> {
        self.db
            .prepare_cached("SELECT parent, name FROM cloud WHERE account = ?1 AND id = ?2")?
            .query_row([account, id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
    }

    /// The list was read up to there. `done`: to its end.
    pub fn set_cloud_from(
        &self,
        account: &str,
        next: &str,
        top: &str,
        done: bool,
    ) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT INTO clouds (account, next, top, done) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (account) DO UPDATE SET next = excluded.next, top = excluded.top,
                 done = MAX(done, excluded.done)",
            params![account, next, top, done],
        )?;
        Ok(())
    }

    /// Forgets an account's online list. What it showed stays until `join_cloud`.
    pub fn forget_cloud(&self, account: &str) -> rusqlite::Result<()> {
        self.db
            .execute("DELETE FROM clouds WHERE account = ?1", [account])?;
        for table in ["cloud", "cloud_etags", "cloud_read"] {
            self.db.execute(
                &format!("DELETE FROM {table} WHERE account = ?1"),
                [account],
            )?;
        }
        Ok(())
    }

    /// The server is another one, or was set up anew: nothing there has the id it had.
    pub fn new_ids(&self, account: &str) -> rusqlite::Result<()> {
        self.batch(|l| {
            l.db.execute(
                "UPDATE items SET remote_id = NULL WHERE account = ?1 AND online = 1",
                [account],
            )?;
            l.db.execute("DELETE FROM cloud_hearts WHERE account = ?1", [account])
                .map(|_| ())
        })
    }

    pub fn cloud_news(&self, account: &str, news: &[News]) -> rusqlite::Result<()> {
        self.batch(|l| {
            l.db.prepare_cached("DELETE FROM cloud_bin WHERE gone < ?1")?
                .execute([now() - KEPT])?;
            // (before any of the news: that's how the library knows them)
            let mut was_at: HashMap<&str, String> = HashMap::new();
            for n in news {
                if let News::Gone(id) = n
                    && let Some(p) = l.cloud_path(account, id)?
                {
                    was_at.insert(id, p);
                }
            }
            let mut returned: Vec<(&Cloud, String)> = Vec::new();
            let mut bin = l.db.prepare_cached(
                "INSERT OR REPLACE INTO cloud_bin (account, id, parent, name, photo, video, size, modified, gone, path)
                 SELECT account, id, parent, name, photo, video, size, modified, ?3, ?4 FROM cloud WHERE account = ?1 AND id = ?2",
            )?;
            let mut binned = l
                .db
                .prepare_cached("SELECT path FROM cloud_bin WHERE account = ?1 AND id = ?2")?;
            let mut back = l
                .db
                .prepare_cached("DELETE FROM cloud_bin WHERE account = ?1 AND id = ?2")?;
            let mut put = l.db.prepare_cached(
                "INSERT INTO cloud (account, id, parent, name, photo, video, size, modified, taken, latitude, longitude,
                     make, model, f_number, exposure, iso, focal_length, width, height, orientation, seconds)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21)
                 ON CONFLICT (account, id) DO UPDATE SET parent = excluded.parent, name = excluded.name, photo = excluded.photo,
                     video = excluded.video, size = excluded.size, modified = excluded.modified, taken = excluded.taken,
                     latitude = excluded.latitude, longitude = excluded.longitude, make = excluded.make, model = excluded.model,
                     f_number = excluded.f_number, exposure = excluded.exposure, iso = excluded.iso,
                     focal_length = excluded.focal_length, width = excluded.width, height = excluded.height,
                     orientation = excluded.orientation, seconds = excluded.seconds",
            )?;
            let mut gone = l
                .db
                .prepare_cached("DELETE FROM cloud WHERE account = ?1 AND id = ?2")?;
            for n in news {
                match n {
                    News::Gone(id) => {
                        bin.execute(params![account, id, now(), was_at.get(id.as_str())])?;
                        gone.execute([account, id])?;
                    }
                    News::Other(id) => {
                        gone.execute([account, id])?;
                        back.execute([account, id])?;
                    }
                    News::Is(c) => {
                        let p = c.photo.clone().unwrap_or_default();
                        let m = &p.about;
                        let was = binned
                            .query_row([account, &c.id], |r| r.get::<_, Option<String>>(0))
                            .optional()?;
                        if let Some(was) = was.flatten() {
                            returned.push((c, was));
                        }
                        back.execute([account, &c.id])?;
                        put.execute(params![
                            account,
                            c.id,
                            c.parent,
                            c.name,
                            c.photo.is_some(),
                            p.video,
                            p.size as i64,
                            p.modified,
                            m.taken_local.map(|t| t.and_utc().timestamp()),
                            m.latitude,
                            m.longitude,
                            m.make,
                            m.model,
                            m.f_number,
                            m.exposure,
                            m.iso,
                            m.focal_length,
                            m.width,
                            m.height,
                            m.orientation,
                            m.seconds
                        ])?;
                    }
                }
            }
            // (brought back in a folder that has another name now: what's yours goes along)
            for (c, was) in returned {
                if let Some(p) = &c.photo
                    && let Some(to) = l.cloud_path(account, &c.id)?
                    && to != was
                {
                    l.back_elsewhere(account, &was, &to, (p.size as i64, p.modified))?;
                }
            }
            Ok(())
        })
    }

    /// Where one of the list is, by its folders' names now.
    pub fn cloud_path(&self, account: &str, id: &str) -> rusqlite::Result<Option<String>> {
        let Some((_, top)) = self.cloud_from(account)? else {
            return Ok(None);
        };
        let mut up = self
            .db
            .prepare_cached("SELECT parent, name FROM cloud WHERE account = ?1 AND id = ?2")?;
        let (mut path, mut at) = (String::new(), id.to_string());
        for _ in 0..200 {
            if at == top {
                return Ok((!path.is_empty()).then_some(path));
            }
            let one = up
                .query_row([account, &at], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })
                .optional()?;
            let Some((parent, name)) = one else {
                return Ok(None);
            };
            path = match path.is_empty() {
                true => name,
                false => format!("{name}/{path}"),
            };
            at = parent;
        }
        Ok(None)
    }

    /// Every folder of the online list by its path, with what's in it and in the folders in it.
    pub fn cloud_folders(&self, account: &str) -> rusqlite::Result<BTreeMap<String, Inside>> {
        let Some((_, top)) = self.cloud_from(account)? else {
            return Ok(BTreeMap::new());
        };
        let mut folders: HashMap<String, (String, String)> = HashMap::new();
        for r in self
            .db
            .prepare("SELECT id, parent, name FROM cloud WHERE account = ?1 AND photo = 0")?
            .query_map([account], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        {
            let (id, at) = r?;
            folders.insert(id, at);
        }
        let mut held: HashMap<String, Inside> = HashMap::new();
        for r in self
            .db
            .prepare(
                "SELECT parent, SUM(video = 0), SUM(video = 1), SUM(size) FROM cloud
                 WHERE account = ?1 AND photo = 1 GROUP BY parent",
            )?
            .query_map([account], |r| {
                let n = |i| r.get::<_, i64>(i).map(|n| n.max(0));
                Ok((
                    r.get(0)?,
                    Inside {
                        photos: n(1)? as usize,
                        videos: n(2)? as usize,
                        bytes: n(3)? as u64,
                    },
                ))
            })?
        {
            let (id, inside) = r?;
            held.insert(id, inside);
        }
        let mut out: BTreeMap<String, Inside> = BTreeMap::new();
        for id in folders.keys() {
            // (up to the top; one that never gets there isn't told)
            let (mut names, mut at) = (Vec::new(), id);
            while *at != top && names.len() < 100 {
                let Some((up, name)) = folders.get(at) else {
                    break;
                };
                names.push(name.as_str());
                at = up;
            }
            if *at != top || names.is_empty() {
                continue;
            }
            names.reverse();
            let here = held.get(id).copied().unwrap_or_default();
            for n in 1..=names.len() {
                let all = out.entry(names[..n].join("/")).or_default();
                all.photos += here.photos;
                all.videos += here.videos;
                all.bytes += here.bytes;
            }
        }
        Ok(out)
    }

    /// What OneDrive's recycle bin has of an account, as far as Photos saw it go: each photo by
    /// itself, and those that went with their folder as that folder. Not what's back at its place
    /// (written over, or put there again), and nothing private.
    pub fn in_cloud_bin(&self, account: &str) -> rusqlite::Result<Vec<InBin>> {
        let Some((_, top)) = self.cloud_from(account)? else {
            return Ok(Vec::new());
        };
        struct Row {
            parent: String,
            name: String,
            photo: bool,
            video: bool,
            size: u64,
            modified: i64,
            gone: Option<i64>,
            was: Option<String>,
        }
        let row = |r: &rusqlite::Row| {
            Ok((
                r.get::<_, String>(0)?,
                Row {
                    parent: r.get(1)?,
                    name: r.get(2)?,
                    photo: r.get(3)?,
                    video: r.get(4)?,
                    size: r.get::<_, i64>(5)?.max(0) as u64,
                    modified: r.get(6)?,
                    gone: r.get(7)?,
                    was: r.get(8)?,
                },
            ))
        };
        let gone: HashMap<String, Row> = self
            .db
            .prepare(
                "SELECT id, parent, name, photo, video, size, modified, gone, path FROM cloud_bin
                 WHERE account = ?1 AND gone >= ?2",
            )?
            .query_map(params![account, now() - KEPT], row)?
            .collect::<Result<_, _>>()?;
        if gone.is_empty() {
            return Ok(Vec::new());
        }
        let folders: HashMap<String, Row> = self
            .db
            .prepare(
                "SELECT id, parent, name, photo, video, size, modified, NULL, NULL FROM cloud
                 WHERE account = ?1 AND photo = 0",
            )?
            .query_map([account], row)?
            .collect::<Result<_, _>>()?;
        // (its path, and the topmost folder above it that's gone too)
        let place = |r: &Row| -> Option<(String, Option<String>)> {
            let (mut path, mut at, mut with) = (r.name.clone(), r.parent.clone(), None);
            for _ in 0..200 {
                if at == top {
                    return (!path.starts_with('.') && !path.contains("/."))
                        .then_some((path, with));
                }
                let up = match gone.get(&at) {
                    Some(up) => {
                        with = Some(at);
                        up
                    }
                    None => folders.get(&at)?,
                };
                path = format!("{}/{path}", up.name);
                at = up.parent.clone();
            }
            None
        };
        let private = self.private_in_bin()?;
        let mut taken = self
            .db
            .prepare_cached("SELECT 1 FROM items WHERE account = ?1 AND path = ?2")?;
        let mut held: HashMap<String, Inside> = HashMap::new();
        let mut count = |folder: String, r: &Row| {
            let i = held.entry(folder).or_default();
            i.photos += usize::from(!r.video);
            i.videos += usize::from(r.video);
            i.bytes += r.size;
        };
        let mut all = Vec::new();
        let item = |id: &str, r: &Row, path: String| InBin {
            far: Far {
                account: account.into(),
                id: id.into(),
                name: r.name.clone(),
                size: r.size,
                modified: r.modified,
                video: r.video,
            },
            path,
            gone: r.gone.unwrap_or_default(),
            folder: (!r.photo).then(Inside::default),
        };
        for (id, r) in &gone {
            let Some((path, with)) = place(r) else {
                continue;
            };
            if r.photo {
                let hidden = |p: &String| private.contains(&(account.to_string(), p.clone()));
                if hidden(&path) || r.was.as_ref().is_some_and(hidden) {
                    continue;
                }
                if let Some(folder) = with {
                    count(folder, r);
                } else if !taken.exists(params![account, path])? {
                    all.push(item(id, r, path));
                }
            } else if with.is_none() {
                all.push(item(id, r, path));
            }
        }
        // (OneDrive may tell of the folder only: what was in it is still in the list then)
        if gone.values().any(|r| !r.photo) {
            let mut q = self.db.prepare(
                "SELECT id, parent, name, photo, video, size, modified, NULL, NULL FROM cloud
                 WHERE account = ?1 AND photo = 1",
            )?;
            for r in q.query_map([account], row)? {
                let (_, r) = r?;
                if let Some((path, Some(folder))) = place(&r)
                    && !private.contains(&(account.to_string(), path))
                {
                    count(folder, &r);
                }
            }
        }
        for i in &mut all {
            if i.folder.is_some() {
                i.folder = Some(held.get(&i.far.id).copied().unwrap_or_default());
            }
        }
        // (a folder of other things is none of Photos')
        all.retain(|i| i.folder.is_none_or(|f| f.photos + f.videos > 0));
        all.sort_by(|a, b| b.gone.cmp(&a.gone).then_with(|| a.path.cmp(&b.path)));
        Ok(all)
    }

    /// OneDrive's recycle bin doesn't have it any more.
    pub fn not_in_cloud_bin(&self, account: &str, id: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "DELETE FROM cloud_bin WHERE account = ?1 AND id = ?2",
            [account, id],
        )?;
        Ok(())
    }

    fn cloud_photos(&self, account: &str, top: &str) -> rusqlite::Result<Vec<(String, Cloud)>> {
        let mut folders: HashMap<String, (String, String)> = HashMap::new();
        let mut photos = Vec::new();
        let mut q = self.db.prepare(PHOTOS)?;
        let mut rows = q.query([account])?;
        while let Some(r) = rows.next()? {
            let (id, parent, name): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if !r.get::<_, bool>(3)? {
                folders.insert(id, (parent, name));
                continue;
            }
            photos.push(photo_of(r, id, parent, name)?);
        }
        // (each folder's path once: most hold many photos)
        let mut paths: HashMap<String, Option<String>> =
            HashMap::from([(top.to_string(), Some(String::new()))]);
        let mut path_of = |id: &str| -> Option<String> {
            let mut up = Vec::new();
            let mut at = id.to_string();
            let mut path = loop {
                if let Some(p) = paths.get(&at) {
                    break p.clone();
                }
                // (never round in circles)
                if up.len() > 200 {
                    break None;
                }
                match folders.get(&at) {
                    Some((parent, name)) => {
                        up.push((at.clone(), name.clone()));
                        at = parent.clone();
                    }
                    None => break None,
                }
            };
            for (id, name) in up.into_iter().rev() {
                path = path
                    .filter(|_| !name.starts_with('.'))
                    .map(|p| format!("{p}{name}/"));
                paths.insert(id, path.clone());
            }
            path
        };
        Ok(photos
            .into_iter()
            .filter(|p| !p.name.starts_with('.'))
            .filter_map(|p| Some((format!("{}{}", path_of(&p.parent)?, p.name), p)))
            .collect())
    }

    /// Shows what's online and not on this computer, and forgets what isn't online any more.
    /// `whole`: the list is all there (else nothing is forgotten). Says whether anything changed.
    pub fn join_cloud(
        &self,
        account: &str,
        top: &str,
        root: &Path,
        skip: &[String],
        whole: bool,
    ) -> rusqlite::Result<bool> {
        let photos = self.cloud_photos(account, top)?;
        self.batch(|l| {
            let mut changed = false;
            let before = |l: &Library| -> rusqlite::Result<HashMap<String, Had>> {
                l.db.prepare(
                    "SELECT path, online, remote_id, size, modified, taken IS NULL, latitude IS NULL, width IS NULL,
                         orientation IS NULL, make IS NULL, seconds IS NULL FROM items WHERE account = ?1",
                )?
                .query_map([account], |r| {
                    Ok((
                        r.get(0)?,
                        (
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)?.max(0) as u64,
                            r.get(4)?,
                            [
                                r.get(5)?,
                                r.get(6)?,
                                r.get(7)?,
                                r.get(8)?,
                                r.get(9)?,
                                r.get(10)?,
                            ],
                        ),
                    ))
                })?
                .collect()
            };
            let mut known = before(l)?;
            // moved or renamed online: the same photo, with all that's yours
            let was: HashMap<&str, &str> = known
                .iter()
                .filter(|(_, k)| k.0)
                .filter_map(|(p, k)| Some((k.1.as_deref()?, p.as_str())))
                .collect();
            // (also when two changed names, or one took the name another had. A new one in the place
            // of one that's gone is taken for it: other apps save a photo that way, and a private
            // one must stay private)
            // (a Nextcloud server that was set up anew counts its files from the start: the same id at
            // another place is the same photo only if it's like it, or if nothing is where that one was)
            let own_ids = !drivedeck_core::nextcloud::is_id(account);
            let listed: HashSet<&str> = photos.iter().map(|p| p.0.as_str()).collect();
            let like = |path: &str, c: &Cloud| {
                known.get(path).map(|k| (k.2, k.3)) == c.photo.as_ref().map(|p| (p.size, p.modified))
            };
            let mut unsure = HashSet::new();
            let moved: Vec<(String, String)> = photos
                .iter()
                .filter(|(path, _)| known.get(path).is_none_or(|k| k.0))
                .filter_map(|(path, p)| {
                    let from = was.get(p.id.as_str()).filter(|f| *f != path)?;
                    if !own_ids && listed.contains(from) && !like(from, p) {
                        // (should it be that one after all, moved and changed since: private too)
                        if !like(path, p) && l.is_private(account, from).unwrap_or(true) {
                            unsure.insert(path.clone());
                        }
                        return None;
                    }
                    Some((from.to_string(), path.clone()))
                })
                .collect();
            // (all of them out of the way first)
            let way = |n: usize| format!("\u{1}moving {n}");
            for (n, (from, _)) in moved.iter().enumerate() {
                l.moved(account, from, &way(n))?;
                // (it's the list itself that says so: what it has there now is another one)
                l.let_back(account, from)?;
            }
            for (n, (_, to)) in moved.iter().enumerate() {
                l.moved(account, &way(n), to)?;
                l.let_back(account, &way(n))?;
                changed = true;
            }
            if changed {
                known = before(l)?;
            }
            let held = l.held(account, &photos, whole)?;
            let told = l.told_private(account)?;
            // private ones that aren't where they were, as far as this list knows: what's just like
            // one of them may be it, moved by another computer
            let has: HashMap<&str, (u64, i64)> = photos
                .iter()
                .filter_map(|(path, c)| c.photo.as_ref().map(|p| (path.as_str(), (p.size, p.modified))))
                .collect();
            let lost: HashSet<(u64, i64)> = l
                .private_files(account)?
                .into_iter()
                .filter(|f| has.get(f.path.as_str()) != Some(&f.like))
                .map(|f| f.like)
                .collect();
            let all_read = whole || l.cloud_done(account)?;
            let mut there = HashSet::with_capacity(photos.len());
            for (path, c) in &photos {
                let Some(p) = &c.photo else { continue };
                if crate::storage::sources::is_out(skip, path) {
                    continue;
                }
                match known.get(path) {
                    // (on this computer: the file says more than the list does)
                    Some((false, ..)) => continue,
                    Some((true, id, size, modified, lacks))
                        if id.as_deref() == Some(&c.id)
                            && (*size, *modified) == (p.size, p.modified) =>
                    {
                        there.insert(path.as_str());
                        // (listed before OneDrive had looked at it: what it found since)
                        let m = &p.about;
                        let told = [
                            m.taken_local.is_some(),
                            m.latitude.is_some(),
                            m.width.is_some(),
                            m.orientation.is_some(),
                            m.make.is_some(),
                            m.seconds.is_some(),
                        ];
                        if lacks.iter().zip(told).any(|(l, t)| *l && t) {
                            l.fill_in(account, path, m)?;
                            changed = true;
                        }
                        continue;
                    }
                    // (one that just came is the next scan's to read)
                    None if held.contains(path) || root.join(path).exists() => continue,
                    _ => {}
                }
                let new = !known.contains_key(path);
                let private = lost.contains(&(p.size, p.modified));
                // (where the private ones are isn't read yet: it waits for that)
                if private && new && !all_read {
                    continue;
                }
                there.insert(path.as_str());
                l.put(
                    account,
                    path,
                    p.video,
                    p.size,
                    p.modified,
                    Some(&c.id),
                    &p.about,
                    0,
                )?;
                l.db.execute(
                    "UPDATE items SET online = 1 WHERE account = ?1 AND path = ?2",
                    [account, path],
                )?;
                if private
                    || unsure.contains(path)
                    || new
                        && told
                            .get(&choices::veiled(path))
                            .is_some_and(|v| choices::is_it(v, p.size as i64, p.modified))
                {
                    l.hide_now(account, path)?;
                }
                changed = true;
            }
            if whole {
                for (path, (online, ..)) in &known {
                    if *online && !there.contains(path.as_str()) {
                        l.db.execute(
                            "DELETE FROM items WHERE account = ?1 AND path = ?2 AND online = 1",
                            [account, path],
                        )?;
                        changed = true;
                    }
                }
            }
            if changed {
                l.back_or_new(account)?;
                l.places_again(account)?;
            }
            Ok(changed)
        })
    }

    /// What wasn't known of an online photo yet. What is stays: it may be what you told.
    fn fill_in(&self, account: &str, path: &str, m: &Metadata) -> rusqlite::Result<()> {
        self.db
            .prepare_cached(
                "UPDATE items SET taken = COALESCE(taken, ?3), taken_text = COALESCE(taken_text, ?4),
                     longitude = CASE WHEN latitude IS NULL THEN ?6 ELSE longitude END, latitude = COALESCE(latitude, ?5),
                     height = CASE WHEN width IS NULL THEN ?8 ELSE height END, width = COALESCE(width, ?7),
                     orientation = COALESCE(orientation, ?9), make = COALESCE(make, ?10), model = COALESCE(model, ?11),
                     f_number = COALESCE(f_number, ?12), exposure = COALESCE(exposure, ?13), iso = COALESCE(iso, ?14),
                     focal_length = COALESCE(focal_length, ?15), seconds = COALESCE(seconds, ?16)
                 WHERE account = ?1 AND path = ?2 AND online = 1",
            )?
            .execute(params![
                account,
                path,
                m.taken_local.map(|t| t.and_utc().timestamp()),
                m.taken_local
                    .map(|t| t.format("%Y-%m-%dT%H:%M:%S").to_string()),
                m.latitude,
                m.longitude,
                m.width,
                m.height,
                m.orientation,
                m.make,
                m.model,
                m.f_number,
                m.exposure,
                m.iso,
                m.focal_length,
                m.seconds,
            ])?;
        Ok(())
    }

    /// One of the list, as it was read last.
    pub fn cloud_one(&self, account: &str, id: &str) -> rusqlite::Result<Option<Cloud>> {
        self.db
            .prepare_cached(&format!("{PHOTOS} AND id = ?2 AND photo = 1"))?
            .query_row([account, id], |r| {
                photo_of(r, r.get(0)?, r.get(1)?, r.get(2)?)
            })
            .optional()
    }

    /// An account's online photos aren't shown any more.
    pub fn drop_online(&self, account: &str) -> rusqlite::Result<bool> {
        Ok(self.db.execute(
            "DELETE FROM items WHERE account = ?1 AND online = 1",
            [account],
        )? > 0)
    }

    /// It's back online: shown again at the next join.
    pub fn let_back(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "DELETE FROM cloud_held WHERE account = ?1 AND path = ?2",
            [account, path],
        )?;
        Ok(())
    }

    /// What the online list still has, but isn't shown: gone from this computer a moment ago, or moved
    /// or deleted in Photos and OneDrive hasn't heard of it yet.
    fn held(
        &self,
        account: &str,
        photos: &[(String, Cloud)],
        whole: bool,
    ) -> rusqlite::Result<HashSet<String>> {
        type Row = (String, i64, Option<(i64, i64)>, Option<(i64, i64)>);
        self.db.execute(
            "DELETE FROM cloud_held WHERE until <= ?1 AND size IS NULL",
            [now()],
        )?;
        let rows: Vec<Row> = self
            .db
            .prepare(
                "SELECT path, until, size, modified, seen_size, seen_modified FROM cloud_held
                 WHERE account = ?1",
            )?
            .query_map([account], |r| {
                let two = |a, b| -> rusqlite::Result<Option<(i64, i64)>> {
                    Ok(r.get::<_, Option<i64>>(a)?.zip(r.get(b)?))
                };
                Ok((r.get(0)?, r.get(1)?, two(2, 3)?, two(4, 5)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let photos: HashMap<&str, &Cloud> = photos.iter().map(|(p, c)| (p.as_str(), c)).collect();
        let mut held = HashSet::new();
        for (path, until, was, seen) in rows {
            if was.is_some() {
                let is = photos.get(path.as_str()).and_then(|c| c.photo.as_ref());
                let is = is.map(|p| (p.size as i64, p.modified));
                let over = until <= now();
                let saw = |s: (i64, i64)| {
                    self.db.execute(
                        "UPDATE cloud_held SET seen_size = ?3, seen_modified = ?4
                         WHERE account = ?1 AND path = ?2",
                        params![account, path, s.0, s.1],
                    )
                };
                match is {
                    // (it has heard; or it never had it, or not yet)
                    None if whole && over => {
                        self.let_back(account, &path)?;
                        continue;
                    }
                    None if whole => {
                        saw(NOT_THERE)?;
                    }
                    // (it was gone from the list, and is back or another one: only what was on its way
                    // while it was deleted is waited for)
                    Some(_) if seen == Some(NOT_THERE) => {
                        if over {
                            self.let_back(account, &path)?;
                            continue;
                        }
                    }
                    Some(is) if seen.is_none() => {
                        saw(is)?;
                    }
                    // (another one, from somewhere else)
                    Some(is) if was != Some(is) && seen != Some(is) => {
                        self.let_back(account, &path)?;
                        continue;
                    }
                    _ => {}
                }
            }
            held.insert(path);
        }
        Ok(held)
    }

    /// It was moved or deleted in Photos: not back from the online list for as long as that hasn't heard.
    pub(super) fn hold_until_gone(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO cloud_held (account, path, until, size, modified)
             SELECT account, path, ?3, size, modified FROM items WHERE account = ?1 AND path = ?2
                 AND EXISTS (SELECT 1 FROM clouds WHERE account = ?1)",
            params![account, path, now() + HOLD],
        )?;
        Ok(())
    }

    /// It went from this computer: not back from the online list right away.
    pub(super) fn hold_back(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO cloud_held (account, path, until)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM clouds WHERE account = ?1)",
            params![account, path, now() + HOLD],
        )?;
        Ok(())
    }

    /// The whole file of a photo that's only online was here: what the online list doesn't tell of it.
    pub fn tell_whole(&self, f: &Far, m: &Metadata) -> rusqlite::Result<Option<i64>> {
        self.db
            .prepare_cached(
                "UPDATE items SET hdr = ?1, moves = ?2, lens = COALESCE(?3, lens)
                 WHERE account = ?4 AND remote_id = ?5 AND size = ?6 AND modified = ?7 AND online = 1
                   AND (hdr IS NOT ?1 OR moves IS NOT ?2) RETURNING id",
            )?
            .query_row(
                params![
                    m.hdr.map(crate::engine::metadata::Hdr::as_str),
                    m.moves,
                    m.lens,
                    f.account,
                    f.id,
                    f.size as i64,
                    f.modified
                ],
                |r| r.get(0),
            )
            .optional()
    }

    /// The photo with this path as it's listed online, whether it's here too or not.
    pub fn listed(&self, account: &str, path: &str) -> rusqlite::Result<Option<Far>> {
        let Some((_, mut parent)) = self.cloud_from(account)? else {
            return Ok(None);
        };
        let mut find = self.db.prepare_cached(
            "SELECT id, photo, size, modified, video FROM cloud WHERE account = ?1 AND parent = ?2 AND name = ?3",
        )?;
        let names: Vec<&str> = path.split('/').collect();
        for (n, name) in names.iter().enumerate() {
            let last = n + 1 == names.len();
            let found = find
                .query_row([account, &parent, name], |r| {
                    let far = Far {
                        account: account.into(),
                        id: r.get(0)?,
                        name: (*name).into(),
                        size: r.get::<_, i64>(2)?.max(0) as u64,
                        modified: r.get(3)?,
                        video: r.get(4)?,
                    };
                    Ok((r.get::<_, bool>(1)?, far))
                })
                .optional()?;
            match found {
                Some((photo, far)) if last => return Ok(photo.then_some(far)),
                Some((_, far)) => parent = far.id,
                None => return Ok(None),
            }
        }
        Ok(None)
    }

    /// The photo with this path, when it's only online.
    pub fn far(&self, account: &str, path: &str) -> rusqlite::Result<Option<Far>> {
        self.db
            .prepare_cached(
                "SELECT remote_id, size, modified, video FROM items
                 WHERE account = ?1 AND path = ?2 AND online = 1 AND remote_id IS NOT NULL",
            )?
            .query_row([account, path], |r| {
                Ok(Far {
                    account: account.into(),
                    id: r.get(0)?,
                    name: path.rsplit('/').next().unwrap_or(path).into(),
                    size: r.get::<_, i64>(1)?.max(0) as u64,
                    modified: r.get(2)?,
                    video: r.get(3)?,
                })
            })
            .optional()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(id: &str, parent: &str, name: &str) -> News {
        News::Is(Cloud {
            id: id.into(),
            parent: parent.into(),
            name: name.into(),
            photo: None,
        })
    }
    fn photo(id: &str, parent: &str, name: &str, size: u64) -> News {
        News::Is(Cloud {
            id: id.into(),
            parent: parent.into(),
            name: name.into(),
            photo: Some(Photo {
                size,
                modified: 100,
                about: Metadata {
                    width: Some(40),
                    height: Some(30),
                    ..Metadata::default()
                },
                ..Photo::default()
            }),
        })
    }
    fn paths(l: &Library) -> Vec<(String, bool)> {
        let mut v: Vec<_> = l
            .timeline()
            .unwrap()
            .into_iter()
            .map(|i| (i.path, i.online))
            .collect();
        v.sort();
        v
    }
    fn here(l: &Library, path: &str, size: u64) {
        l.put("a", path, false, size, 100, None, &Metadata::default(), 1)
            .unwrap();
    }
    fn join(l: &Library) -> bool {
        let nowhere = Path::new("/nonexistent-ddp");
        l.join_cloud("a", "top", nowhere, &[], true).unwrap()
    }

    #[test]
    fn what_onedrive_finds_out_later_is_filled_in() {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        let one = |about: Metadata| {
            let News::Is(mut c) = photo("1", "top", "1.jpg", 10) else {
                unreachable!()
            };
            c.photo.as_mut().unwrap().about = about;
            l.cloud_news("a", &[News::Is(c)]).unwrap();
            join(&l)
        };
        assert!(one(Metadata::default()));
        assert!(!one(Metadata::default()));
        let day = chrono::DateTime::from_timestamp(1_000_000, 0).unwrap();
        let full = Metadata {
            taken_local: Some(day.naive_utc()),
            latitude: Some(1.5),
            longitude: Some(2.5),
            width: Some(40),
            height: Some(30),
            orientation: Some(6),
            ..Metadata::default()
        };
        assert!(one(full.clone()));
        let is = || {
            l.db.query_row(
                "SELECT taken, latitude, longitude, width, height, orientation FROM items",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                },
            )
            .unwrap()
        };
        assert_eq!(is(), (1_000_000, 1.5, 2.5, 40, 30, 6));
        assert!(!one(full.clone()), "once");
        // (what you told isn't written over by it)
        let id = l.id_of("a", "1.jpg").unwrap().unwrap();
        l.tell_places(&[(id, Some((50.0, 6.0)))]).unwrap();
        one(full);
        assert_eq!(l.told_place(id).unwrap(), Some((50.0, 6.0)));
    }

    #[test]
    fn whats_deleted_online_is_in_the_bin_till_its_back() {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        let all = || {
            [
                folder("p", "top", "Pictures"),
                folder("t", "p", "Trip"),
                folder("d", "t", "Day 1"),
                folder("w", "top", "Work"),
                photo("1", "t", "1.jpg", 10),
                photo("2", "p", "2.jpg", 5),
                photo("3", "d", "3.jpg", 5),
                photo("4", "p", "4.jpg", 5),
            ]
        };
        l.cloud_news("a", &all()).unwrap();
        join(&l);
        let gone = |ids: &[&str]| {
            let n: Vec<News> = ids.iter().map(|i| News::Gone(i.to_string())).collect();
            l.cloud_news("a", &n).unwrap();
            join(&l);
        };
        let bin = || -> Vec<(String, usize)> {
            let mut v: Vec<_> = l
                .in_cloud_bin("a")
                .unwrap()
                .into_iter()
                .map(|i| (i.path, i.folder.map_or(0, |f| f.photos)))
                .collect();
            v.sort();
            v
        };
        let is = |want: &[(&str, usize)]| {
            assert_eq!(
                bin(),
                want.iter()
                    .map(|w| (w.0.to_string(), w.1))
                    .collect::<Vec<_>>()
            );
        };
        is(&[]);
        // (one never heard of, and a folder without photos, say nothing)
        gone(&["2", "what", "w"]);
        is(&[("Pictures/2.jpg", 0)]);
        // a folder, told of alone, or with what's in it
        gone(&["t"]);
        is(&[("Pictures/2.jpg", 0), ("Pictures/Trip", 2)]);
        gone(&["1", "d", "3"]);
        is(&[("Pictures/2.jpg", 0), ("Pictures/Trip", 2)]);
        // back, as the list tells
        l.cloud_news("a", &all()[1..7]).unwrap();
        join(&l);
        is(&[]);
        // something new at its place; renamed to what isn't a photo; not there any more
        gone(&["2", "4", "1"]);
        l.cloud_news("a", &[photo("5", "p", "2.jpg", 9), News::Other("4".into())])
            .unwrap();
        join(&l);
        is(&[("Pictures/Trip/1.jpg", 0)]);
        l.not_in_cloud_bin("a", "1").unwrap();
        is(&[]);
        // private, and for as long as OneDrive keeps it
        let id = l.id_of("a", "Pictures/Trip/Day 1/3.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        gone(&["3", "5"]);
        // (two that were there one after the other)
        is(&[("Pictures/2.jpg", 0), ("Pictures/2.jpg", 0)]);
        l.db.execute("UPDATE cloud_bin SET gone = gone - ?1", [KEPT + 60])
            .unwrap();
        is(&[]);
        l.cloud_news("a", &[]).unwrap();
        let left: i64 =
            l.db.query_row("SELECT COUNT(*) FROM cloud_bin", [], |r| r.get(0))
                .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn folders_tell_what_is_in_them_and_below() {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        l.cloud_news(
            "a",
            &[
                folder("p", "top", "Pictures"),
                folder("t", "p", "Trip"),
                folder("e", "top", "Empty"),
                folder("lost", "nowhere", "Lost"),
                photo("1", "t", "1.jpg", 10),
                photo("2", "p", "2.jpg", 5),
                photo("3", "lost", "3.jpg", 5),
            ],
        )
        .unwrap();
        let f = l.cloud_folders("a").unwrap();
        let of = |p: &str| f.get(p).map(|i| (i.photos, i.bytes));
        assert_eq!(of("Pictures"), Some((2, 15)));
        assert_eq!(of("Pictures/Trip"), Some((1, 10)));
        assert_eq!(of("Empty"), Some((0, 0)));
        assert_eq!(f.len(), 3);
    }

    #[test]
    fn whats_online_joins_whats_here_and_keeps_whats_yours() {
        let l = Library::in_memory().unwrap();
        here(&l, "Pictures/here.jpg", 5);
        l.cloud_news(
            "a",
            &[
                // (a list comes in any order: the photo before its folder)
                photo("1", "f2", "far.jpg", 7),
                folder("f2", "f1", "Trip"),
                folder("f1", "top", "Pictures"),
                photo("2", "f1", "here.jpg", 5),
                photo("3", "lost", "nowhere.jpg", 1),
                folder("f3", "top", ".hidden"),
                photo("4", "f3", "secret.jpg", 1),
            ],
        )
        .unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        assert!(join(&l));
        assert_eq!(
            paths(&l),
            [
                ("Pictures/Trip/far.jpg".into(), true),
                ("Pictures/here.jpg".into(), false)
            ]
        );
        assert!(!join(&l), "nothing new the second time");
        let id = l.id_of("a", "Pictures/Trip/far.jpg").unwrap().unwrap();
        l.set_hearts(&[id], true).unwrap();
        assert_eq!(
            l.far("a", "Pictures/Trip/far.jpg").unwrap().unwrap().id,
            "1"
        );
        assert_eq!(l.far("a", "Pictures/here.jpg").unwrap(), None);

        // its folder renamed online: the same photo, still a favourite
        l.cloud_news("a", &[folder("f2", "f1", "Voyage")]).unwrap();
        assert!(join(&l));
        assert_eq!(l.id_of("a", "Pictures/Voyage/far.jpg").unwrap(), Some(id));
        assert!(l.hearts().unwrap().contains(&id));

        // synced to this computer: a file here, the same photo
        here(&l, "Pictures/Voyage/far.jpg", 7);
        assert_eq!(l.id_of("a", "Pictures/Voyage/far.jpg").unwrap(), Some(id));
        assert!(paths(&l).iter().all(|p| !p.1));
        assert!(!join(&l), "the one here stays the one here");

        // deleted here: not back before OneDrive has heard of it
        l.forget_except("a", &HashSet::from(["Pictures/here.jpg".to_string()]), &[])
            .unwrap();
        join(&l);
        assert_eq!(paths(&l).len(), 1);
        // (its folder isn't synced here any more: back from the list when the wait is over)
        l.db.execute("UPDATE cloud_held SET until = 0", []).unwrap();
        assert!(join(&l));
        assert_eq!(paths(&l).len(), 2);
        let back = l.id_of("a", "Pictures/Voyage/far.jpg").unwrap().unwrap();
        assert!(l.hearts().unwrap().contains(&back), "still a favourite");

        // gone online
        l.cloud_news("a", &[News::Gone("1".into())]).unwrap();
        assert!(join(&l));
        assert_eq!(paths(&l), [("Pictures/here.jpg".into(), false)]);
    }

    #[test]
    fn a_scan_leaves_whats_online_alone_and_a_half_read_list_forgets_nothing() {
        let l = Library::in_memory().unwrap();
        l.cloud_news("a", &[photo("1", "top", "far.jpg", 7)])
            .unwrap();
        assert!(join(&l));
        l.forget_except("a", &HashSet::new(), &[]).unwrap();
        assert_eq!(paths(&l), [("far.jpg".into(), true)]);
        l.forget_cloud("a").unwrap();
        let nowhere = Path::new("/nonexistent-ddp");
        assert!(!l.join_cloud("a", "top", nowhere, &[], false).unwrap());
        assert_eq!(paths(&l).len(), 1);
        // left out in Options
        l.cloud_news("a", &[photo("1", "top", "far.jpg", 7)])
            .unwrap();
        assert!(
            l.join_cloud("a", "top", nowhere, &["*".to_string()], true)
                .unwrap()
        );
        assert!(paths(&l).is_empty());
    }

    #[test]
    fn what_was_moved_here_is_not_back_in_its_old_place() {
        let l = Library::in_memory().unwrap();
        here(&l, "x.jpg", 7);
        let id = l.id_of("a", "x.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        l.cloud_news("a", &[photo("1", "top", "x.jpg", 7)]).unwrap();
        l.moved("a", "x.jpg", "sub/x.jpg").unwrap();
        // (long after, and OneDrive still has it in the old place)
        l.db.execute("UPDATE cloud_held SET until = 0", []).unwrap();
        join(&l);
        join(&l);
        assert_eq!(paths(&l), [("sub/x.jpg".into(), false)]);
        // (it has heard; and later there's another one of that name)
        l.cloud_news("a", &[News::Gone("1".into())]).unwrap();
        join(&l);
        l.cloud_news("a", &[photo("2", "top", "x.jpg", 9)]).unwrap();
        assert!(join(&l));
        assert_eq!(paths(&l).len(), 2);
        // (deleted, and another one comes before the list was looked at in between)
        l.deleted("a", "sub/x.jpg").unwrap();
        l.deleted("a", "x.jpg").unwrap();
        l.db.execute("UPDATE cloud_held SET until = 0", []).unwrap();
        join(&l);
        assert!(paths(&l).is_empty());
        l.cloud_news("a", &[photo("3", "top", "x.jpg", 11)])
            .unwrap();
        assert!(join(&l));
        assert_eq!(paths(&l), [("x.jpg".into(), true)]);
    }

    #[test]
    fn whats_yours_goes_with_the_photo_when_names_are_swapped_online() {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        let (a, b) = (photo("1", "top", "a.jpg", 7), photo("2", "top", "b.jpg", 9));
        l.cloud_news("a", &[a, b]).unwrap();
        assert!(join(&l));
        let id = l.id_of("a", "a.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        let (a, b) = (photo("1", "top", "b.jpg", 7), photo("2", "top", "a.jpg", 9));
        l.cloud_news("a", &[a, b]).unwrap();
        assert!(join(&l));
        assert_eq!(l.id_of("a", "b.jpg").unwrap(), Some(id));
        assert_eq!(l.private().unwrap(), HashSet::from([id]));
        assert_eq!(paths(&l).len(), 2);
        assert!(!join(&l), "that was all");
        // (a chain: one goes, the next takes its name)
        l.cloud_news(
            "a",
            &[News::Gone("2".into()), photo("1", "top", "a.jpg", 7)],
        )
        .unwrap();
        assert!(join(&l));
        assert_eq!(l.id_of("a", "a.jpg").unwrap(), Some(id));
        assert_eq!(l.private().unwrap(), HashSet::from([id]));
        assert_eq!(paths(&l).len(), 1);
        // deleted, and brought back on the website before the list was looked at again
        l.cloud_news("a", &[News::Gone("1".into())]).unwrap();
        l.deleted("a", "a.jpg").unwrap();
        join(&l);
        l.cloud_news("a", &[photo("1", "top", "a.jpg", 7)]).unwrap();
        join(&l);
        assert!(paths(&l).is_empty(), "what was still on its way isn't");
        l.db.execute("UPDATE cloud_held SET until = 0", []).unwrap();
        assert!(join(&l));
        assert_eq!(l.private().unwrap().len(), 1);
    }

    #[test]
    fn a_deleted_private_photo_stays_hidden_when_its_folder_gets_another_name() {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        l.cloud_news(
            "a",
            &[folder("t", "top", "Trips"), photo("1", "t", "1.jpg", 5)],
        )
        .unwrap();
        assert!(join(&l));
        let id = l.id_of("a", "Trips/1.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        l.deleted("a", "Trips/1.jpg").unwrap();
        // (told of both at once, in any order)
        l.cloud_news("a", &[folder("t", "top", "Travel"), News::Gone("1".into())])
            .unwrap();
        join(&l);
        assert!(l.in_cloud_bin("a").unwrap().is_empty());
        // brought back on the website
        l.cloud_news("a", &[photo("1", "t", "1.jpg", 5)]).unwrap();
        assert!(join(&l));
        let id = l.id_of("a", "Travel/1.jpg").unwrap().unwrap();
        assert_eq!(l.private().unwrap(), HashSet::from([id]));
    }

    #[test]
    fn a_private_photo_that_another_computer_moved_is_never_shown() {
        let l = Library::in_memory().unwrap();
        here(&l, "x.jpg", 7);
        let id = l.id_of("a", "x.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        l.set_hearts(&[id], true).unwrap();
        // while the list is still being read nobody knows where it is: it waits
        let nowhere = Path::new("/nonexistent-ddp");
        l.cloud_news(
            "a",
            &[photo("1", "top", "y.jpg", 7), photo("2", "top", "z.jpg", 8)],
        )
        .unwrap();
        assert!(l.join_cloud("a", "top", nowhere, &[], false).unwrap());
        assert_eq!(l.id_of("a", "y.jpg").unwrap(), None);
        // (the file here is still in its old place: the sync hasn't got to it)
        l.set_cloud_from("a", "next", "top", true).unwrap();
        assert!(join(&l));
        let new = l.id_of("a", "y.jpg").unwrap().unwrap();
        let z = l.id_of("a", "z.jpg").unwrap().unwrap();
        assert!(l.private().unwrap().contains(&new));
        assert!(!l.private().unwrap().contains(&z));
        // it has, and the next scan sorts it out
        l.forget_except("a", &HashSet::new(), &[]).unwrap();
        l.follow("a").unwrap();
        assert_eq!(l.private().unwrap(), HashSet::from([new]));
        assert_eq!(l.hearts().unwrap(), HashSet::from([new]));
        // a copy of one that's where it was is just a copy
        here(&l, "p.jpg", 9);
        let p = l.id_of("a", "p.jpg").unwrap().unwrap();
        l.set_private(&[p], true).unwrap();
        l.cloud_news(
            "a",
            &[
                photo("3", "top", "p.jpg", 9),
                photo("4", "top", "copy.jpg", 9),
            ],
        )
        .unwrap();
        assert!(join(&l));
        let copy = l.id_of("a", "copy.jpg").unwrap().unwrap();
        assert!(!l.private().unwrap().contains(&copy));
        assert!(!l.all_online("a") && !l.all_online("nobody"));
        l.forget_except("a", &HashSet::new(), &[]).unwrap();
        assert!(l.all_online("a"));
    }

    #[test]
    fn a_private_photo_is_private_online_too() {
        let l = Library::in_memory().unwrap();
        here(&l, "x.jpg", 7);
        let id = l.id_of("a", "x.jpg").unwrap().unwrap();
        l.set_private(&[id], true).unwrap();
        l.set_cloud_from("a", "next", "top", true).unwrap();
        l.cloud_news("a", &[photo("1", "top", "x.jpg", 7)]).unwrap();
        l.forget_except("a", &HashSet::new(), &[]).unwrap();
        l.db.execute("UPDATE cloud_held SET until = 0", []).unwrap();
        assert!(join(&l));
        let id = l.id_of("a", "x.jpg").unwrap().unwrap();
        assert!(l.private().unwrap().contains(&id));
        // moved online: private there as well
        l.cloud_news("a", &[photo("1", "top", "y.jpg", 7)]).unwrap();
        assert!(join(&l));
        let id = l.id_of("a", "y.jpg").unwrap().unwrap();
        assert!(l.private().unwrap().contains(&id));
    }
}
