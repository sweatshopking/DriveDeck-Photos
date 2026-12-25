// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the library keeps of a Nextcloud account beside its online list (library/cloud.rs): how each
//! folder was when it was read last, which favourites both sides agreed on, and which photos were
//! asked what they say of themselves.

use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};

use super::Library;
use super::cloud::Cloud;
use crate::engine::metadata::Metadata;

/// (No file has this id: it says that the favourites were joined once.)
const JOINED: &str = "";

impl Library {
    /// How each folder was (its ETag) when all in it had been read.
    pub fn folder_marks(&self, account: &str) -> rusqlite::Result<HashMap<String, String>> {
        self.db
            .prepare("SELECT id, etag FROM cloud_etags WHERE account = ?1")?
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    pub fn set_folder_marks(
        &self,
        account: &str,
        these: &[(String, String)],
    ) -> rusqlite::Result<()> {
        self.batch(|l| {
            let mut put = l.db.prepare_cached(
                "INSERT OR REPLACE INTO cloud_etags (account, id, etag) VALUES (?1, ?2, ?3)",
            )?;
            these
                .iter()
                .try_for_each(|(id, etag)| put.execute([account, id, etag]).map(|_| ()))
        })
    }

    /// What the list has right in a folder: ids, and whether it's a photo.
    pub fn cloud_inside(
        &self,
        account: &str,
        parent: &str,
    ) -> rusqlite::Result<Vec<(String, String, bool)>> {
        self.db
            .prepare_cached("SELECT id, name, photo FROM cloud WHERE account = ?1 AND parent = ?2")?
            .query_map([account, parent], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// The folder that the list has one in.
    pub fn cloud_parent(&self, account: &str, id: &str) -> rusqlite::Result<Option<String>> {
        self.db
            .prepare_cached("SELECT parent FROM cloud WHERE account = ?1 AND id = ?2")?
            .query_row([account, id], |r| r.get(0))
            .optional()
    }

    /// Which one of the list has this path.
    pub fn cloud_id(&self, account: &str, path: &str) -> rusqlite::Result<Option<String>> {
        let Some((_, mut at)) = self.cloud_from(account)? else {
            return Ok(None);
        };
        let mut down = self.db.prepare_cached(
            "SELECT id FROM cloud WHERE account = ?1 AND parent = ?2 AND name = ?3 COLLATE NOCASE AND name = ?3",
        )?;
        for name in path.split('/').filter(|n| !n.is_empty()) {
            match down
                .query_row([account, &at, name], |r| r.get(0))
                .optional()?
            {
                Some(id) => at = id,
                None => return Ok(None),
            }
        }
        Ok(Some(at))
    }

    // ---- favourites ----

    /// The favourites both sides had when they were compared last. None: they never were.
    pub fn agreed_hearts(&self, account: &str) -> rusqlite::Result<Option<HashSet<String>>> {
        let mut all: HashSet<String> = self
            .db
            .prepare("SELECT id FROM cloud_hearts WHERE account = ?1")?
            .query_map([account], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(all.remove(JOINED).then_some(all))
    }

    pub fn agree_on_heart(&self, account: &str, id: &str, on: bool) -> rusqlite::Result<()> {
        self.db
            .prepare_cached(if on {
                "INSERT OR IGNORE INTO cloud_hearts (account, id) VALUES (?1, ?2)"
            } else {
                "DELETE FROM cloud_hearts WHERE account = ?1 AND id = ?2"
            })?
            .execute([account, id])
            .map(|_| ())
    }

    pub fn hearts_joined(&self, account: &str) -> rusqlite::Result<()> {
        self.agree_on_heart(account, JOINED, true)
    }

    /// The favourites here, by their ids there. (What isn't in the list yet isn't told.)
    pub fn hearts_there(&self, account: &str) -> rusqlite::Result<HashSet<String>> {
        let rows: Vec<(String, Option<String>)> = self
            .db
            .prepare(
                "SELECT i.path, i.remote_id FROM yours.hearts h JOIN yours.files f ON f.id = h.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path WHERE i.account = ?1",
            )?
            .query_map([account], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = HashSet::new();
        for (path, id) in rows {
            out.extend(match id {
                Some(id) => Some(id),
                None => self.cloud_id(account, &path)?,
            });
        }
        Ok(out)
    }

    /// Where one of the list is, and its number here, when it's shown and isn't private.
    pub fn shown_there(&self, account: &str, id: &str) -> rusqlite::Result<Option<(String, i64)>> {
        let Some(path) = self.cloud_path(account, id)? else {
            return Ok(None);
        };
        let Some(item) = self.id_of(account, &path)? else {
            return Ok(None);
        };
        let private = self.is_private(account, &path)?;
        Ok((!private).then_some((path, item)))
    }

    // ---- what photos say of themselves ----

    /// Photos and videos of the list that don't say when they were taken, and weren't asked yet: the
    /// newest first.
    pub fn undated(&self, account: &str, most: usize) -> rusqlite::Result<Vec<Cloud>> {
        let ids: Vec<String> = self
            .db
            .prepare_cached(
                "SELECT id FROM cloud c WHERE account = ?1 AND photo = 1 AND taken IS NULL AND NOT EXISTS
                     (SELECT 1 FROM cloud_read r WHERE r.account = c.account AND r.id = c.id
                          AND r.size = c.size AND r.modified = c.modified)
                 ORDER BY modified DESC LIMIT ?2",
            )?
            .query_map(params![account, most as i64], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            out.extend(self.cloud_one(account, &id)?);
        }
        Ok(out)
    }

    /// It was asked. `m`: what it said; what the list knows already stays.
    pub fn told_itself(
        &self,
        account: &str,
        c: &Cloud,
        m: Option<&Metadata>,
    ) -> rusqlite::Result<()> {
        let Some(p) = &c.photo else { return Ok(()) };
        let like = (p.size as i64, p.modified);
        if let Some(m) = m {
            let place = m.latitude.zip(m.longitude);
            self.db
                .prepare_cached(
                    "UPDATE cloud SET taken = COALESCE(taken, ?5), latitude = COALESCE(latitude, ?6), longitude = COALESCE(longitude, ?7),
                         make = COALESCE(make, ?8), model = COALESCE(model, ?9), f_number = COALESCE(f_number, ?10),
                         exposure = COALESCE(exposure, ?11), iso = COALESCE(iso, ?12), focal_length = COALESCE(focal_length, ?13),
                         width = COALESCE(?14, width), height = COALESCE(?15, height), orientation = COALESCE(?16, orientation),
                         seconds = COALESCE(seconds, ?17)
                     WHERE account = ?1 AND id = ?2 AND size = ?3 AND modified = ?4",
                )?
                .execute(params![
                    account,
                    c.id,
                    like.0,
                    like.1,
                    m.taken_local.map(|t| t.and_utc().timestamp()),
                    place.map(|p| p.0),
                    place.map(|p| p.1),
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
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO cloud_read (account, id, size, modified) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![account, c.id, like.0, like.1])
            .map(|_| ())
    }

    /// Forgets all of an account that was taken off this computer. What's yours stays: it may come back.
    pub fn forget_account(&self, account: &str) -> rusqlite::Result<()> {
        self.forget_cloud(account)?;
        self.batch(|l| {
            for table in ["cloud_hearts", "cloud_bin", "cloud_held"] {
                l.db.execute(
                    &format!("DELETE FROM {table} WHERE account = ?1"),
                    [account],
                )?;
            }
            l.drop_online(account).map(|_| ())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::cloud::{News, Photo};
    use std::path::Path;

    fn is(id: &str, parent: &str, name: &str, photo: bool) -> News {
        News::Is(Cloud {
            id: id.into(),
            parent: parent.into(),
            name: name.into(),
            photo: photo.then(|| Photo {
                size: 5,
                modified: 1_700_000_000,
                ..Photo::default()
            }),
        })
    }

    fn library() -> Library {
        let l = Library::in_memory().unwrap();
        l.set_cloud_from("nextcloud:a@b", "", "1", true).unwrap();
        l.cloud_news(
            "nextcloud:a@b",
            &[
                is("2", "1", "Trips", false),
                is("3", "2", "a.jpg", true),
                is("4", "2", "A.jpg", true),
                is("5", "1", "b.jpg", true),
            ],
        )
        .unwrap();
        l.join_cloud("nextcloud:a@b", "1", Path::new("/none"), &[], true)
            .unwrap();
        l
    }
    const A: &str = "nextcloud:a@b";

    #[test]
    fn paths_and_ids_go_together_also_when_only_capitals_differ() {
        let l = library();
        for (id, path) in [
            ("2", "Trips"),
            ("3", "Trips/a.jpg"),
            ("4", "Trips/A.jpg"),
            ("5", "b.jpg"),
        ] {
            assert_eq!(l.cloud_id(A, path).unwrap().as_deref(), Some(id));
            assert_eq!(l.cloud_path(A, id).unwrap().as_deref(), Some(path));
        }
        assert_eq!(l.cloud_id(A, "").unwrap().as_deref(), Some("1"));
        assert_eq!(l.cloud_id(A, "Trips/no.jpg").unwrap(), None);
        assert_eq!(l.cloud_inside(A, "2").unwrap().len(), 2);
    }

    #[test]
    fn a_server_that_counts_anew_doesnt_mix_photos_up() {
        let like = |id: &str, name: &str, size: u64| {
            News::Is(Cloud {
                id: id.into(),
                parent: "1".into(),
                name: name.into(),
                photo: Some(Photo {
                    size,
                    modified: 1_700_000_000,
                    ..Photo::default()
                }),
            })
        };
        let begin = |private: &str| {
            let l = Library::in_memory().unwrap();
            l.set_cloud_from(A, "", "1", true).unwrap();
            let all = [
                like("7", "a.jpg", 5),
                like("8", "b.jpg", 6),
                like("9", "c.jpg", 7),
            ];
            l.cloud_news(A, &all).unwrap();
            l.join_cloud(A, "1", Path::new("/nowhere"), &[], true)
                .unwrap();
            let a = l.id_of(A, "a.jpg").unwrap().unwrap();
            l.set_hearts(&[a], true).unwrap();
            let p = l.id_of(A, private).unwrap().unwrap();
            l.set_private(&[p], true).unwrap();
            l
        };
        let again = |l: &Library, all: &[News]| {
            l.cloud_news(A, all).unwrap();
            l.join_cloud(A, "1", Path::new("/nowhere"), &[], true)
                .unwrap();
        };
        let is = |l: &Library, p: &str| {
            let id = l.id_of(A, p).unwrap().unwrap();
            let private = l.private().unwrap().contains(&id);
            (l.hearts().unwrap().contains(&id), private)
        };
        // the same three photos, with each other's ids
        let turned = [
            like("8", "a.jpg", 5),
            like("9", "b.jpg", 6),
            like("7", "c.jpg", 7),
        ];
        let l = begin("b.jpg");
        again(&l, &turned);
        assert_eq!(is(&l, "a.jpg"), (true, false));
        assert_eq!(is(&l, "b.jpg"), (false, true));
        assert_eq!(is(&l, "c.jpg"), (false, false));
        // when it's seen to be another server, nothing goes by the ids at all
        let l = begin("b.jpg");
        l.agree_on_heart(A, "7", true).unwrap();
        l.hearts_joined(A).unwrap();
        l.forget_cloud(A).unwrap();
        l.new_ids(A).unwrap();
        l.set_cloud_from(A, "", "1", true).unwrap();
        again(&l, &[like("7", "b.jpg", 6), like("8", "a.jpg", 5)]);
        assert_eq!(
            (is(&l, "a.jpg"), is(&l, "b.jpg")),
            ((true, false), (false, true))
        );
        assert_eq!(l.agreed_hearts(A).unwrap(), None);
        // two that really changed names: each keeps what's yours
        let l = begin("b.jpg");
        again(&l, &[like("7", "b.jpg", 5), like("8", "a.jpg", 6)]);
        assert_eq!(
            (is(&l, "a.jpg"), is(&l, "b.jpg")),
            ((false, true), (true, false))
        );
        // moved and changed at once: nothing is left where it was
        let l = begin("a.jpg");
        again(&l, &[like("7", "d.jpg", 50)]);
        assert_eq!(is(&l, "d.jpg"), (true, true));
        // that, and another photo has its name since: it can't be told, so it's private in both places
        let l = begin("a.jpg");
        again(&l, &[like("7", "d.jpg", 50), like("10", "a.jpg", 60)]);
        assert!(is(&l, "d.jpg").1 && is(&l, "a.jpg").1);
    }

    #[test]
    fn favourites_are_told_by_their_ids_there_and_private_ones_never() {
        let l = library();
        let item = |p: &str| l.id_of(A, p).unwrap().unwrap();
        l.set_hearts(&[item("Trips/a.jpg"), item("b.jpg")], true)
            .unwrap();
        assert_eq!(
            l.hearts_there(A).unwrap(),
            HashSet::from(["3".into(), "5".into()])
        );
        assert_eq!(
            l.shown_there(A, "5").unwrap(),
            Some(("b.jpg".into(), item("b.jpg")))
        );
        l.set_private(&[item("b.jpg")], true).unwrap();
        assert_eq!(l.shown_there(A, "5").unwrap(), None);
        // (never compared isn't the same as nothing agreed on)
        assert_eq!(l.agreed_hearts(A).unwrap(), None);
        l.agree_on_heart(A, "3", true).unwrap();
        assert_eq!(l.agreed_hearts(A).unwrap(), None);
        l.hearts_joined(A).unwrap();
        assert_eq!(
            l.agreed_hearts(A).unwrap(),
            Some(HashSet::from(["3".into()]))
        );
        l.agree_on_heart(A, "3", false).unwrap();
        assert_eq!(l.agreed_hearts(A).unwrap(), Some(HashSet::new()));
    }

    #[test]
    fn a_photo_without_a_date_is_asked_once_and_again_when_it_changed() {
        let l = library();
        let all = l.undated(A, 10).unwrap();
        assert_eq!(all.len(), 3);
        let when = chrono::DateTime::from_timestamp(1_500_000_000, 0)
            .unwrap()
            .naive_utc();
        let said = Metadata {
            taken_local: Some(when),
            width: Some(40),
            ..Metadata::default()
        };
        l.told_itself(A, &all[0], Some(&said)).unwrap();
        l.told_itself(A, &all[1], None).unwrap();
        assert_eq!(l.undated(A, 10).unwrap().len(), 1);
        let now = l.cloud_one(A, &all[0].id).unwrap().unwrap().photo.unwrap();
        assert_eq!(
            (now.about.taken_local, now.about.width),
            (Some(when), Some(40))
        );
        l.join_cloud(A, "1", Path::new("/none"), &[], true).unwrap();
        let shown = l.timeline().unwrap();
        assert_eq!(shown.iter().filter(|i| i.dated).count(), 1, "it shows");
        // another one in its place
        let mut c = all[1].clone();
        c.photo.as_mut().unwrap().size = 6;
        l.cloud_news(A, &[News::Is(c)]).unwrap();
        assert_eq!(l.undated(A, 10).unwrap().len(), 2);
    }

    #[test]
    fn an_account_with_another_name_keeps_what_is_yours() {
        let l = library();
        let item = |a: &str, p: &str| l.id_of(a, p).unwrap().unwrap();
        l.set_hearts(&[item(A, "b.jpg")], true).unwrap();
        l.set_private(&[item(A, "Trips/a.jpg")], true).unwrap();
        l.account_is_now(A, "/new").unwrap();
        assert!(l.timeline().unwrap().is_empty());
        l.set_cloud_from("/new", "", "1", true).unwrap();
        let all = [
            is("2", "1", "Trips", false),
            is("3", "2", "a.jpg", true),
            is("5", "1", "b.jpg", true),
        ];
        l.cloud_news("/new", &all).unwrap();
        l.join_cloud("/new", "1", Path::new("/none"), &[], true)
            .unwrap();
        assert_eq!(l.hearts().unwrap(), HashSet::from([item("/new", "b.jpg")]));
        assert_eq!(
            l.private().unwrap(),
            HashSet::from([item("/new", "Trips/a.jpg")])
        );
    }

    #[test]
    fn an_account_that_is_taken_off_leaves_nothing_but_what_is_yours() {
        let l = library();
        l.set_folder_marks(A, &[("1".into(), "x".into())]).unwrap();
        assert_eq!(l.folder_marks(A).unwrap().len(), 1);
        let b = l.id_of(A, "b.jpg").unwrap().unwrap();
        l.set_hearts(&[b], true).unwrap();
        l.hearts_joined(A).unwrap();
        l.forget_account(A).unwrap();
        assert!(l.timeline().unwrap().is_empty() && l.folder_marks(A).unwrap().is_empty());
        assert!(l.cloud_from(A).unwrap().is_none() && l.agreed_hearts(A).unwrap().is_none());
        // connected again
        l.set_cloud_from(A, "", "1", true).unwrap();
        l.cloud_news(A, &[is("5", "1", "b.jpg", true)]).unwrap();
        l.join_cloud(A, "1", Path::new("/none"), &[], true).unwrap();
        assert_eq!(l.hearts().unwrap().len(), 1, "still a favourite");
    }
}
