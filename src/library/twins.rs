// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The same photo in two places: on OneDrive or in a folder, and on a Nextcloud server too. It's shown
//! once, and what's yours about it (its heart, whether it's private, its albums) is the same for both.
//!
//! Two are the same when they have the same name, are just as big, and were changed or taken at the same
//! moment. Anything less, and both are shown: one too many does less harm than one that's missing. Two in
//! the same account stay two: those are for "Duplicates".

use rusqlite::params;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use super::{Item, Library};
use drivedeck_core::nextcloud::is_id;

/// Those that aren't shown now, as another one is.
static HIDDEN: Mutex<Option<HashSet<i64>>> = Mutex::new(None);

pub fn hide(these: HashSet<i64>) {
    *HIDDEN.lock().unwrap_or_else(|e| e.into_inner()) = Some(these);
}

/// Is it one of them? (Nothing is looked for in it then.)
pub fn is_hidden(item: i64) -> bool {
    let all = HIDDEN.lock().unwrap_or_else(|e| e.into_inner());
    all.as_ref().is_some_and(|h| h.contains(&item))
}

/// Is it the same photo? (Their names are, whatever the capitals.)
fn same(a: &Item, b: &Item) -> bool {
    // (services write whole seconds, some of them the next one)
    let changed = (a.modified - b.modified).abs() <= 2;
    // (a day that's only in the name says no more than the name)
    let taken = a.dated && b.dated && !a.only_day && !b.only_day;
    a.size == b.size
        && a.size > 0
        && a.video == b.video
        // (when both know when it was taken, that has to fit too: a day for clocks that leave out the zone)
        && (!taken || (a.when - b.when).abs() <= 26 * 3600)
        && (changed || taken && a.when == b.when)
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// How many folders above them are called the same.
fn alike(a: &str, b: &str) -> usize {
    let up = |p: &str| -> Vec<String> { p.rsplit('/').skip(1).map(str::to_lowercase).collect() };
    let (a, b) = (up(a), up(b));
    a.iter().zip(&b).take_while(|(a, b)| a == b).count()
}

/// Photos that are the same as another one: which one, by number. That's never one on a Nextcloud server
/// when there's one elsewhere, and nobody stands for two of the same account.
pub fn find(items: &[Item]) -> HashMap<i64, i64> {
    let mut servers: Vec<&str> = items
        .iter()
        .map(|i| i.account.as_str())
        .filter(|a| is_id(a))
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    servers.sort_unstable();
    let mut out = HashMap::new();
    if servers.is_empty() {
        return out;
    }
    let key = |i: &Item| (name(&i.path).to_lowercase(), i.size);
    let mut first: HashMap<(String, u64), Vec<&Item>> = HashMap::new();
    for i in items.iter().filter(|i| !is_id(&i.account)) {
        first.entry(key(i)).or_default().push(i);
    }
    for server in servers {
        let these = || items.iter().filter(|i| i.account == server);
        let mut pairs: Vec<(usize, &Item, &Item)> = these()
            .filter_map(|i| Some((i, first.get(&key(i))?)))
            .flat_map(|(i, some)| some.iter().map(move |o| (i, *o)))
            .filter(|(i, o)| same(i, o))
            .map(|(i, o)| (alike(&i.path, &o.path), i, o))
            .collect();
        // (those in folders of the same name first; and always the same ones)
        pairs.sort_by_key(|(n, i, o)| (std::cmp::Reverse(*n), i.id, o.id));
        let mut taken = HashSet::new();
        for (_, i, o) in pairs {
            if !out.contains_key(&i.id) && taken.insert(o.id) {
                out.insert(i.id, o.id);
            }
        }
        for i in these().filter(|i| !out.contains_key(&i.id)) {
            first.entry(key(i)).or_default().push(i);
        }
    }
    out
}

impl Library {
    /// These and the ones that are the same.
    pub fn copies(&self, items: &[i64]) -> rusqlite::Result<Vec<i64>> {
        let mut out = items.to_vec();
        let mut have: HashSet<i64> = items.iter().copied().collect();
        let mut others = self.db.prepare_cached(
            "SELECT item FROM main.twins WHERE of = ?1 OR of IN (SELECT of FROM main.twins WHERE item = ?1)
             UNION SELECT of FROM main.twins WHERE item = ?1",
        )?;
        for i in items {
            for o in others.query_map([i], |r| r.get(0))? {
                let o = o?;
                if have.insert(o) {
                    out.push(o);
                }
            }
        }
        Ok(out)
    }

    /// The ones this one is shown for.
    pub fn stands_for(&self, item: i64) -> rusqlite::Result<Vec<i64>> {
        self.db
            .prepare_cached("SELECT item FROM main.twins WHERE of = ?1")?
            .query_map([item], |r| r.get(0))?
            .collect()
    }

    /// Makes what's yours the same for these pairs (from `find`, which was given `items`): what either has
    /// when they're new, and from then on what the one that's shown has.
    pub fn twins_agree(&self, pairs: &HashMap<i64, i64>, items: &[Item]) -> rusqlite::Result<()> {
        let known: HashMap<i64, i64> = self
            .db
            .prepare("SELECT item, of FROM main.twins")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        if pairs.is_empty() && known.is_empty() {
            return Ok(());
        }
        // (of an account that's turned off they're still the same)
        let seen: HashSet<i64> = items.iter().map(|i| i.id).collect();
        let over = known
            .iter()
            .filter(|(i, o)| seen.contains(i) && seen.contains(o) && pairs.get(i) != Some(o));
        let new: Vec<(i64, i64)> = pairs
            .iter()
            .filter(|(i, o)| known.get(i) != Some(o))
            .map(|(i, o)| (*i, *o))
            .collect();
        self.batch(|l| {
            l.db.execute(
                "DELETE FROM main.twins WHERE item NOT IN (SELECT id FROM main.items)
                 OR of NOT IN (SELECT id FROM main.items)",
                [],
            )?;
            for (i, _) in over {
                l.db.execute("DELETE FROM main.twins WHERE item = ?1", [i])?;
            }
            for (i, o) in &new {
                l.db.prepare_cached(
                    "INSERT OR REPLACE INTO main.twins (item, of) VALUES (?1, ?2)",
                )?
                .execute(params![i, o])?;
            }
            Ok(())
        })?;
        // what a new one brings
        let (hearts, private) = (self.hearts()?, self.private()?);
        let (albums, marks) = (self.albums()?, self.marks()?);
        let one = |all: &HashSet<i64>| -> Vec<i64> {
            let either = new
                .iter()
                .filter(|(i, o)| all.contains(i) != all.contains(o));
            either.map(|(_, o)| *o).collect()
        };
        self.set_private(&one(&private), true)?;
        self.set_hearts(&one(&hearts), true)?;
        for a in albums.iter().filter(|a| a.rule.is_none()) {
            let brings: Vec<i64> = new
                .iter()
                .filter(|(i, o)| a.items.contains(i) && !a.items.contains(o))
                .map(|(_, o)| *o)
                .collect();
            if !brings.is_empty() {
                self.set_in_album(a.id, &brings, true)?;
            }
        }
        for (i, o) in &new {
            // (what you said about the one that's shown counts: also that it has no stars, or not
            // this tag)
            if let (Some(n), None) = (marks.kinds.get(i), marks.kinds.get(o)) {
                self.set_kind(&[*o], Some(*n))?;
            }
            let tags = marks.tags.get(i).map_or(&[][..], Vec::as_slice);
            if tags.is_empty() && !marks.stars.contains_key(i) {
                continue;
            }
            let (stars, tags) = self.unsaid(*o, tags)?;
            if let (Some(n), None, true) = (marks.stars.get(i), marks.stars.get(o), stars) {
                self.set_stars(&[*o], *n)?;
            }
            for t in tags {
                self.set_tag(&[*o], &t, true)?;
            }
        }
        // from then on
        let (hearts, private) = if new.is_empty() {
            (hearts, private)
        } else {
            (self.hearts()?, self.private()?)
        };
        for (table, all) in [("private", &private), ("hearts", &hearts)] {
            for on in [true, false] {
                let these: Vec<i64> = pairs
                    .iter()
                    .filter(|(i, o)| all.contains(o) == on && all.contains(i) != on)
                    .map(|(i, _)| *i)
                    .collect();
                if !these.is_empty() {
                    self.flag_these(table, &these, on)?;
                    crate::online::hearts_changed();
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NC: &str = "nextcloud:a@b";

    fn item(id: i64, account: &str, path: &str) -> Item {
        Item {
            id,
            account: account.into(),
            path: path.into(),
            size: 500,
            modified: 1_700_000_000,
            when: 1_700_000_000,
            ..Item::default()
        }
    }

    #[test]
    fn the_same_photo_in_two_services_is_one() {
        let all = [
            item(1, "/od", "Pictures/Trip/a.jpg"),
            item(2, NC, "Photos/Trip/A.JPG"),
            item(3, "/od", "b.jpg"),
        ];
        assert_eq!(find(&all), HashMap::from([(2, 1)]));
        // without a server there's nothing to look for
        let two = [item(1, "/od", "a.jpg"), item(2, "/work", "a.jpg")];
        assert!(find(&two).is_empty());
        // two servers
        let two = [item(1, "nextcloud:z", "a.jpg"), item(2, NC, "x/a.jpg")];
        assert_eq!(find(&two), HashMap::from([(1, 2)]));
    }

    #[test]
    fn when_in_doubt_both_show() {
        let a = item(1, "/od", "a.jpg");
        let b = |how: &dyn Fn(&mut Item)| {
            let mut b = item(2, NC, "a.jpg");
            how(&mut b);
            !find(&[a.clone(), b]).is_empty()
        };
        assert!(b(&|_| ()));
        assert!(b(&|b| b.modified += 1));
        assert!(!b(&|b| b.size += 1));
        assert!(!b(&|b| b.modified += 60));
        assert!(!b(&|b| b.path = "a-1.jpg".into()));
        assert!(!b(&|b| b.video = true));
        // uploaded by an app that doesn't keep the file's date: when it was taken says it
        let taken = |x: i64, y: i64| {
            let (mut a, mut b) = (a.clone(), item(2, NC, "a.jpg"));
            (a.dated, b.dated) = (true, true);
            (a.when, b.when) = (x, y);
            b.modified += 5000;
            !find(&[a, b]).is_empty()
        };
        assert!(taken(100, 100) && !taken(100, 101));
        // only the day is known, from the name: neither a proof nor a doubt
        let named = |modified: i64| {
            let (mut a, mut b) = (a.clone(), item(2, NC, "a.jpg"));
            (a.dated, b.dated, b.only_day) = (true, true, true);
            (a.when, b.when) = (0, 9 * 86_400);
            b.modified += modified;
            !find(&[a, b]).is_empty()
        };
        assert!(named(0) && !named(5000));
        // nothing in it: no proof of anything
        let (mut x, mut y) = (a.clone(), item(2, NC, "a.jpg"));
        (x.size, y.size) = (0, 0);
        assert!(find(&[x, y]).is_empty());
    }

    #[test]
    fn two_of_one_account_stay_two() {
        let all = [
            item(1, "/od", "Trip/a.jpg"),
            item(2, NC, "Copy/a.jpg"),
            item(3, NC, "Trip/a.jpg"),
        ];
        assert_eq!(find(&all), HashMap::from([(3, 1)]));
        let all = [
            item(1, "/od", "Trip/a.jpg"),
            item(2, "/od", "Copy/a.jpg"),
            item(3, NC, "Copy/a.jpg"),
        ];
        assert_eq!(find(&all), HashMap::from([(3, 2)]));
    }

    fn library() -> (Library, i64, i64) {
        let l = Library::in_memory().unwrap();
        for (account, path) in [("/od", "a.jpg"), (NC, "a.jpg")] {
            l.db.execute(
                "INSERT INTO items (account, path, video, size, modified, online) VALUES (?1, ?2, 0, 500, 7, 1)",
                [account, path],
            )
            .unwrap();
        }
        let id = |a: &str| l.id_of(a, "a.jpg").unwrap().unwrap();
        let (a, b) = (id("/od"), id(NC));
        (l, a, b)
    }

    fn look(l: &Library) -> HashMap<i64, i64> {
        let all = l.timeline().unwrap();
        let pairs = find(&all);
        l.twins_agree(&pairs, &all).unwrap();
        pairs
    }

    #[test]
    fn what_is_yours_goes_for_both() {
        let (l, a, b) = library();
        let album = l.new_album("Trip").unwrap();
        l.set_in_album(album, &[b], true).unwrap();
        l.set_hearts(&[a], true).unwrap();
        l.set_private(&[b], true).unwrap();
        l.set_stars(&[b], 4).unwrap();
        assert_eq!(look(&l), HashMap::from([(b, a)]));
        let both = HashSet::from([a, b]);
        assert_eq!(
            (l.hearts().unwrap(), l.private().unwrap()),
            (both.clone(), both.clone())
        );
        assert!(l.albums().unwrap()[0].items.contains(&a));
        assert_eq!(l.marks().unwrap().stars.get(&a), Some(&4));
        // either way round, and said once
        assert_eq!(l.set_hearts(&[b], false).unwrap(), [b]);
        assert!(l.hearts().unwrap().is_empty());
        look(&l);
        assert!(l.hearts().unwrap().is_empty(), "it doesn't come back");
        // another computer's choice comes for the one they share: the other follows
        l.flag_these("private", &[a], false).unwrap();
        look(&l);
        assert!(l.private().unwrap().is_empty());
        // one account is turned off: what's hidden stays hidden in both
        l.set_private(&[a], true).unwrap();
        let only: Vec<Item> = l
            .timeline()
            .unwrap()
            .into_iter()
            .filter(|i| i.id == b)
            .collect();
        l.twins_agree(&find(&only), &only).unwrap();
        assert!(l.private().unwrap().contains(&b));
        // it's another photo now: they part
        l.db.execute("UPDATE items SET size = 900 WHERE id = ?1", [b])
            .unwrap();
        assert!(look(&l).is_empty());
        l.set_hearts(&[a], true).unwrap();
        assert_eq!(l.hearts().unwrap(), HashSet::from([a]));
        // and the same again: what was taken away meanwhile doesn't come back from the other
        l.set_tag(&[b], "Sea", true).unwrap();
        l.set_tag(&[a], "Sea", true).unwrap();
        l.set_tag(&[a], "Sea", false).unwrap();
        l.set_stars(&[a], 0).unwrap();
        let size = "UPDATE items SET size = (SELECT size FROM items WHERE id = ?1) WHERE id = ?2";
        l.db.execute(size, [a, b]).unwrap();
        assert_eq!(look(&l).len(), 1);
        let marks = l.marks().unwrap();
        assert!(!marks.stars.contains_key(&a) && marks.tags.get(&a).is_none_or(Vec::is_empty));
    }

    #[test]
    fn nothing_is_written_down_of_photos_you_said_nothing_about() {
        let (l, a, b) = library();
        look(&l);
        let count = |sql| l.db.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("SELECT COUNT(*) FROM yours.files"), 0);
        assert_eq!(l.stands_for(a).unwrap(), [b]);
        // (the hidden one doesn't speak for the one that's shown)
        assert!(l.stands_for(b).unwrap().is_empty());
    }
}
