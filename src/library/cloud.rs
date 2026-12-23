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
    Gone(String),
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

/// Only online, its id there, size and time.
type Had = (bool, Option<String>, u64, i64);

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
        self.db
            .execute("DELETE FROM cloud WHERE account = ?1", [account])?;
        Ok(())
    }

    pub fn cloud_news(&self, account: &str, news: &[News]) -> rusqlite::Result<()> {
        self.batch(|l| {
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
                        gone.execute([account, id])?;
                    }
                    News::Is(c) => {
                        let p = c.photo.clone().unwrap_or_default();
                        let m = &p.about;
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
            Ok(())
        })
    }

    /// The photos of the list, each with its path in the account. (One whose folder isn't known, or
    /// that's in a hidden one, isn't among them.)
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

    fn cloud_photos(&self, account: &str, top: &str) -> rusqlite::Result<Vec<(String, Cloud)>> {
        let mut folders: HashMap<String, (String, String)> = HashMap::new();
        let mut photos = Vec::new();
        let mut q = self.db.prepare(
            "SELECT id, parent, name, photo, video, size, modified, taken, latitude, longitude, make, model, f_number,
                 exposure, iso, focal_length, width, height, orientation, seconds FROM cloud WHERE account = ?1",
        )?;
        let mut rows = q.query([account])?;
        while let Some(r) = rows.next()? {
            let (id, parent, name): (String, String, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
            if !r.get::<_, bool>(3)? {
                folders.insert(id, (parent, name));
                continue;
            }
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
            photos.push(Cloud {
                id,
                parent,
                name,
                photo: Some(Photo {
                    video: r.get(4)?,
                    size: r.get::<_, i64>(5)?.max(0) as u64,
                    modified: r.get(6)?,
                    about,
                }),
            });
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
                    "SELECT path, online, remote_id, size, modified FROM items WHERE account = ?1",
                )?
                .query_map([account], |r| {
                    Ok((
                        r.get(0)?,
                        (
                            r.get(1)?,
                            r.get(2)?,
                            r.get::<_, i64>(3)?.max(0) as u64,
                            r.get(4)?,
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
            let moved: Vec<(String, String)> = photos
                .iter()
                .filter(|(path, _)| !known.contains_key(path))
                .filter_map(|(path, p)| {
                    let from = was.get(p.id.as_str())?;
                    (from != path).then(|| (from.to_string(), path.clone()))
                })
                .collect();
            for (from, to) in &moved {
                l.moved(account, from, to)?;
                changed = true;
            }
            if changed {
                known = before(l)?;
            }
            let held: HashSet<String> =
                l.db.prepare("SELECT path FROM cloud_held WHERE account = ?1 AND until > ?2")?
                    .query_map(params![account, now()], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
            l.db.execute("DELETE FROM cloud_held WHERE until <= ?1", [now()])?;
            let told = l.told_private(account)?;
            let mut there = HashSet::with_capacity(photos.len());
            for (path, c) in &photos {
                let Some(p) = &c.photo else { continue };
                if crate::storage::sources::is_out(skip, path) {
                    continue;
                }
                match known.get(path) {
                    // (on this computer: the file says more than the list does)
                    Some((false, ..)) => continue,
                    Some((true, id, size, modified))
                        if id.as_deref() == Some(&c.id)
                            && (*size, *modified) == (p.size, p.modified) =>
                    {
                        there.insert(path.as_str());
                        continue;
                    }
                    // (one that just came is the next scan's to read)
                    None if held.contains(path) || root.join(path).exists() => continue,
                    _ => {}
                }
                there.insert(path.as_str());
                let new = !known.contains_key(path);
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
                if new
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
                l.places_again(account)?;
            }
            Ok(changed)
        })
    }

    /// One of the list, as it was read last.
    pub fn cloud_one(&self, account: &str, id: &str) -> rusqlite::Result<Option<Cloud>> {
        let Some((_, top)) = self.cloud_from(account)? else {
            return Ok(None);
        };
        let all = self.cloud_photos(account, &top)?;
        Ok(all.into_iter().map(|p| p.1).find(|c| c.id == id))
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

    /// It went from this computer: not back from the online list right away.
    pub(super) fn hold_back(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "INSERT OR REPLACE INTO cloud_held (account, path, until)
             SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM clouds WHERE account = ?1)",
            params![account, path, now() + HOLD],
        )?;
        Ok(())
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
