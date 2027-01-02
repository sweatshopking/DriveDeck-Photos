// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Who is in the photos. The faces found are in the library (they can be found again); the names,
//! and what the people named look like, are in the file of what's yours. None of it leaves this PC.
//!
//! A group's number is above zero for a person that was named or hidden, and below for a face
//! nobody has named yet.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, params};

use super::Library;
use crate::engine::faces::{self, Face, Frame, Kind, LONG, alike, shared};

/// This much alike, less what's usual (`faces::usual`), and it's the same one; and this much for
/// two groups to be one. A mix-up is worse than someone in two groups, which naming joins.
fn limits(pet: bool) -> (f32, f32) {
    #[cfg(test)]
    if let Ok(v) = std::env::var("DDP_LIMITS") {
        let v: Vec<f32> = v.split(' ').map(|v| v.parse().unwrap()).collect();
        return (v[0], v[1]);
    }
    if pet { (0.45, 0.5) } else { (0.38, 0.45) }
}

/// How many faces a named person is remembered by.
const LOOKS: usize = 24;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Person {
    pub id: i64,
    /// "" until it's given.
    pub name: String,
    pub hidden: bool,
    /// A person, or the kind of pet.
    pub kind: Kind,
    /// The library's numbers of the photos.
    pub items: HashSet<i64>,
    /// Their best face: its number, its photo, and where in it.
    pub face: (i64, i64, [f32; 4]),
    /// All of them, the best first.
    faces: Vec<(i64, i64, [f32; 4])>,
}

/// What a change to people was, to take it back.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Before {
    groups: Vec<(i64, i64)>,
    person: Option<(i64, String, i64)>,
    made: Option<i64>,
    looks: Vec<i64>,
    /// Albums that fill themselves with them, and who that was.
    albums: Vec<(i64, i64)>,
    /// A face that was pointed out: its photo, where in it, and what's noted of it in yours.
    added: Option<(i64, [f64; 5])>,
    pointed: Vec<i64>,
    /// The one it was taken for in that photo: where it is now, and how it was.
    was: Option<([f64; 5], FaceRow)>,
}

/// A face as it's kept: where and how sure, what it's like, and its kind.
pub(super) type FaceRow = ([f64; 5], Vec<u8>, i64);

fn row(f: &Face) -> FaceRow {
    let at = [f.x, f.y, f.w, f.h, f.sure].map(f64::from);
    (at, bytes(&f.like), f.kind as i64)
}

/// From five columns with where it is and how sure, what it's like, and its kind.
pub(super) fn face_row(r: &rusqlite::Row, from: usize) -> rusqlite::Result<FaceRow> {
    let mut at = [0.0; 5];
    for (i, v) in at.iter_mut().enumerate() {
        *v = r.get(from + i)?;
    }
    Ok((at, r.get(from + 5)?, r.get(from + 6)?))
}

fn frame(r: &FaceRow) -> Frame {
    std::array::from_fn(|i| r.0[i] as f32)
}

/// How much two frames are the same, when they're of the same one. (Kinds of pets are taken for each
/// other: only people are apart.)
fn same_one(a: &FaceRow, b: &FaceRow) -> Option<f32> {
    let much = shared(&frame(a), &frame(b)).0;
    (much > 0.5 && a.1.len() == b.1.len()).then_some(much)
}

/// A photo to look for faces in.
#[derive(Debug, Clone, PartialEq)]
pub struct ToLook {
    pub item: i64,
    pub account: String,
    pub path: String,
    pub modified: i64,
    /// It isn\'t on this computer.
    pub online: bool,
}

/// Which of them a search looks at besides the photos on this computer.
#[derive(Clone, Copy)]
pub(super) struct Of {
    pub videos: bool,
    pub online: bool,
}

fn bytes(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn numbers(b: &[u8]) -> Vec<f32> {
    b.as_chunks::<4>()
        .0
        .iter()
        .map(|c| f32::from_le_bytes(*c))
        .collect()
}

/// A group while sorting: the sum of its faces, how they are on average, and its photos.
struct Group {
    id: i64,
    /// (never compared with people)
    pet: bool,
    /// See `faces::usual`.
    usual: f32,
    sum: Vec<f32>,
    mid: Vec<f32>,
    items: HashSet<i64>,
    /// It got a face just now: it may have become like another group.
    new: bool,
}

impl Group {
    fn new(id: i64, long: usize) -> Self {
        Group {
            id,
            pet: long != LONG,
            usual: 0.0,
            sum: vec![0.0; long],
            mid: vec![0.0; long],
            items: HashSet::new(),
            new: false,
        }
    }

    fn add(&mut self, like: &[f32]) {
        self.sum.iter_mut().zip(like).for_each(|(a, b)| *a += b);
    }

    fn settle(&mut self) {
        self.mid = faces::one_long(self.sum.clone());
        self.usual = faces::usual(&self.mid);
    }
}

impl Person {
    /// Only what's in photos that are shown: the rest isn't counted, and none of it is their picture.
    /// Whether anything of them is left.
    pub fn only(&mut self, shown: impl Fn(i64) -> bool) -> bool {
        self.items.retain(|i| shown(*i));
        self.faces.retain(|f| shown(f.1));
        if let Some(best) = self.faces.first() {
            self.face = *best;
        }
        !self.faces.is_empty()
    }

    /// The number of the picture of them, for the window (`crate::people::face_key`).
    pub fn picture(&self) -> i64 {
        let at = if self.kind == Kind::Person {
            self.face.2
        } else {
            crate::people::pet_face(self.face.2)
        };
        crate::people::face_key(self.face.0, at)
    }
}

impl Library {
    /// Photos not looked at yet, or changed since: the newest first.
    /// `online`: those that are only online as well.
    pub fn to_look(&self, online: bool) -> rusqlite::Result<Vec<ToLook>> {
        self.not_done(
            "faced",
            faces::VERSION,
            Of {
                videos: false,
                online,
            },
        )
    }

    /// Those that a table of what was found has nothing of, or something old: the newest first, and
    /// what's here before what has to be fetched. One that's private is never fetched for this.
    pub(super) fn not_done(
        &self,
        table: &str,
        version: u32,
        of: Of,
    ) -> rusqlite::Result<Vec<ToLook>> {
        let mut all: Vec<ToLook> = self
            .db
            .prepare_cached(&format!(
                "SELECT i.id, i.account, i.path, i.modified, i.online FROM main.items i
                 LEFT JOIN main.{table} t ON t.item = i.id
                 WHERE (i.video = 0 OR ?1) AND (i.online = 0 OR ?2)
                     AND (t.item IS NULL OR t.version <> ?3 OR t.modified <> i.modified)
                 ORDER BY i.online, COALESCE(i.taken, i.modified) DESC"
            ))?
            .query_map(params![of.videos, of.online, version], |r| {
                Ok(ToLook {
                    item: r.get(0)?,
                    account: r.get(1)?,
                    path: r.get(2)?,
                    modified: r.get(3)?,
                    online: r.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        all.retain(|t| !super::twins::is_hidden(t.item));
        if of.online {
            let private = self.private()?;
            all.retain(|t| !(t.online && private.contains(&t.item)));
        }
        Ok(all)
    }

    /// How many photos were looked at.
    pub fn looked(&self) -> rusqlite::Result<HashSet<i64>> {
        self.db
            .prepare_cached(
                "SELECT f.item FROM main.faced f JOIN main.items i ON i.id = f.item
                 WHERE f.version = ?1 AND f.modified = i.modified",
            )?
            .query_map([faces::VERSION], |r| r.get(0))?
            .collect()
    }

    /// Keeps the faces of a photo, in place of any it had.
    pub fn put_faces(&self, t: &ToLook, found: &[Face]) -> rusqlite::Result<()> {
        self.put_rows(t.item, t.modified, found.iter().map(row).collect())
    }

    /// The same. Looked at once more, and the photo is still what it was: whoever was found in the
    /// same place stays who they were, and nobody with a name goes.
    pub(super) fn put_rows(
        &self,
        item: i64,
        modified: i64,
        mut found: Vec<FaceRow>,
    ) -> rusqlite::Result<()> {
        self.point_out(item, &mut found)?;
        let mut old: Vec<(i64, Option<i64>, FaceRow)> = self
            .db
            .prepare_cached(
                "SELECT f.id, f.grp, f.x, f.y, f.w, f.h, f.sure, f.like, f.kind FROM main.faces f
                 JOIN main.faced d ON d.item = f.item AND d.modified = ?2 WHERE f.item = ?1",
            )?
            .query_map([item, modified], |r| {
                Ok((r.get(0)?, r.get(1)?, face_row(r, 2)?))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut pairs: Vec<(f32, usize, usize)> = Vec::new();
        for (i, f) in found.iter().enumerate() {
            let much = old.iter().enumerate();
            pairs.extend(much.filter_map(|(k, o)| Some((same_one(f, &o.2)?, i, k))));
        }
        pairs.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut is: Vec<Option<i64>> = vec![None; found.len()];
        let mut taken: HashSet<i64> = HashSet::new();
        for (_, i, k) in pairs {
            if is[i].is_none() && taken.insert(old[k].0) {
                is[i] = Some(old[k].0);
            }
        }
        old.retain(|o| taken.contains(&o.0) || o.1.is_some_and(|g| g > 0));
        let stay: HashSet<i64> = old.iter().map(|o| o.0).collect();
        let all: Vec<i64> = self
            .db
            .prepare_cached("SELECT id FROM main.faces WHERE item = ?1")?
            .query_map([item], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in all.into_iter().filter(|id| !stay.contains(id)) {
            self.db
                .execute("DELETE FROM main.faces WHERE id = ?1", [id])?;
        }
        for (f, id) in found.iter().zip(is) {
            match id {
                Some(id) => self.change_face(id, f)?,
                None => self.new_face(item, f)?,
            }
        }
        self.db.execute(
            "INSERT OR REPLACE INTO main.faced (item, version, modified) VALUES (?1, ?2, ?3)",
            params![item, faces::VERSION, modified],
        )?;
        Ok(())
    }

    fn new_face(&self, item: i64, (at, like, kind): &FaceRow) -> rusqlite::Result<()> {
        self.db.prepare_cached(
            "INSERT INTO main.faces (item, x, y, w, h, sure, like, kind) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        )?
        .execute(params![item, at[0], at[1], at[2], at[3], at[4], like, kind])
        .map(|_| ())
    }

    fn change_face(&self, id: i64, (at, like, kind): &FaceRow) -> rusqlite::Result<()> {
        self.db.prepare_cached(
            "UPDATE main.faces SET x = ?2, y = ?3, w = ?4, h = ?5, sure = ?6, like = ?7, kind = ?8 WHERE id = ?1",
        )?
        .execute(params![id, at[0], at[1], at[2], at[3], at[4], like, kind])
        .map(|_| ())
    }

    /// What you pointed out in a photo, along with what was found in it.
    fn point_out(&self, item: i64, found: &mut Vec<FaceRow>) -> rusqlite::Result<()> {
        type Was = Option<[f64; 4]>;
        let told: Vec<(FaceRow, Was)> = self
            .db
            .prepare_cached(
                "SELECT p.x, p.y, p.w, p.h, p.sure, p.like, p.kind, p.was_x, p.was_y, p.was_w, p.was_h
                 FROM yours.pointed p JOIN yours.files f ON f.id = p.file
                 JOIN main.items i ON i.account = f.account AND i.path = f.path
                 WHERE i.id = ?1 AND i.modified = p.modified ORDER BY p.rowid",
            )?
            .query_map([item], |r| {
                let mut was = [0.0; 4];
                for (i, v) in was.iter_mut().enumerate() {
                    match r.get(7 + i)? {
                        Some(x) => *v = x,
                        None => return Ok((face_row(r, 0)?, None)),
                    }
                }
                Ok((face_row(r, 0)?, Some(was)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        for (face, was) in told {
            let now = found.iter().filter_map(|f| same_one(f, &face));
            let now = now.fold(0.0, f32::max);
            match was {
                // (else it's found by now without your help)
                None if now == 0.0 => found.push(face),
                None => {}
                // the frame that had both is this one's alone
                Some([x, y, w, h]) => {
                    let was = ([x, y, w, h, 0.0], face.1.clone(), face.2);
                    let both = |f: &FaceRow| same_one(f, &was).is_some_and(|much| much > now);
                    if let Some(f) = found.iter_mut().find(|f| both(f)) {
                        *f = face;
                    }
                }
            }
        }
        Ok(())
    }

    /// The faces in a photo: number, where, and the kind.
    pub fn faces_in(&self, item: i64) -> rusqlite::Result<Vec<(i64, Frame, Kind)>> {
        self.db
            .prepare_cached("SELECT id, x, y, w, h, kind FROM main.faces WHERE item = ?1")?
            .query_map([item], |r| {
                let at = [r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?];
                Ok((r.get(0)?, at, Kind::of(r.get(5)?)))
            })?
            .collect()
    }

    /// Somebody you pointed out in a photo: `new`, and the one they were taken for as it is without
    /// them, if their frame had both (its number, that frame, and how it is now). It's noted in yours
    /// too, as what's found can be found anew. None: that photo isn't there any more.
    pub fn add_face(
        &self,
        item: i64,
        new: &Face,
        other: Option<(i64, Frame, Face)>,
    ) -> rusqlite::Result<Option<Before>> {
        self.batch(|_| {
            let Some(file) = self.yours_id(item)? else {
                return Ok(None);
            };
            let new = row(new);
            let mut before = Before::default();
            // (found meanwhile, as it's being looked at again; or pointed out twice)
            let there: Vec<FaceRow> = self
                .db
                .prepare("SELECT x, y, w, h, sure, like, kind FROM main.faces WHERE item = ?1")?
                .query_map([item], |r| face_row(r, 0))?
                .collect::<rusqlite::Result<_>>()?;
            let both = |f: &FaceRow| other.as_ref().is_some_and(|o| o.1 == frame(f));
            if there.iter().any(|f| !both(f) && same_one(f, &new).is_some()) {
                return Ok(Some(before));
            }
            let mut note = |(at, like, kind): &FaceRow, was: Option<[f64; 5]>| {
                let was = |i: usize| was.map(|w| w[i]);
                self.db.execute(
                    "INSERT INTO yours.pointed (file, modified, kind, x, y, w, h, sure, like, was_x, was_y, was_w, was_h)
                     SELECT ?1, modified, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12 FROM main.items WHERE id = ?13",
                    params![file, kind, at[0], at[1], at[2], at[3], at[4], like, was(0), was(1), was(2), was(3), item],
                )?;
                before.pointed.push(self.db.last_insert_rowid());
                Ok::<_, rusqlite::Error>(())
            };
            if let Some((id, had, now)) = &other {
                let was = self.db.query_row(
                    "SELECT x, y, w, h, sure, like, kind FROM main.faces WHERE id = ?1 AND item = ?2",
                    [*id, item],
                    |r| face_row(r, 0),
                )
                .optional()?;
                if let Some(was) = was.filter(|was| frame(was) == *had) {
                    let now = row(now);
                    note(&now, Some(was.0))?;
                    self.change_face(*id, &now)?;
                    before.was = Some((now.0, was));
                }
            }
            note(&new, None)?;
            self.new_face(item, &new)?;
            before.added = Some((item, new.0));
            Ok(Some(before))
        })
    }

    /// Puts the faces that are in no group yet in the one they fit, or a new one. True if any were.
    pub fn sort_faces(&self) -> rusqlite::Result<bool> {
        self.sort_with(false, |_, _| false)
    }

    /// The same after a change, which then has what to put back if it's taken back: someone new in a
    /// group can make it one with another.
    pub fn sort_after(&self, change: &mut Before) -> rusqlite::Result<()> {
        let groups = || -> rusqlite::Result<HashMap<i64, i64>> {
            self.db
                .prepare("SELECT id, grp FROM main.faces WHERE grp IS NOT NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect()
        };
        let mut was = groups()?;
        self.sort_faces()?;
        let now = groups()?;
        was.retain(|face, g| now.get(face).is_some_and(|n| n != g));
        change.groups.extend(was);
        Ok(())
    }

    /// Forgets how the faces were put together, and those in photos that aren't shown any more
    /// (`out`), and sorts what's left from the start. The names given stay, and so does what was
    /// said about who is who.
    pub fn sort_again(&self, out: impl Fn(&str, &str) -> bool) -> rusqlite::Result<()> {
        self.sort_with(true, out).map(|_| ())
    }

    /// Works out who is who without keeping others from writing (with many faces it takes seconds,
    /// and the window writes too), then notes it all at once, unless something changed meanwhile:
    /// then again, and the third time nobody else gets in between.
    fn sort_with(&self, afresh: bool, out: impl Fn(&str, &str) -> bool) -> rusqlite::Result<bool> {
        let version = || -> rusqlite::Result<(i64, i64)> {
            let one = |of: &str| {
                let ask = format!("PRAGMA {of}.data_version");
                self.db.query_row(&ask, [], |r| r.get(0))
            };
            Ok((one("main")?, one("yours")?))
        };
        for _ in 0..2 {
            let was = version()?;
            let gone = self.faces_out(afresh, &out)?;
            let sorted = self.sorted(afresh, &gone)?;
            let done = self.batch(|_| {
                if version()? != was {
                    return Ok(false);
                }
                self.put_sorted(&gone, sorted.as_deref().unwrap_or_default())?;
                Ok(true)
            })?;
            if done {
                return Ok(sorted.is_some());
            }
        }
        self.batch(|_| {
            let gone = self.faces_out(afresh, &out)?;
            let sorted = self.sorted(afresh, &gone)?;
            self.put_sorted(&gone, sorted.as_deref().unwrap_or_default())?;
            Ok(sorted.is_some())
        })
    }

    /// The photos whose faces are to be forgotten: they aren't shown any more.
    fn faces_out(
        &self,
        afresh: bool,
        out: impl Fn(&str, &str) -> bool,
    ) -> rusqlite::Result<HashSet<i64>> {
        if !afresh {
            return Ok(HashSet::new());
        }
        self.db
            .prepare(
                "SELECT i.id, i.account, i.path FROM main.faced f
                 JOIN main.items i ON i.id = f.item",
            )?
            .query_map([], |r| {
                Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?))
            })?
            .filter_map(|r| {
                r.map(|(id, account, path)| out(&account, &path).then_some(id))
                    .transpose()
            })
            .collect()
    }

    /// Notes which group each face is in now, and forgets the faces of photos that are gone.
    fn put_sorted(&self, gone: &HashSet<i64>, sorted: &[(i64, i64)]) -> rusqlite::Result<()> {
        self.db.execute_batch(
            "DELETE FROM main.faces WHERE item NOT IN (SELECT id FROM main.items);
             DELETE FROM main.faced WHERE item NOT IN (SELECT id FROM main.items);",
        )?;
        for id in gone {
            self.db
                .execute("DELETE FROM main.faces WHERE item = ?1", [id])?;
            self.db
                .execute("DELETE FROM main.faced WHERE item = ?1", [id])?;
        }
        let mut put = self
            .db
            .prepare("UPDATE main.faces SET grp = ?2 WHERE id = ?1")?;
        for (face, group) in sorted {
            put.execute([face, group])?;
        }
        Ok(())
    }

    /// The faces whose group is another now, with that group. None: there was nothing to sort.
    fn sorted(
        &self,
        afresh: bool,
        gone: &HashSet<i64>,
    ) -> rusqlite::Result<Option<Vec<(i64, i64)>>> {
        type Row = (i64, i64, Option<i64>, Vec<f32>, f32);
        let mut all: Vec<Row> = self
            .db
            .prepare(
                "SELECT id, item, grp, like, sure FROM main.faces
                 WHERE item IN (SELECT id FROM main.items) ORDER BY w * h * sure DESC",
            )?
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    numbers(&r.get::<_, Vec<u8>>(3)?),
                    r.get(4)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        all.retain(|f| !gone.contains(&f.1));
        let before: HashMap<i64, i64> = all.iter().filter_map(|f| Some((f.0, f.2?))).collect();
        if afresh {
            all.iter_mut().for_each(|f| f.2 = None);
        }
        if all.iter().all(|f| f.2.is_some()) {
            return Ok(None);
        }
        let mut now: HashMap<i64, i64> = all.iter().filter_map(|f| Some((f.0, f.2?))).collect();
        let mut groups: Vec<Group> = Vec::new();
        let mut at: HashMap<i64, usize> = HashMap::new();
        let mut group = |id: i64, long: usize, groups: &mut Vec<Group>| {
            *at.entry(id).or_insert_with(|| {
                groups.push(Group::new(id, long));
                groups.len() - 1
            })
        };
        // (the people named come first, also ones with no photo here just now)
        let mut not: HashMap<i64, Vec<(f32, Vec<f32>)>> = HashMap::new();
        for row in self
            .db
            .prepare(
                "SELECT l.person, l.like, l.them FROM yours.looks l
                 JOIN yours.people p ON p.id = l.person WHERE p.hidden < 2",
            )?
            .query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    numbers(&r.get::<_, Vec<u8>>(1)?),
                    r.get::<_, bool>(2)?,
                ))
            })?
        {
            let (person, like, them) = row?;
            if them {
                let g = group(person, like.len(), &mut groups);
                groups[g].add(&like);
            } else {
                not.entry(person)
                    .or_default()
                    .push((faces::usual(&like), like));
            }
        }
        for (_, item, g, like, _) in &all {
            if let Some(g) = g {
                let g = group(*g, like.len(), &mut groups);
                groups[g].add(like);
                groups[g].items.insert(*item);
            }
        }
        groups.iter_mut().for_each(Group::settle);
        // (someone said this isn't them: nor is a face more like that one than like them)
        let barred = |g: &Group, like: &[f32], usual: f32, fits: f32| {
            let least = fits.max(limits(g.pet).0);
            not.get(&g.id)
                .is_some_and(|n| n.iter().any(|(u, x)| alike(x, like) - u - usual > least))
        };
        for (id, item, _, like, sure) in all.iter().filter(|f| f.2.is_none()) {
            let (usual, pet) = (faces::usual(like), like.len() != LONG);
            // (one that's half hidden is easily taken for somebody else: it has to be as much like
            // them as two groups)
            let least = if pet { Kind::Dog } else { Kind::Person }.sure();
            let same = if *sure < least {
                limits(pet).1
            } else {
                limits(pet).0
            };
            // (nobody is in a photo twice)
            let best = groups
                .iter()
                .enumerate()
                .filter(|(_, g)| g.pet == pet && !g.items.contains(item))
                .map(|(i, g)| (i, alike(&g.mid, like) - g.usual - usual))
                .filter(|(i, fits)| *fits > same && !barred(&groups[*i], like, usual, *fits))
                .max_by(|a, b| a.1.total_cmp(&b.1));
            let i = best.map_or_else(
                || {
                    groups.push(Group::new(-id, like.len()));
                    groups.len() - 1
                },
                |b| b.0,
            );
            groups[i].add(like);
            groups[i].settle();
            groups[i].items.insert(*item);
            groups[i].new = true;
            now.insert(*id, groups[i].id);
        }
        // Groups that turned out to be one: into the named one, else the bigger one.
        groups.sort_by_key(|g| (g.id < 0, std::cmp::Reverse(g.items.len())));
        // (which went into which: that one may go into another later)
        let mut into: HashMap<i64, i64> = HashMap::new();
        // (groups nothing was added to were compared before: with thousands of them, going over all
        // of it again every time would take seconds. The named are few, and worth it.)
        groups.iter_mut().for_each(|g| g.new |= g.id > 0);
        // (again after any joined: what they became may be like one looked at before)
        loop {
            let count = groups.len();
            let mut i = 0;
            while i < groups.len() {
                let mut k = i + 1;
                while k < groups.len() {
                    if groups[k].id > 0
                        || groups[i].pet != groups[k].pet
                        || !(groups[i].new || groups[k].new)
                    {
                        k += 1;
                        continue;
                    }
                    let fits =
                        alike(&groups[i].mid, &groups[k].mid) - groups[i].usual - groups[k].usual;
                    // (two people that were both named stay two; so do two often seen together)
                    let both = groups[i].items.intersection(&groups[k].items).count();
                    if fits > limits(groups[i].pet).1
                        && both * 20 <= groups[k].items.len()
                        && !barred(&groups[i], &groups[k].mid, groups[k].usual, fits)
                    {
                        let g = groups.swap_remove(k);
                        into.insert(g.id, groups[i].id);
                        groups[i].add(&g.sum);
                        groups[i].settle();
                        groups[i].items.extend(g.items);
                        // (it's a little different now: those passed over are looked at too)
                        if !std::mem::replace(&mut groups[i].new, true) {
                            k = i + 1;
                        }
                    } else {
                        k += 1;
                    }
                }
                i += 1;
            }
            if groups.len() == count {
                break;
            }
        }
        for g in now.values_mut() {
            while let Some(to) = into.get(g) {
                *g = *to;
            }
        }
        now.retain(|face, g| before.get(face) != Some(g));
        Ok(Some(now.into_iter().collect()))
    }

    /// Everyone, those in the most photos first.
    pub fn people(&self) -> rusqlite::Result<Vec<Person>> {
        let named: HashMap<i64, (String, i64)> = self
            .db
            .prepare("SELECT id, name, hidden FROM yours.people")?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out: Vec<Person> = Vec::new();
        let mut at: HashMap<i64, usize> = HashMap::new();
        let mut rows = self.db.prepare(
            // (the best face: big and sure, but one of many small ones isn't)
            "SELECT f.grp, f.id, f.item, f.x, f.y, f.w, f.h, f.kind FROM main.faces f
             JOIN main.items i ON i.id = f.item
             WHERE f.grp IS NOT NULL ORDER BY f.sure * MIN(f.h, 0.4) DESC",
        )?;
        let mut rows = rows.query([])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let i = *at.entry(id).or_insert_with(|| {
                out.push(Person {
                    id,
                    ..Person::default()
                });
                out.len() - 1
            });
            if out[i].items.is_empty() {
                let (name, hidden) = named.get(&id).cloned().unwrap_or_default();
                out[i].name = name;
                out[i].hidden = hidden > 0;
                out[i].kind = Kind::of(r.get(7)?);
            }
            let face = (
                r.get(1)?,
                r.get(2)?,
                [r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?],
            );
            if out[i].faces.is_empty() {
                out[i].face = face;
            }
            out[i].faces.push(face);
            out[i].items.insert(r.get(2)?);
        }
        out.sort_by_key(|p| (std::cmp::Reverse(p.items.len()), p.id));
        Ok(out)
    }

    fn groups_of(&self, group: i64) -> rusqlite::Result<Vec<(i64, i64)>> {
        self.db
            .prepare_cached("SELECT id, grp FROM main.faces WHERE grp = ?1")?
            .query_map([group], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    /// Albums that fill themselves with someone go along when that's someone else now.
    fn albums_follow(&self, from: i64, to: i64) -> rusqlite::Result<Vec<(i64, i64)>> {
        let all: Vec<i64> = self
            .db
            .prepare("SELECT id FROM yours.albums WHERE json_extract(rule, '$.person') = ?1")?
            .query_map([from], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for a in &all {
            self.album_of(*a, to)?;
        }
        Ok(all.into_iter().map(|a| (a, from)).collect())
    }

    fn album_of(&self, album: i64, person: i64) -> rusqlite::Result<()> {
        self.db
            .execute(
                "UPDATE yours.albums SET rule = json_set(rule, '$.person', ?2) WHERE id = ?1",
                [album, person],
            )
            .map(|_| ())
    }

    fn person(&self, id: i64) -> rusqlite::Result<Option<(i64, String, i64)>> {
        self.db
            .query_row(
                "SELECT id, name, hidden FROM yours.people WHERE id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
    }

    /// Remembers what a person looks like by some of a group's faces, the best and spread out.
    fn remember(&self, person: i64, group: i64) -> rusqlite::Result<Vec<i64>> {
        let all: Vec<Vec<u8>> = self
            .db
            .prepare_cached(
                "SELECT like FROM main.faces WHERE grp = ?1 ORDER BY w * h * sure DESC",
            )?
            .query_map([group], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let step = all.len().div_ceil(LOOKS).max(1);
        let mut added = Vec::new();
        for like in all.iter().step_by(step) {
            self.db.execute(
                "INSERT INTO yours.looks (person, like, them) VALUES (?1, ?2, 1)",
                params![person, like],
            )?;
            added.push(self.db.last_insert_rowid());
        }
        Ok(added)
    }

    /// Whether a group is a pet (what those are like is said in more numbers).
    pub(super) fn is_pet(&self, group: i64) -> rusqlite::Result<bool> {
        let long: Option<i64> = self
            .db
            .query_row(
                "SELECT length(like) FROM main.faces WHERE grp = ?1
                 UNION ALL SELECT length(like) FROM yours.looks WHERE person = ?1 LIMIT 1",
                [group],
                |r| r.get(0),
            )
            .optional()?;
        Ok(long.is_some_and(|l| l != LONG as i64 * 4))
    }

    /// Gives a group a name. With the name of someone there already, they're the same person: their
    /// photos go together. Says who it is now.
    pub fn name_person(&self, group: i64, name: &str) -> rusqlite::Result<(i64, Before)> {
        self.batch(|_| {
            let pet = self.is_pet(group)?;
            // (a dog called like someone is still a dog)
            let mut other = None;
            for (id, n) in self
                .db
                .prepare("SELECT id, name FROM yours.people WHERE hidden < 2 AND id <> ?1")?
                .query_map([group], |r| Ok((r.get(0)?, r.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<(i64, String)>>>()?
            {
                if n.to_lowercase() == name.to_lowercase() && self.is_pet(id)? == pet {
                    other = Some(id);
                    break;
                }
            }
            let mut before = Before {
                person: self.person(group)?,
                ..Before::default()
            };
            if let (None, Some(p)) = (other, &before.person) {
                self.db.execute(
                    "UPDATE yours.people SET name = ?2, hidden = 0 WHERE id = ?1",
                    params![p.0, name],
                )?;
                return Ok((group, before));
            }
            let to = match other {
                Some(p) => p,
                None => {
                    self.db
                        .execute("INSERT INTO yours.people (name) VALUES (?1)", [name])?;
                    before.made = Some(self.db.last_insert_rowid());
                    self.db.last_insert_rowid()
                }
            };
            before.groups = self.groups_of(group)?;
            before.looks = self.remember(to, group)?;
            self.db
                .execute("UPDATE main.faces SET grp = ?2 WHERE grp = ?1", [group, to])?;
            before.albums = self.albums_follow(group, to)?;
            // (2: they're someone else now)
            self.db
                .execute("UPDATE yours.people SET hidden = 2 WHERE id = ?1", [group])?;
            Ok((to, before))
        })
    }

    /// Leaves someone out of the People page, or shows them again.
    pub fn hide_person(&self, group: i64, hide: bool) -> rusqlite::Result<Before> {
        self.batch(|_| {
            let mut before = Before {
                person: self.person(group)?,
                ..Before::default()
            };
            if before.person.is_some() {
                self.db.execute(
                    "UPDATE yours.people SET hidden = ?2 WHERE id = ?1",
                    params![group, hide],
                )?;
                return Ok(before);
            }
            self.db
                .execute("INSERT INTO yours.people (hidden) VALUES (?1)", [hide])?;
            let to = self.db.last_insert_rowid();
            before.made = Some(to);
            before.groups = self.groups_of(group)?;
            before.looks = self.remember(to, group)?;
            self.db
                .execute("UPDATE main.faces SET grp = ?2 WHERE grp = ?1", [group, to])?;
            before.albums = self.albums_follow(group, to)?;
            Ok(before)
        })
    }

    /// These photos aren't of them. Their faces there become someone nobody has named.
    pub fn not_them(&self, group: i64, items: &[i64]) -> rusqlite::Result<Before> {
        self.batch(|_| {
            let mut before = Before::default();
            for item in items {
                let faces: Vec<(i64, Vec<u8>)> = self
                    .db
                    .prepare_cached("SELECT id, like FROM main.faces WHERE grp = ?1 AND item = ?2")?
                    .query_map([group, *item], |r| Ok((r.get(0)?, r.get(1)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                for (id, like) in faces {
                    before.groups.push((id, group));
                    if group > 0 {
                        self.db.execute(
                            "INSERT INTO yours.looks (person, like, them) VALUES (?1, ?2, 0)",
                            params![group, like],
                        )?;
                        before.looks.push(self.db.last_insert_rowid());
                    }
                    // (a group is called after its first face: that one leaving can't keep the name)
                    let new = if -id == group { -id - (1 << 40) } else { -id };
                    self.db
                        .execute("UPDATE main.faces SET grp = ?2 WHERE id = ?1", [id, new])?;
                }
            }
            Ok(before)
        })
    }

    /// Takes a change to people back.
    pub fn people_back(&self, b: &Before) -> rusqlite::Result<()> {
        self.batch(|_| {
            for (face, group) in &b.groups {
                self.db.execute(
                    "UPDATE main.faces SET grp = ?2 WHERE id = ?1",
                    [face, group],
                )?;
            }
            for (album, person) in &b.albums {
                self.album_of(*album, *person)?;
            }
            if let Some(made) = b.made {
                // (found since then: they're sorted again)
                self.db
                    .execute("UPDATE main.faces SET grp = NULL WHERE grp = ?1", [made])?;
                self.db
                    .execute("DELETE FROM yours.people WHERE id = ?1", [made])?;
            }
            for l in &b.looks {
                self.db
                    .execute("DELETE FROM yours.looks WHERE rowid = ?1", [l])?;
            }
            for p in &b.pointed {
                self.db
                    .execute("DELETE FROM yours.pointed WHERE rowid = ?1", [p])?;
            }
            // (by where they are: looked at again since, they may have other numbers)
            if let Some((item, added)) = b.added {
                let there = |at: &[f64; 5]| {
                    self.db
                        .query_row(
                            "SELECT id FROM main.faces
                             WHERE item = ?1 AND x = ?2 AND y = ?3 AND w = ?4 AND h = ?5",
                            params![item, at[0], at[1], at[2], at[3]],
                            |r| r.get::<_, i64>(0),
                        )
                        .optional()
                };
                if let Some(id) = there(&added)? {
                    self.db
                        .execute("DELETE FROM main.faces WHERE id = ?1", [id])?;
                }
                if let Some((now, was)) = &b.was
                    && let Some(id) = there(now)?
                {
                    self.change_face(id, was)?;
                }
            }
            if let Some((id, name, hidden)) = &b.person {
                self.db.execute(
                    "UPDATE yours.people SET name = ?2, hidden = ?3 WHERE id = ?1",
                    params![id, name, hidden],
                )?;
            }
            Ok(())
        })
    }

    /// Forgets every face and every name, and leaves nothing of them in the files.
    pub fn forget_people(&self) -> rusqlite::Result<()> {
        self.db
            .execute_batch("PRAGMA main.secure_delete = ON; PRAGMA yours.secure_delete = ON;")?;
        self.batch(|_| {
            self.db.execute_batch(
                "DELETE FROM main.faces; DELETE FROM main.faced;
                 DELETE FROM yours.looks; DELETE FROM yours.people; DELETE FROM yours.pointed;
                 DELETE FROM yours.facts WHERE key LIKE '[\"person\"%' OR key LIKE '[\"look\"%';
                 INSERT OR REPLACE INTO yours.facts (account, key, value, at, who)
                     VALUES ('', '[\"forgot\",\"people\"]', '1', 1, '');",
            )
        })?;
        for name in ["main", "yours"] {
            // (what's written ahead has them too, until it's put away. Another window may be reading:
            // then it's put away later.)
            let _ = self.db.query_row(
                &format!("PRAGMA {name}.wal_checkpoint(TRUNCATE)"),
                [],
                |_| Ok(()),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Someone's face: the same main direction, and a little of another each time.
    fn face(who: usize, n: usize) -> Face {
        let mut like = vec![0.0; LONG];
        like[who] = 1.0;
        like[40 + (who * 7 + n) % 80] = 0.6;
        Face {
            kind: Kind::Person,
            x: 0.2,
            y: 0.2,
            w: 0.2,
            h: 0.2,
            sure: 0.9,
            like: faces::one_long(like),
        }
    }

    fn library(photos: &[&[usize]]) -> Library {
        let lib = Library::in_memory().unwrap();
        for (n, who) in photos.iter().enumerate() {
            add(&lib, n, who);
        }
        lib.sort_faces().unwrap();
        lib
    }

    fn add(lib: &Library, n: usize, who: &[usize]) {
        lib.db
            .execute(
                "INSERT INTO items (account, path, size, modified) VALUES ('a', ?1, 1, ?2)",
                params![format!("{n}.jpg"), n as i64],
            )
            .unwrap();
        let t = lib.to_look(false).unwrap().remove(0);
        let found: Vec<Face> = who.iter().map(|w| face(*w, n)).collect();
        lib.put_faces(&t, &found).unwrap();
    }

    #[test]
    fn albums_of_someone_follow_them() {
        let lib = library(&[&[0], &[0], &[1], &[1]]);
        let all = lib.people().unwrap();
        let (a, b) = (all[0].id, all[1].id);
        let album = lib.new_album("Them").unwrap();
        let rule = |p| crate::library::yours::Rule {
            person: Some(p),
            ..Default::default()
        };
        let who = || lib.albums().unwrap()[0].rule.as_ref().unwrap().person;
        lib.set_rule(album, &rule(a)).unwrap();
        // (named, the same as someone else, and both taken back)
        let (ann, first) = lib.name_person(a, "Ann").unwrap();
        assert!(ann != a && who() == Some(ann));
        let (other, _) = lib.name_person(b, "Bea").unwrap();
        let (now, merged) = lib.name_person(ann, "bea").unwrap();
        assert!(now == other && who() == Some(other));
        lib.people_back(&merged).unwrap();
        assert_eq!(who(), Some(ann));
        lib.people_back(&first).unwrap();
        assert_eq!(who(), Some(a));
        // (left out without a name)
        let left = lib.hide_person(a, true).unwrap();
        assert!(who() != Some(a));
        lib.people_back(&left).unwrap();
        assert_eq!(who(), Some(a));
    }

    fn sizes(lib: &Library) -> Vec<(String, usize)> {
        let all = lib.people().unwrap();
        all.into_iter()
            .filter(|p| !p.hidden)
            .map(|p| (p.name, p.items.len()))
            .collect()
    }

    #[test]
    fn left_out_photos_dont_count() {
        let lib = library(&[&[1], &[1], &[1], &[1, 2], &[2], &[2]]);
        let id = |n: usize| lib.id_of("a", &format!("{n}.jpg")).unwrap().unwrap();
        let ann = lib
            .people()
            .unwrap()
            .into_iter()
            .find(|p| p.items.contains(&id(0)))
            .unwrap();
        lib.name_person(ann.id, "Ann").unwrap();
        // (three of Ann's four photos are left out, with her picture among them)
        let shown = |i: i64| i != id(0) && i != id(1) && i != id(2);
        let mut all = lib.people().unwrap();
        all.retain_mut(|p| p.only(shown));
        let ann = all.iter().find(|p| p.name == "Ann").unwrap();
        assert_eq!((ann.items.len(), ann.face.1), (1, id(3)));
        all.retain_mut(|p| p.only(|i| i == id(4)));
        assert_eq!(all.len(), 1, "nothing of her is shown: she isn't there");

        // sorted again: the name is still hers, and what's left out has no faces any more
        lib.sort_again(|_, path| ["0.jpg", "1.jpg"].contains(&path))
            .unwrap();
        assert_eq!(sizes(&lib)[..], [(String::new(), 3), ("Ann".into(), 2)]);
        assert_eq!(
            lib.to_look(false).unwrap().len(),
            2,
            "back in Photos: looked at again"
        );
    }

    #[test]
    #[ignore = "how long a big library takes"]
    fn sorting_many() {
        let lib = Library::in_memory().unwrap();
        let mut seed = 7u64;
        let mut rnd = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 40) as f32 / 8388608.0 - 1.0
        };
        let who: Vec<Vec<f32>> = (0..3000)
            .map(|_| (0..LONG).map(|_| rnd()).collect())
            .collect();
        lib.batch(|l| {
            for n in 0..20_000usize {
                let like = who[n % 3000].iter().map(|v| v + rnd() * 0.5).collect();
                let t = ToLook { item: n as i64, account: "a".into(), path: format!("{n}"), modified: 1, online: false };
                l.db.execute("INSERT INTO items (id, account, path, video, size, modified, meta_version) VALUES (?1,'a',?2,0,1,1,1)", params![n as i64, t.path])?;
                l.put_faces(&t, &[Face { kind: Kind::Person, x: 0.1, y: 0.1, w: 0.2, h: 0.2, sure: 0.9, like: faces::one_long(like) }])?;
            }
            Ok(())
        }).unwrap();
        let t = std::time::Instant::now();
        lib.sort_faces().unwrap();
        println!(
            "all: {:?}, groups {}",
            t.elapsed(),
            lib.people().unwrap().len()
        );
        lib.db
            .execute("UPDATE faces SET grp = NULL WHERE id % 200 = 0", [])
            .unwrap();
        let t = std::time::Instant::now();
        lib.sort_faces().unwrap();
        println!(
            "100 more: {:?}, groups {}",
            t.elapsed(),
            lib.people().unwrap().len()
        );
    }

    /// The app's own grouping of known faces: `DDP_TRUTH` has a line for each ("0" or "1" for a
    /// pet, then its numbers), `DDP_OUT` gets the group of each. See `tools/strangers.py`.
    #[test]
    #[ignore = "needs a list of faces"]
    fn groups_of_a_list() {
        let read = std::fs::read_to_string(std::env::var("DDP_TRUTH").unwrap()).unwrap();
        let lib = Library::in_memory().unwrap();
        lib.batch(|l| {
            for (n, line) in read.lines().enumerate() {
                let mut v = line.split(' ').map(|v| v.parse::<f32>().unwrap());
                let kind = if v.next() == Some(1.0) { Kind::Dog } else { Kind::Person };
                let t = ToLook { item: n as i64, account: "a".into(), path: format!("{n}"), modified: 1, online: false };
                l.db.execute("INSERT INTO items (id, account, path, video, size, modified, meta_version) VALUES (?1,'a',?2,0,1,1,1)", params![n as i64, t.path])?;
                l.put_faces(&t, &[Face { kind, x: 0.1, y: 0.1, w: 0.2, h: 0.2, sure: 0.9, like: v.collect() }])?;
            }
            Ok(())
        }).unwrap();
        let t = std::time::Instant::now();
        lib.sort_faces().unwrap();
        println!("sorted in {:?}", t.elapsed());
        let mut out = String::new();
        let mut q = lib
            .db
            .prepare("SELECT grp FROM faces ORDER BY item")
            .unwrap();
        for g in q.query_map([], |r| r.get::<_, i64>(0)).unwrap() {
            out += &format!("{}\n", g.unwrap());
        }
        std::fs::write(std::env::var("DDP_OUT").unwrap(), out).unwrap();
    }

    #[test]
    fn people_are_grouped_named_joined_and_come_back() {
        let lib = library(&[&[1, 2], &[1], &[1, 3], &[2], &[1, 2]]);
        assert!(lib.to_look(false).unwrap().is_empty(), "all looked at");
        let none = String::new();
        let start = vec![(none.clone(), 4), (none.clone(), 3), (none.clone(), 1)];
        assert_eq!(sizes(&lib), start);

        let who = lib.people().unwrap();
        let (ann, first) = lib.name_person(who[0].id, "Ann").unwrap();
        assert!(ann > 0);
        assert_eq!(sizes(&lib)[0], ("Ann".into(), 4));
        // a new photo goes to her by itself, and to nobody twice
        add(&lib, 9, &[1, 1]);
        assert!(lib.sort_faces().unwrap());
        assert_eq!(sizes(&lib)[0], ("Ann".into(), 5));
        assert_eq!(lib.people().unwrap().len(), 4);

        // the same name is the same person
        let (same, joined) = lib.name_person(who[2].id, "ann").unwrap();
        assert_eq!(same, ann);
        assert_eq!(lib.people().unwrap().len(), 3);
        lib.people_back(&joined).unwrap();
        assert_eq!(lib.people().unwrap().len(), 4);

        let hidden = lib.hide_person(who[1].id, true).unwrap();
        assert_eq!(sizes(&lib).len(), 3);
        lib.people_back(&hidden).unwrap();
        assert_eq!(sizes(&lib).len(), 4);

        lib.people_back(&first).unwrap();
        lib.sort_faces().unwrap();
        assert_eq!(sizes(&lib)[0], (none, 5));
    }

    #[test]
    fn a_pet_is_never_a_person() {
        let lib = library(&[&[1], &[1], &[1]]);
        let pet = |n: usize| {
            let mut like = vec![0.0; Kind::Dog.long()];
            (like[1], like[200 + n]) = (1.0, 0.4);
            // (a dog that's taken for a cat now and then is still the same one)
            let kind = if n == 2 { Kind::Cat } else { Kind::Dog };
            Face {
                kind,
                like: faces::one_long(like),
                ..face(1, n)
            }
        };
        for n in 0..3 {
            lib.db
                .execute(
                    "INSERT INTO items (account, path, size, modified) VALUES ('a', ?1, 1, 1)",
                    [format!("dog{n}.jpg")],
                )
                .unwrap();
            let t = lib.to_look(false).unwrap().remove(0);
            // (both in the same photo: a face and a dog)
            lib.put_faces(&t, &[face(1, 20 + n), pet(n)]).unwrap();
        }
        lib.sort_faces().unwrap();
        let who = lib.people().unwrap();
        assert_eq!(
            who.iter().map(|p| p.items.len()).collect::<Vec<_>>(),
            [6, 3]
        );
        assert_eq!(who[0].kind, Kind::Person);
        assert_ne!(who[1].kind, Kind::Person);

        // two called Max: he and the dog stay two, also when it's all found again
        let (he, _) = lib.name_person(who[0].id, "Max").unwrap();
        let (dog, _) = lib.name_person(who[1].id, "max").unwrap();
        assert_ne!(he, dog);
        lib.db.execute("UPDATE faces SET grp = NULL", []).unwrap();
        lib.sort_faces().unwrap();
        let now = lib.people().unwrap();
        assert_eq!(
            now.iter()
                .map(|p| (p.id, p.items.len()))
                .collect::<Vec<_>>(),
            [(he, 6), (dog, 3)]
        );
    }

    #[test]
    fn not_them_stays_that_way() {
        let lib = library(&[&[1], &[1], &[1], &[1]]);
        let (ann, _) = lib.name_person(lib.people().unwrap()[0].id, "Ann").unwrap();
        let one = *lib.people().unwrap()[0].items.iter().next().unwrap();
        let before = lib.not_them(ann, &[one]).unwrap();
        lib.db
            .execute("UPDATE faces SET grp = NULL WHERE item = ?1", [one])
            .unwrap();
        lib.sort_faces().unwrap();
        let ann_now = |lib: &Library| {
            let p = lib.people().unwrap();
            p.into_iter().find(|p| p.id == ann).unwrap().items.len()
        };
        assert_eq!(ann_now(&lib), 3);
        lib.people_back(&before).unwrap();
        assert_eq!(ann_now(&lib), 4);
    }

    #[test]
    fn names_live_longer_than_the_library_and_can_be_forgotten() {
        let lib = library(&[&[1], &[1], &[2]]);
        lib.name_person(lib.people().unwrap()[0].id, "Ann").unwrap();
        // (the library is made anew: the faces are found again)
        lib.db
            .execute_batch("DELETE FROM faces; DELETE FROM faced; DELETE FROM items;")
            .unwrap();
        add(&lib, 7, &[1]);
        lib.sort_faces().unwrap();
        assert_eq!(sizes(&lib), [("Ann".into(), 1)]);
        lib.forget_people().unwrap();
        assert!(lib.people().unwrap().is_empty());
        assert_eq!(lib.to_look(false).unwrap().len(), 1);
    }

    /// Somebody's face at a place of their own in the photo.
    fn at(x: f32, who: usize, sure: f32) -> Face {
        Face {
            x,
            sure,
            ..face(who, 0)
        }
    }

    /// The photo that `add` made of this number.
    fn first(lib: &Library, n: usize) -> ToLook {
        let path = format!("{n}.jpg");
        let q = "SELECT id, modified FROM items WHERE path = ?1";
        let (item, modified) =
            (lib.db.query_row(q, [&path], |r| Ok((r.get(0)?, r.get(1)?)))).unwrap();
        ToLook {
            item,
            account: "a".into(),
            path,
            modified,
            online: false,
        }
    }

    /// Who's in a photo: the name, and where.
    fn who(lib: &Library, item: i64) -> Vec<(String, f32)> {
        let all = lib.people().unwrap();
        let mut v: Vec<(String, f32)> = all
            .iter()
            .flat_map(|p| p.faces.iter().map(move |f| (p.name.clone(), f)))
            .filter(|(_, f)| f.1 == item)
            .map(|(n, f)| (n, f.2[0]))
            .collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v
    }

    #[test]
    fn looked_at_again_nobody_loses_their_name() {
        let lib = library(&[&[1], &[1], &[2], &[]]);
        let (ann, _) = lib.name_person(lib.people().unwrap()[0].id, "Ann").unwrap();
        // one that isn't much like her was given her name by hand
        let odd = lib
            .people()
            .unwrap()
            .iter()
            .find(|p| p.id != ann)
            .unwrap()
            .id;
        lib.name_person(odd, "ann").unwrap();
        assert_eq!(sizes(&lib), [("Ann".into(), 3)]);
        let was: Vec<_> = (0..3)
            .map(|n| lib.faces_in(first(&lib, n).item).unwrap())
            .collect();

        // an older version looked at them: they're looked at again
        lib.db.execute("UPDATE faced SET version = 2", []).unwrap();
        assert_eq!(lib.to_look(false).unwrap().len(), 4);
        // this time there's another one beside each; the frame is a little different, too
        for n in 0..3 {
            let who = if n == 2 { 2 } else { 1 };
            let found = [at(0.5, 20 + n, 0.6), at(0.21, who, 0.9)];
            lib.put_faces(&first(&lib, n), &found).unwrap();
        }
        lib.sort_faces().unwrap();
        for (n, was) in was.iter().enumerate() {
            let t = first(&lib, n);
            assert_eq!(
                who(&lib, t.item),
                [("Ann".into(), 0.21), (String::new(), 0.5)]
            );
            assert!(
                lib.faces_in(t.item)
                    .unwrap()
                    .iter()
                    .any(|f| f.0 == was[0].0)
            );
        }
        assert_eq!(lib.to_look(false).unwrap().len(), 1);
        // she isn't found this time: her name there stays. One without a name just goes
        lib.put_faces(&first(&lib, 2), &[]).unwrap();
        assert_eq!(who(&lib, first(&lib, 2).item), [("Ann".into(), 0.21)]);
        // the photo itself is another one now: it's all found anew
        lib.db
            .execute("UPDATE items SET modified = 99", [])
            .unwrap();
        let t = ToLook {
            modified: 99,
            ..first(&lib, 2)
        };
        lib.put_faces(&t, &[]).unwrap();
        assert!(who(&lib, t.item).is_empty());
    }

    #[test]
    fn half_hidden_it_has_to_be_more_like_them() {
        // (as much like her as 0.42, less what's usual: enough for one it's sure of)
        let lib = library(&[&[1], &[1]]);
        let one = |sure: f32, like: f32| {
            let mut f = face(1, 0);
            let (mut other, mid) = (vec![0.0; LONG], face(1, 0).like);
            other[7] = 1.0;
            let much = (0..1000).map(|i| i as f32 / 1000.0).find(|m| {
                let v: Vec<f32> = mid
                    .iter()
                    .zip(&other)
                    .map(|(a, b)| a * m + b * (1.0 - m))
                    .collect();
                f.like = faces::one_long(v);
                alike(&f.like, &mid) - faces::usual(&f.like) - faces::usual(&mid) > like
            });
            assert!(much.is_some());
            f.sure = sure;
            f
        };
        let groups = |f: Face| {
            lib.put_faces(&first(&lib, 1), &[]).unwrap();
            lib.put_faces(&first(&lib, 1), &[f]).unwrap();
            lib.sort_faces().unwrap();
            lib.people().unwrap().len()
        };
        assert_eq!(groups(one(0.9, 0.41)), 1);
        assert_eq!(groups(one(0.6, 0.41)), 2);
        assert_eq!(groups(one(0.6, 0.5)), 1);
    }

    #[test]
    fn one_that_was_pointed_out_stays_and_can_be_taken_back() {
        let lib = library(&[&[1], &[1], &[2], &[2]]);
        let id = |n: usize| {
            let item = first(&lib, n).item;
            lib.people()
                .unwrap()
                .into_iter()
                .find(|p| p.items.contains(&item))
                .unwrap()
                .id
        };
        lib.name_person(id(0), "Ann").unwrap();
        lib.name_person(id(2), "Bea").unwrap();
        let t = first(&lib, 0);
        // Ann's frame had Bea in it as well
        let joined = lib.faces_in(t.item).unwrap()[0];
        let now = Face {
            w: 0.12,
            ..at(0.2, 1, 0.9)
        };
        let before = lib
            .add_face(t.item, &at(0.3, 2, 0.4), Some((joined.0, joined.1, now)))
            .unwrap()
            .unwrap();
        lib.sort_faces().unwrap();
        let both = [("Ann".into(), 0.2), ("Bea".into(), 0.3)];
        assert_eq!(who(&lib, t.item), both);
        assert_eq!(lib.faces_in(t.item).unwrap()[0].1[2], 0.12);

        // looked at again, with the old mistake: it's still right. Also in a library made anew
        let wide = |lib: &Library| {
            lib.faces_in(t.item)
                .unwrap()
                .iter()
                .map(|f| f.1[2])
                .sum::<f32>()
        };
        lib.put_faces(&t, &[face(1, 0)]).unwrap();
        assert_eq!((who(&lib, t.item), wide(&lib)), (both.to_vec(), 0.12 + 0.2));
        lib.db
            .execute("DELETE FROM faces WHERE item = ?1", [t.item])
            .unwrap();
        lib.put_faces(&t, &[face(1, 0)]).unwrap();
        lib.sort_faces().unwrap();
        assert_eq!((who(&lib, t.item), wide(&lib)), (both.to_vec(), 0.12 + 0.2));
        assert_eq!(lib.faces_in(t.item).unwrap().len(), 2, "nobody twice");
        // it's found the way it is by now: nobody is there twice either
        let found = [
            Face {
                w: 0.11,
                ..at(0.2, 1, 0.9)
            },
            at(0.31, 2, 0.8),
        ];
        lib.put_faces(&t, &found).unwrap();
        assert_eq!(wide(&lib), 0.11 + 0.2);
        lib.put_faces(&t, &[face(1, 0)]).unwrap();

        // taken back: as it was, and it stays so
        let back = |lib: &Library| (who(lib, t.item), lib.faces_in(t.item).unwrap()[0].1);
        lib.people_back(&before).unwrap();
        lib.put_faces(&t, &[face(1, 0)]).unwrap();
        lib.sort_faces().unwrap();
        assert_eq!(
            back(&lib),
            (vec![("Ann".into(), 0.2)], [0.2, 0.2, 0.2, 0.2])
        );
        assert_eq!(sizes(&lib), [("Ann".into(), 2), ("Bea".into(), 2)]);

        // forgotten with the rest
        lib.add_face(t.item, &at(0.5, 2, 0.4), None)
            .unwrap()
            .unwrap();
        lib.forget_people().unwrap();
        lib.put_faces(&t, &[]).unwrap();
        assert!(lib.faces_in(t.item).unwrap().is_empty());
    }

    #[test]
    fn a_name_never_goes_to_whoever_is_beside_them() {
        let lib = library(&[&[1], &[1]]);
        lib.name_person(lib.people().unwrap()[0].id, "Tom").unwrap();
        let t = first(&lib, 0);
        // he's missed this time, and there's a bigger one behind him and a smaller one before him
        let found = [
            Face {
                w: 0.7,
                h: 0.6,
                ..at(0.1, 7, 0.9)
            },
            Face {
                w: 0.1,
                h: 0.1,
                ..at(0.25, 8, 0.9)
            },
        ];
        lib.put_faces(&t, &found).unwrap();
        lib.sort_faces().unwrap();
        let none = String::new;
        assert_eq!(
            who(&lib, t.item),
            [(none(), 0.1), ("Tom".into(), 0.2), (none(), 0.25)]
        );
    }

    #[test]
    fn taken_back_what_it_brought_together_is_apart_again() {
        // two groups of one person that aren't alike enough to be one
        let mix = |a: f32, b: f32| {
            let mut f = face(1, 0);
            f.like = vec![0.0; LONG];
            (f.like[1], f.like[2], f.like[3]) = (1.0, a, b);
            f.like = faces::one_long(f.like);
            f
        };
        let lib = library(&[&[], &[], &[]]);
        lib.put_faces(&first(&lib, 0), &[mix(1.3, 0.0)]).unwrap();
        lib.put_faces(&first(&lib, 1), &[mix(0.0, 1.3)]).unwrap();
        lib.sort_faces().unwrap();
        let groups = |lib: &Library| {
            let mut all: Vec<_> = lib
                .people()
                .unwrap()
                .into_iter()
                .map(|p| (p.id, p.items))
                .collect();
            all.sort_by_key(|g| g.0);
            all
        };
        let was = groups(&lib);
        assert_eq!(was.len(), 2);
        // one that's like both is pointed out: they're one now
        let t = first(&lib, 2);
        let new = Face {
            sure: 0.4,
            ..mix(0.4, 0.4)
        };
        let mut before = lib.add_face(t.item, &new, None).unwrap().unwrap();
        lib.sort_after(&mut before).unwrap();
        assert_eq!(groups(&lib).len(), 1);
        lib.people_back(&before).unwrap();
        lib.sort_faces().unwrap();
        assert_eq!(groups(&lib), was);
    }

    #[test]
    fn pointed_out_twice_is_once() {
        let lib = library(&[&[1]]);
        let t = first(&lib, 0);
        for x in [0.6, 0.61] {
            lib.add_face(t.item, &at(x, 2, 0.4), None).unwrap().unwrap();
        }
        assert_eq!(lib.faces_in(t.item).unwrap().len(), 2);
        // its frame was another one by the time it was worked out: that stays as it is
        let old = lib.faces_in(t.item).unwrap()[0];
        let now = Face {
            w: 0.1,
            ..at(0.2, 1, 0.9)
        };
        let had = [0.1, 0.2, 0.5, 0.2];
        lib.add_face(t.item, &at(0.4, 3, 0.4), Some((old.0, had, now)))
            .unwrap()
            .unwrap();
        assert_eq!(lib.faces_in(t.item).unwrap()[0], old);
    }

    #[test]
    fn what_was_pointed_out_is_of_the_photo_as_it_was() {
        let lib = library(&[&[1]]);
        let t = first(&lib, 0);
        lib.add_face(t.item, &at(0.6, 2, 0.4), None)
            .unwrap()
            .unwrap();
        // (cropped since: who knows where anybody is)
        lib.db
            .execute("UPDATE items SET modified = 98", [])
            .unwrap();
        let t = ToLook { modified: 98, ..t };
        lib.put_faces(&t, &[face(1, 0)]).unwrap();
        assert_eq!(lib.faces_in(t.item).unwrap().len(), 1);
    }

    #[test]
    fn what_was_pointed_out_stays_when_only_the_notes_change() {
        let lib = library(&[&[1]]);
        let t = first(&lib, 0);
        lib.add_face(t.item, &at(0.6, 2, 0.4), None)
            .unwrap()
            .unwrap();
        // (stars went into the file, and later its faces are looked for anew)
        let now = t.modified + 1;
        lib.db
            .execute("UPDATE items SET modified = ?1", [now])
            .unwrap();
        lib.same_picture(t.item, t.modified).unwrap();
        let t = ToLook { modified: now, ..t };
        lib.put_faces(&t, &[face(1, 0)]).unwrap();
        assert_eq!(lib.faces_in(t.item).unwrap().len(), 2);
    }

    #[test]
    fn forgetting_leaves_nothing_in_the_files() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("library.db");
        let lib = Library::open(&file).unwrap();
        (0..40).for_each(|n| add(&lib, n, &[1]));
        lib.sort_faces().unwrap();
        lib.name_person(lib.people().unwrap()[0].id, "Zanzibarnia")
            .unwrap();
        let like = bytes(&face(1, 3).like);
        let left = |what: &[u8]| {
            std::fs::read_dir(d.path())
                .unwrap()
                .map(|e| std::fs::read(e.unwrap().path()).unwrap())
                .filter(|b| b.windows(what.len()).any(|w| w == what))
                .count()
        };
        assert!(left(b"Zanzibarnia") > 0 && left(&like) > 0);
        lib.forget_people().unwrap();
        assert_eq!((left(b"Zanzibarnia"), left(&like)), (0, 0));
    }
}
