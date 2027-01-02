// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! What you chose, the same on all your computers: favourites, stars, tags, categories, albums, places,
//! names.
//! Each choice is a fact with a time: of two that differ the later one counts, and taking something
//! away is one too. Every computer writes all the facts it knows in one file of its own, and only
//! that one, so a lost computer's are still there for the next. What changed here is found by
//! comparing with how it was the last time, so nothing that changes a choice has to know of this.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Library;

pub const ENDING: &str = "ddpchoices";
const FORMAT: &str = "DriveDeck Photos choices 1";
/// No file of choices is near this big.
const BIG: u64 = 200_000_000;

type Any = Box<dyn std::error::Error + Send + Sync>;
/// Whose (an account, "" for what belongs to none), and which: `["heart","Trips/1.jpg"]`.
type Key = (String, String);
type Chosen = BTreeMap<Key, String>;

pub struct Own {
    pub account: String,
    /// The folder with the files in the account's folder on this computer.
    pub folder: PathBuf,
    /// Holds also what belongs to no account: names, albums, settings.
    pub main: bool,
    /// What's left out here: nothing is said of the photos in there.
    pub out: Vec<String>,
}

pub struct Choices<'a> {
    pub own: &'a [Own],
    pub me: &'a str,
    /// People is on: names go along.
    pub people: bool,
    /// The settings that fit any computer, those that aren't as they come.
    pub settings: BTreeMap<String, Value>,
    /// Now, in milliseconds.
    pub now: i64,
}

/// What came from another computer.
#[derive(Debug, Default, PartialEq)]
pub struct Came {
    /// In the library: it's to be read again.
    pub choices: bool,
    /// Who is who.
    pub people: bool,
    /// Settings to change. None: as they come.
    pub settings: Vec<(String, Option<Value>)>,
    /// Folders to leave out, or to show again.
    pub out: Vec<(String, String, bool)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Fact {
    /// None: taken away.
    value: Option<String>,
    at: i64,
    by: String,
    /// How it was here when this was last compared.
    local: Option<String>,
}

/// No clock is this far off.
const NEVER: i64 = 1 << 53;

/// Known only here: People was turned off, so names aren't to stay in OneDrive either.
const FORGOT: &str = "[\"forgot\",\"people\"]";

fn is_name(k: &Key) -> bool {
    k.1.starts_with("[\"person\"") || k.1.starts_with("[\"look\"")
}

fn key(parts: &[&str]) -> String {
    json!(parts).to_string()
}

fn parts(key: &str) -> Vec<String> {
    serde_json::from_str(key).unwrap_or_default()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(t: &str) -> Option<Vec<u8>> {
    if !t.is_ascii() || !t.len().is_multiple_of(2) {
        return None;
    }
    (0..t.len() / 2)
        .map(|i| u8::from_str_radix(&t[i * 2..i * 2 + 2], 16).ok())
        .collect()
}

/// A private photo is told by this only: who doesn't have the photo can't tell which it is.
pub(super) fn veiled(path: &str) -> String {
    hex(&Sha256::digest(format!("DriveDeck Photos private\0{path}")))
}

/// Is a photo in that place the private one? (One that was moved away is told with its size and time.)
pub(super) fn is_it(value: &str, size: i64, modified: i64) -> bool {
    match serde_json::from_str::<(i64, i64)>(value) {
        Ok((s, m)) => s == size && (m - modified).abs() <= 2,
        Err(_) => true,
    }
}

/// The photo a choice is about.
fn path_of(k: &str) -> Option<String> {
    let p = parts(k);
    match p.first()?.as_str() {
        "heart" | "star" | "tag" | "place" | "stack" => p.get(1).cloned(),
        "in" => p.get(2).cloned(),
        _ => None,
    }
}

fn veil_of(k: &Key) -> Option<String> {
    k.1.starts_with("[\"private\"")
        .then(|| parts(&k.1).pop())
        .flatten()
}

/// The photos that are here, by what a private one is told by. Worked out once a round, if at all.
#[derive(Default)]
struct Veils(HashMap<String, HashMap<String, Here>>);

/// Its path, size and time.
type Here = (String, i64, i64);

impl Veils {
    fn of(&mut self, lib: &Library, account: &str) -> rusqlite::Result<&HashMap<String, Here>> {
        if !self.0.contains_key(account) {
            let all = lib
                .db
                .prepare("SELECT path, size, modified FROM main.items WHERE account = ?1")?
                .query_map([account], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .map(|h: rusqlite::Result<Here>| h.map(|h| (veiled(&h.0), h)))
                .collect::<rusqlite::Result<_>>()?;
            self.0.insert(account.into(), all);
        }
        Ok(&self.0[account])
    }
}

/// Albums filled by someone who isn't known here: who that is, is said as it was before, so a new
/// name for it counts and nobody is lost.
fn say_mute(now: &mut Chosen, mute: &HashMap<Key, Value>, facts: &BTreeMap<Key, Fact>) {
    for (k, v) in mute {
        let was = facts.get(k).and_then(|f| f.value.as_ref());
        if let Some(was) = was.and_then(|w| serde_json::from_str::<Value>(w).ok()) {
            let mut v = v.clone();
            v["rule"] = was["rule"].clone();
            now.insert(k.clone(), v.to_string());
        }
    }
}

/// When the first round counts as: before any change that's made after it, and the computer that
/// began sharing first before the others.
fn first_time(now: i64) -> i64 {
    ((4_000_000_000_000 - now) / 1000).max(1)
}

/// An account as every computer calls it: its settings folder without whose home it's in.
fn anywhere(account: &str) -> String {
    let home = drivedeck_core::core::home().to_string_lossy().into_owned();
    match account.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && rest.starts_with(std::path::MAIN_SEPARATOR) => {
            format!("~{rest}")
        }
        _ => account.into(),
    }
}

fn at_home(account: &str) -> String {
    match account.strip_prefix('~') {
        Some(rest) => format!("{}{rest}", drivedeck_core::core::home().display()),
        None => account.into(),
    }
}

impl Choices<'_> {
    /// Nothing is said about these, nor taken in: private photos, folders that are left out, and
    /// names while People is off. That's not the same as taking them away.
    fn closed(&self, private: &HashSet<(String, String)>, (account, k): &Key) -> bool {
        // (an account that's off, or whose drive isn't there)
        if !account.is_empty() && !self.own.iter().any(|o| o.account == *account) {
            return true;
        }
        let p = parts(k);
        let what = p.first().map(String::as_str).unwrap_or_default();
        match what {
            "person" | "look" => !self.people,
            "heart" | "star" | "tag" | "place" | "stack" | "in" => {
                let path = p.get(if what == "in" { 2 } else { 1 });
                let path = path.cloned().unwrap_or_default();
                let own = self.own.iter().find(|o| o.account == *account);
                own.is_none_or(|o| crate::storage::sources::is_out(&o.out, &path))
                    || private.contains(&(account.clone(), path))
            }
            _ => false,
        }
    }

    /// The accounts whose file says this.
    fn holds(&self, o: &Own, account: &str) -> bool {
        o.account == account || (account.is_empty() && o.main)
    }
}

/// What another computer says: which, what, when, and who said so.
type Said = (String, Option<String>, i64, String);

fn read(file: &Path) -> Result<Vec<Said>, Any> {
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(file)?)
        .take(BIG)
        .read_to_string(&mut text)?;
    let mut lines = text.lines();
    // (another version, or something else: left alone)
    if lines.next() != Some(FORMAT) {
        return Err("not one that can be read".into());
    }
    let all: Vec<Said> = lines.map(serde_json::from_str).collect::<Result<_, _>>()?;
    // (its last line says how many there are: half a file is none)
    match all.split_last() {
        Some((end, all)) if end.0 == "end" && end.2 == all.len() as i64 => Ok(all.to_vec()),
        _ => Err("it isn't whole".into()),
    }
}

fn write(file: &Path, said: &[Said]) -> Result<(), Any> {
    let mut text = format!("{FORMAT}\n");
    let end: Said = ("end".into(), None, said.len() as i64, String::new());
    for s in said.iter().chain([&end]) {
        text.push_str(&serde_json::to_string(s)?);
        text.push('\n');
    }
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(text.as_bytes())?;
    let new = gz.finish()?;
    if std::fs::read(file).is_ok_and(|old| old == new) {
        return Ok(());
    }
    let folder = file.parent().unwrap_or(Path::new(""));
    std::fs::create_dir_all(folder)?;
    // (whole or not at all, and under a name OneDrive's client leaves alone until then)
    let near = folder.join(format!(
        "~{}.tmp",
        file.file_name().unwrap_or_default().to_string_lossy()
    ));
    let done = std::fs::File::create(&near)
        .and_then(|mut f| f.write_all(&new).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&near, file));
    if done.is_err() {
        let _ = std::fs::remove_file(&near);
    }
    Ok(done?)
}

/// One of this computer's own that couldn't be read once: "me-old", "me-old1"…
fn is_old(f: &Path, me: &str) -> bool {
    let name = f.file_stem().unwrap_or_default().to_string_lossy();
    let rest = name.strip_prefix(me).and_then(|r| r.strip_prefix("-old"));
    rest.is_some_and(|r| r.bytes().all(|b| b.is_ascii_digit()))
}

impl Library {
    /// What came is told also when this computer's own file couldn't be written.
    pub fn share_choices(&self, c: &Choices, came: &mut Came) -> Result<(), Any> {
        let mine = format!("{}.{ENDING}", c.me);
        let mut theirs: Vec<(&Own, Said)> = Vec::new();
        // (its own too: this computer may have lost what it said there)
        let mut own: Vec<(&Own, Said)> = Vec::new();
        let mut done_with = Vec::new();
        for o in c.own {
            let mut files: Vec<PathBuf> = std::fs::read_dir(&o.folder)
                .into_iter()
                .flatten()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|e| e == ENDING))
                .collect();
            files.sort();
            for f in files {
                let said = read(&f);
                let is_old = is_old(&f, c.me);
                if f.ends_with(&mine) || is_old {
                    match said {
                        Ok(said) => {
                            own.extend(said.into_iter().map(|s| (o, s)));
                            if is_old {
                                done_with.push(f);
                            }
                        }
                        // (it can't be read just now: never written over)
                        Err(_) if f.ends_with(&mine) => {
                            let free = (0..).map(|n| match n {
                                0 => o.folder.join(format!("{}-old.{ENDING}", c.me)),
                                n => o.folder.join(format!("{}-old{n}.{ENDING}", c.me)),
                            });
                            let free = free.into_iter().find(|p| !p.exists());
                            std::fs::rename(&f, free.unwrap_or_default())?;
                        }
                        Err(_) => {}
                    }
                    continue;
                }
                // (one that isn't whole yet is read another time)
                theirs.extend(said.unwrap_or_default().into_iter().map(|s| (o, s)));
            }
        }
        theirs.extend(own.iter().cloned());
        // (names and albums first: what's in them needs them)
        theirs.sort_by_key(|(_, s)| {
            !(s.0.starts_with("[\"person\"") || s.0.starts_with("[\"album\""))
        });
        let mut new = Came::default();
        let facts = self.batch(|_| self.agree(c, theirs, &mut new))?;
        *came = new;
        let private = self.private_paths()?;
        let mut done = Ok(());
        for o in c.own {
            let said: Vec<Said> = facts
                .iter()
                .filter(|(k, _)| k.1 != FORGOT && c.holds(o, &k.0) && !c.closed(&private, k))
                .map(|((_, k), f)| (k.clone(), f.value.clone(), f.at, f.by.clone()))
                .collect();
            // (what it said and doesn't know here: photos that aren't scanned yet, names while
            // People isn't on yet. It stays, or it would be lost)
            let mut said: BTreeMap<String, Said> =
                said.into_iter().map(|s| (s.0.clone(), s)).collect();
            let forgot = facts.contains_key(&(String::new(), FORGOT.into()));
            for (_, s) in own.iter().filter(|(of, _)| of.account == o.account) {
                let k = |a: &str| (a.to_string(), s.0.clone());
                let hidden =
                    path_of(&s.0).is_some_and(|p| private.contains(&(o.account.clone(), p)));
                if !facts.contains_key(&k(""))
                    && !facts.contains_key(&k(&o.account))
                    && !hidden
                    && !(forgot && is_name(&k("")))
                {
                    said.entry(s.0.clone()).or_insert_with(|| s.clone());
                }
            }
            let said: Vec<Said> = said.into_values().collect();
            // (one that's full doesn't keep the others from it)
            done = done.and(write(&o.folder.join(&mine), &said));
        }
        if done.is_ok() {
            for f in done_with {
                std::fs::remove_file(f)?;
            }
        }
        done
    }

    /// This computer's file goes. What it says stays known here.
    pub fn unshare_choices(&self, own: &[Own], me: &str) -> std::io::Result<()> {
        for o in own {
            let all = std::fs::read_dir(&o.folder).into_iter().flatten().flatten();
            let mine = all
                .map(|e| e.path())
                .filter(|f| f.ends_with(format!("{me}.{ENDING}")) || is_old(f, me));
            for f in mine {
                match std::fs::remove_file(f) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
                    _ => {}
                }
            }
            // (only when nothing else is in it)
            let _ = std::fs::remove_dir(&o.folder);
        }
        Ok(())
    }

    fn agree(
        &self,
        c: &Choices,
        theirs: Vec<(&Own, Said)>,
        came: &mut Came,
    ) -> rusqlite::Result<BTreeMap<Key, Fact>> {
        let private = self.private_paths()?;
        for table in ["people", "albums"] {
            self.db.execute(
                &format!(
                    "UPDATE yours.{table} SET uid = lower(hex(randomblob(8))) WHERE uid IS NULL"
                ),
                [],
            )?;
        }
        let mut facts = self.facts()?;
        let old = facts.clone();
        // (forgotten, not taken away: they come back from the others once People is on again)
        facts.retain(|k, _| if c.people { k.1 != FORGOT } else { !is_name(k) });
        let (mut now, mute) = self.chosen_now(c, &private)?;
        let mut veils = Veils::default();
        say_mute(&mut now, &mute, &facts);
        // (the first time with an account nothing is known of when: any change after counts more)
        let since = key(&["since", c.me]);
        let accounts = c.own.iter().map(|o| o.account.clone());
        let mut first = HashSet::new();
        for a in accounts.chain([String::new()]) {
            let k = (a, since.clone());
            if !facts.contains_key(&k) {
                first.insert(k.0.clone());
            }
            now.insert(k, "1".into());
        }
        // (a change made here is later than what it changes, whatever the other's clock said)
        let at = |k: &Key, had: i64| {
            let at = if first.contains(&k.0) {
                first_time(c.now)
            } else {
                c.now
            };
            at.max(had + 1)
        };
        for (k, v) in &now {
            let new = Fact {
                value: Some(v.clone()),
                at: at(k, facts.get(k).map_or(0, |f| f.at)),
                by: c.me.into(),
                local: Some(v.clone()),
            };
            match facts.get_mut(k) {
                Some(f) if f.local.as_ref() == Some(v) => {}
                Some(f) if f.value.as_ref() == Some(v) => f.local = Some(v.clone()),
                Some(f) => *f = new,
                None => {
                    facts.insert(k.clone(), new);
                }
            }
        }
        for (k, f) in &mut facts {
            if f.local.is_some()
                && !now.contains_key(k)
                && !mute.contains_key(k)
                && !c.closed(&private, k)
            {
                f.local = None;
                if f.value.is_some() {
                    (f.value, f.at, f.by) = (None, at(k, f.at), c.me.into());
                }
            }
        }
        let mut taken = Vec::new();
        // (round again while more fits: an album can be in one that comes after it)
        let mut todo = theirs;
        loop {
            let before = todo.len();
            let mut later = Vec::new();
            for (o, (k, value, at, by)) in todo {
                let p = parts(&k);
                let what = p.first().map(String::as_str).unwrap_or_default();
                let of_none =
                    ["person", "look", "album", "nocopy", "set", "password"].contains(&what);
                let k: Key = (if of_none { "" } else { &o.account }.into(), k);
                if p.len() < 2 || !(1..NEVER).contains(&at) || c.closed(&private, &k) {
                    continue;
                }
                let had = facts.get(&k);
                if had.is_some_and(|f| (f.at, &f.by) >= (at, &by)) {
                    continue;
                }
                let same = had.map_or(value.is_none(), |f| f.value == value);
                if !same {
                    if !self.apply(&k, &p, value.as_deref(), came)? {
                        // (what it needs isn't here yet)
                        later.push((o, (k.1, value, at, by)));
                        continue;
                    }
                    taken.push(k.clone());
                }
                let local = had.and_then(|f| f.local.clone());
                facts.insert(
                    k,
                    Fact {
                        value,
                        at,
                        by,
                        local,
                    },
                );
            }
            if later.is_empty() || later.len() == before {
                break;
            }
            todo = later;
        }
        // (an album that's filled by someone who was forgotten here, and is known again)
        for k in mute.keys().filter(|_| c.people) {
            let Some(v) = facts.get(k).and_then(|f| f.value.clone()) else {
                continue;
            };
            let who: Value = serde_json::from_str(&v).unwrap_or_default();
            let who = who["rule"]["person"].as_str().unwrap_or_default();
            if self.of_uid("people", who)?.is_some()
                && self.apply(k, &parts(&k.1), Some(&v), came)?
            {
                taken.push(k.clone());
            }
        }
        came.choices |= self.hide_and_show(&facts, &mut taken, &mut veils)?;
        if !taken.is_empty() {
            self.open_circles()?;
            // (as it is here now, however it came out)
            let private = self.private_paths()?;
            let (mut now, mute) = self.chosen_now(c, &private)?;
            say_mute(&mut now, &mute, &facts);
            for k in taken {
                if let Some(f) = facts.get_mut(&k) {
                    f.local = now.get(&k).cloned();
                }
            }
            for o in c.own {
                self.places_again(&o.account)?;
            }
        }
        // (settings aren't kept in here: those that didn't get changed are told again)
        came.settings.clear();
        came.out.clear();
        for ((account, k), f) in facts
            .iter()
            .filter(|(k, f)| f.value != f.local && !c.closed(&private, k))
        {
            match &parts(k)[..] {
                [w, name] if w == "set" => {
                    let v = f.value.as_ref().and_then(|v| serde_json::from_str(v).ok());
                    came.settings.push((name.clone(), v));
                }
                [w, folder] if w == "out" => {
                    came.out
                        .push((account.clone(), folder.clone(), f.value.is_some()));
                }
                _ => {}
            }
        }
        for k in old.keys().filter(|k| !facts.contains_key(*k)) {
            self.db.execute(
                "DELETE FROM yours.facts WHERE account = ?1 AND key = ?2",
                params![k.0, k.1],
            )?;
        }
        for (k, f) in facts.iter().filter(|(k, f)| old.get(*k) != Some(*f)) {
            self.db.prepare_cached(
                "INSERT OR REPLACE INTO yours.facts (account, key, value, at, who, local) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?.execute(params![k.0, k.1, f.value, f.at, f.by, f.local])?;
        }
        Ok(facts)
    }

    fn facts(&self) -> rusqlite::Result<BTreeMap<Key, Fact>> {
        self.db
            .prepare("SELECT account, key, value, at, who, local FROM yours.facts")?
            .query_map([], |r| {
                let f = Fact {
                    value: r.get(2)?,
                    at: r.get(3)?,
                    by: r.get(4)?,
                    local: r.get(5)?,
                };
                Ok(((r.get(0)?, r.get(1)?), f))
            })?
            .collect()
    }

    fn uids(&self, table: &str) -> rusqlite::Result<HashMap<i64, String>> {
        self.db
            .prepare(&format!("SELECT id, uid FROM yours.{table}"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect()
    }

    fn of_uid(&self, table: &str, uid: &str) -> rusqlite::Result<Option<i64>> {
        self.db
            .query_row(
                &format!("SELECT id FROM yours.{table} WHERE uid = ?1"),
                [uid],
                |r| r.get(0),
            )
            .optional()
    }

    /// Everything that's chosen here just now; and what nothing can be said of: albums filled by
    /// someone who isn't known here (any more).
    fn chosen_now(
        &self,
        c: &Choices,
        private: &HashSet<(String, String)>,
    ) -> rusqlite::Result<(Chosen, HashMap<Key, Value>)> {
        let (mut all, mut mute) = (Chosen::new(), HashMap::new());
        let (people, albums) = (self.uids("people")?, self.uids("albums")?);
        type Say<'a> = &'a dyn Fn(&rusqlite::Row, &str) -> rusqlite::Result<(String, String)>;
        let mut of_files = |sql: &str, say: Say| -> rusqlite::Result<()> {
            let mut q = self.db.prepare(&format!(
                "SELECT f.account, f.path, t.* FROM yours.{sql} t JOIN yours.files f ON f.id = t.file"
            ))?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let path: String = r.get(1)?;
                if super::yours::is_aside(&path) {
                    continue;
                }
                let (k, v) = say(r, &path)?;
                all.insert((r.get(0)?, k), v);
            }
            Ok(())
        };
        of_files("hearts", &|_, p| Ok((key(&["heart", p]), "1".into())))?;
        of_files("stars", &|r, p| {
            Ok((key(&["star", p]), r.get::<_, i64>("stars")?.to_string()))
        })?;
        of_files("kinds", &|r, p| {
            Ok((key(&["kind", p]), r.get::<_, i64>("kind")?.to_string()))
        })?;
        of_files("tags", &|r, p| {
            let tag: String = r.get("tag")?;
            let has: i64 = r.get("has")?;
            Ok((key(&["tag", p, &tag]), has.to_string()))
        })?;
        of_files("stacked", &|r, p| {
            Ok((key(&["stack", p]), r.get::<_, i64>("top")?.to_string()))
        })?;
        of_files("taken_at", &|r, p| {
            let n = |c: &str| r.get::<_, Option<f64>>(c);
            let v = json!([
                n("lat")?,
                n("lon")?,
                n("own_lat")?,
                n("own_lon")?,
                r.get::<_, i64>("in_file")?
            ]);
            Ok((key(&["place", p]), v.to_string()))
        })?;
        of_files("members", &|r, p| {
            let album = albums.get(&r.get("album")?).cloned().unwrap_or_default();
            Ok((key(&["in", &album, p]), "1".into()))
        })?;
        for (account, path) in private {
            all.insert(
                (account.clone(), key(&["private", &veiled(path)])),
                "1".into(),
            );
        }
        let mut mine = |k: &[&str], v: String| {
            all.insert((String::new(), key(k)), v);
        };
        let mut q = self
            .db
            .prepare("SELECT uid, name, gone, rule, inside, place FROM yours.albums")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let mut unknown = false;
            let rule: Option<Value> = r
                .get::<_, Option<String>>(3)?
                .and_then(|t| serde_json::from_str(&t).ok())
                .map(|mut v: Value| {
                    if let Some(p) = v["person"].as_i64() {
                        let who = people.get(&p).filter(|_| c.people);
                        unknown = who.is_none();
                        v["person"] = json!(who);
                    }
                    if let Some(a) = v["only"].as_str().map(anywhere) {
                        v["only"] = json!(a);
                    }
                    if let Some(a) = v["folder"][0].as_str().map(anywhere) {
                        v["folder"][0] = json!(a);
                    }
                    v
                });
            let v = json!({
                "name": r.get::<_, String>(1)?,
                "gone": r.get::<_, i64>(2)?,
                "rule": rule,
                "inside": albums.get(&r.get(4)?),
                "place": r.get::<_, Option<i64>>(5)?,
            });
            let uid: String = r.get(0)?;
            if unknown {
                mute.insert((String::new(), key(&["album", &uid])), v);
            } else {
                mine(&["album", &uid], v.to_string());
            }
        }
        if let Some(k) = self.password()? {
            let v = json!([hex(&k.salt), k.rounds, hex(&k.sum)]);
            mine(&["password", "1"], v.to_string());
        }
        let mut q = self.db.prepare("SELECT key FROM yours.no_copies")?;
        for k in q.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
            mine(&["nocopy", &hex(&k?)], "1".into());
        }
        if c.people {
            let mut q = self
                .db
                .prepare("SELECT id, uid, name, hidden FROM yours.people")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let v = json!({
                    "name": r.get::<_, String>(2)?,
                    "hidden": r.get::<_, i64>(3)?,
                    "pet": self.is_pet(r.get(0)?)?,
                });
                mine(&["person", &r.get::<_, String>(1)?], v.to_string());
            }
            let mut q = self
                .db
                .prepare("SELECT person, like, them FROM yours.looks")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let Some(uid) = people.get(&r.get(0)?) else {
                    continue;
                };
                let (like, them): (Vec<u8>, i64) = (r.get(1)?, r.get(2)?);
                let sum = look_sum(&like, them);
                mine(&["look", uid, &sum], json!([them, hex(&like)]).to_string());
            }
        }
        for (name, v) in &c.settings {
            mine(&["set", name], v.to_string());
        }
        for o in c.own {
            for folder in &o.out {
                all.insert((o.account.clone(), key(&["out", folder])), "1".into());
            }
        }
        all.retain(|k, _| !c.closed(private, k));
        Ok((all, mute))
    }

    /// Two computers that each put one album in the other's: on all of them the same one of the
    /// circle comes out of it. (In a circle none could be opened.)
    fn open_circles(&self) -> rusqlite::Result<()> {
        let mut all: BTreeMap<i64, (i64, String)> = self
            .db
            .prepare("SELECT id, inside, uid FROM yours.albums")?
            .query_map([], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
            .collect::<rusqlite::Result<_>>()?;
        for start in all.keys().copied().collect::<Vec<_>>() {
            let (mut way, mut at) = (vec![start], start);
            while let Some((inside, _)) = all.get(&at) {
                at = *inside;
                if let Some(from) = way.iter().position(|w| *w == at) {
                    let least = way[from..].iter().min_by_key(|w| &all[w].1);
                    let least = *least.unwrap_or(&at);
                    self.db
                        .execute("UPDATE yours.albums SET inside = 0 WHERE id = ?1", [least])?;
                    if let Some(a) = all.get_mut(&least) {
                        a.0 = 0;
                    }
                    break;
                }
                way.push(at);
            }
        }
        Ok(())
    }

    /// The number of a photo's file in yours.
    fn file_of(&self, account: &str, path: &str) -> rusqlite::Result<i64> {
        self.db.execute(
            "INSERT OR IGNORE INTO yours.files (account, path, size, modified)
             SELECT ?1, ?2, COALESCE((SELECT size FROM main.items WHERE account = ?1 AND path = ?2), 0),
                 COALESCE((SELECT modified FROM main.items WHERE account = ?1 AND path = ?2), 0)",
            [account, path],
        )?;
        self.db.query_row(
            "SELECT id FROM yours.files WHERE account = ?1 AND path = ?2",
            [account, path],
            |r| r.get(0),
        )
    }

    /// Makes one of them so here. False: not possible yet, or it makes no sense.
    fn apply(
        &self,
        (account, _): &Key,
        p: &[String],
        value: Option<&str>,
        came: &mut Came,
    ) -> rusqlite::Result<bool> {
        let v: Value = value
            .and_then(|v| serde_json::from_str(v).ok())
            .unwrap_or_default();
        if value.is_some() && v.is_null() {
            return Ok(false);
        }
        // (what a photo has waits till it's here: its file may only have moved, and brings more along)
        if let Some(path) = match p[0].as_str() {
            "heart" | "star" | "kind" | "stack" | "tag" | "place" => Some(&p[1]),
            "in" => p.get(2),
            _ => None,
        } {
            let there = |table: &str| {
                self.db
                    .prepare_cached(&format!(
                        "SELECT 1 FROM {table} WHERE account = ?1 AND path = ?2"
                    ))?
                    .exists([account, path])
            };
            if !there("main.items")? && (value.is_some() || !there("yours.files")?) {
                return Ok(value.is_none());
            }
        }
        // (one of the tables with a row for a file)
        let row = |table: &str, more: &str, what: Option<i64>| -> rusqlite::Result<bool> {
            let file = self.file_of(account, &p[1])?;
            match what {
                Some(n) if more.is_empty() => {
                    let _ = n;
                    self.db.execute(
                        &format!("INSERT OR IGNORE INTO yours.{table} (file) VALUES (?1)"),
                        [file],
                    )?
                }
                Some(n) => self.db.execute(
                    &format!("INSERT OR REPLACE INTO yours.{table} (file, {more}) VALUES (?1, ?2)"),
                    [file, n],
                )?,
                None => self.db.execute(
                    &format!("DELETE FROM yours.{table} WHERE file = ?1"),
                    [file],
                )?,
            };
            Ok(true)
        };
        let whole = |v: &Value| v.as_i64();
        let done = match p[0].as_str() {
            "heart" => row("hearts", "", value.map(|_| 1))?,
            "star" => match whole(&v) {
                Some(n) if !(0..=5).contains(&n) => return Ok(false),
                n => row("stars", "stars", n)?,
            },
            "kind" => match whole(&v) {
                Some(n) if !(0..=255).contains(&n) => return Ok(false),
                n => row("kinds", "kind", n)?,
            },
            "stack" => row("stacked", "top", whole(&v).map(|n| i64::from(n != 0)))?,
            "tag" if p.len() == 3 => {
                let file = self.file_of(account, &p[1])?;
                match whole(&v) {
                    Some(n) => self.db.execute(
                        "INSERT OR REPLACE INTO yours.tags (file, tag, has) VALUES (?1, ?2, ?3)",
                        params![file, p[2], n != 0],
                    )?,
                    None => self.db.execute(
                        "DELETE FROM yours.tags WHERE file = ?1 AND tag = ?2",
                        params![file, p[2]],
                    )?,
                };
                true
            }
            "place" => self.apply_place(account, &p[1], value.map(|_| &v))?,
            "in" if p.len() == 3 => {
                let Some(album) = self.of_uid("albums", &p[1])? else {
                    return Ok(value.is_none());
                };
                let file = self.file_of(account, &p[2])?;
                self.db.execute(
                    if value.is_some() {
                        "INSERT OR IGNORE INTO yours.members (album, file) VALUES (?1, ?2)"
                    } else {
                        "DELETE FROM yours.members WHERE album = ?1 AND file = ?2"
                    },
                    [album, file],
                )?;
                true
            }
            "nocopy" => {
                let Some(k) = unhex(&p[1]).filter(|k| k.len() == 32) else {
                    return Ok(false);
                };
                self.db.execute(
                    if value.is_some() {
                        "INSERT OR IGNORE INTO yours.no_copies (key) VALUES (?1)"
                    } else {
                        "DELETE FROM yours.no_copies WHERE key = ?1"
                    },
                    [k],
                )?;
                true
            }
            "password" => self.apply_password(value.map(|_| &v))?,
            "album" => self.apply_album(&p[1], value.map(|_| &v))?,
            "person" => self.apply_person(&p[1], value.map(|_| &v))?,
            "look" if p.len() == 3 => {
                let Some(person) = self.of_uid("people", &p[1])? else {
                    return Ok(value.is_none());
                };
                self.apply_look(person, &p[2], value.map(|_| &v))?
            }
            // (told to whoever keeps them)
            "set" | "out" | "since" => return Ok(true),
            // (all at once, when the rest is through: hide_and_show)
            "private" => return Ok(true),
            _ => return Ok(false),
        };
        came.choices |= done;
        // (only when it did something: who is who is worked out again then)
        came.people |= done && ["person", "look"].contains(&p[0].as_str());
        Ok(done)
    }

    /// Hides what's private on another computer, also what only came here now, and shows again what
    /// one of them did.
    fn hide_and_show(
        &self,
        facts: &BTreeMap<Key, Fact>,
        taken: &mut Vec<Key>,
        veils: &mut Veils,
    ) -> rusqlite::Result<bool> {
        let mut to_do: Vec<(Key, bool)> = taken
            .iter()
            .filter(|k| facts.get(*k).is_some_and(|f| f.value.is_none()))
            .map(|k| (k.clone(), false))
            .collect();
        let hide = facts
            .iter()
            .filter(|(_, f)| f.value.is_some() && f.local.is_none());
        to_do.extend(hide.map(|(k, _)| (k.clone(), true)));
        let mut any = false;
        for (k, on) in to_do {
            let Some(veil) = veil_of(&k) else { continue };
            let path = if on {
                let value = facts.get(&k).and_then(|f| f.value.as_deref());
                let here = veils.of(self, &k.0)?.get(&veil);
                here.filter(|h| is_it(value.unwrap_or_default(), h.1, h.2))
                    .map(|h| h.0.clone())
            } else {
                // (also one that isn't here just now)
                let all = self.private_paths()?.into_iter();
                all.filter(|(a, _)| *a == k.0)
                    .map(|(_, p)| p)
                    .find(|p| veiled(p) == veil)
            };
            let Some(path) = path else { continue };
            let file = self.file_of(&k.0, &path)?;
            any |= self.db.execute(
                if on {
                    "INSERT OR IGNORE INTO yours.private (file) VALUES (?1)"
                } else {
                    "DELETE FROM yours.private WHERE file = ?1"
                },
                [file],
            )? > 0;
            taken.push(k);
        }
        Ok(any)
    }

    fn apply_password(&self, v: Option<&Value>) -> rusqlite::Result<bool> {
        let Some(v) = v else {
            return self.forget_password().map(|_| true);
        };
        let part = |i: usize| v[i].as_str().and_then(unhex).filter(|b| !b.is_empty());
        let (Some(salt), Some(rounds), Some(sum)) = (
            part(0),
            v[1].as_u64()
                .filter(|r| (1..=10_000_000).contains(r))
                .and_then(|r| r.try_into().ok()),
            part(2),
        ) else {
            return Ok(false);
        };
        self.set_password(&crate::private::Kept { salt, rounds, sum })?;
        Ok(true)
    }

    /// Photos another computer says are private and that weren't here till now, by what they're told
    /// by. (One that was hidden here already may have been shown again since.)
    pub(super) fn told_private(&self, account: &str) -> rusqlite::Result<HashMap<String, String>> {
        self.db
            .prepare(
                "SELECT key, value FROM yours.facts WHERE account = ?1 AND value IS NOT NULL AND local IS NULL
                 AND key LIKE '[\"private\"%'",
            )?
            .query_map([account], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))?
            .map(|k| k.map(|(k, v)| (parts(&k).pop().unwrap_or_default(), v)))
            .collect()
    }

    /// It's hidden here now, before anyone may show it again.
    pub(super) fn is_hidden(&self, account: &str, path: &str) -> rusqlite::Result<()> {
        self.db.execute(
            "UPDATE yours.facts SET local = value WHERE account = ?1 AND key = ?2 AND local IS NULL",
            [account, &key(&["private", &veiled(path)])],
        )?;
        Ok(())
    }

    /// A photo was moved. A private one: only that very file is private in its old place (another
    /// computer may still have it there), not whatever is there next. (Runs before the move is noted.)
    pub(super) fn private_moved(
        &self,
        account: &str,
        from: &str,
        to: &str,
    ) -> rusqlite::Result<()> {
        let was: Option<(i64, i64)> = self
            .db
            .query_row(
                "SELECT f.size, f.modified FROM yours.files f JOIN yours.private p ON p.file = f.id
                 WHERE f.account = ?1 AND f.path = ?2",
                [account, from],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let of = |path: &str| key(&["private", &veiled(path)]);
        if let Some((size, modified)) = was {
            self.db.execute(
                "UPDATE yours.facts SET local = NULL, at = at + (value = '1'), value = ?3
                 WHERE account = ?1 AND key = ?2 AND value IS NOT NULL",
                params![account, of(from), json!([size, modified]).to_string()],
            )?;
        } else {
            // (it was shown since, and is back in its old place: shown there too)
            self.db.execute(
                "UPDATE yours.facts SET local = value WHERE account = ?1 AND key = ?2 AND value <> '1'",
                [account, &of(to)],
            )?;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn say(&self, account: &str, key: &str) {
        self.db
            .execute(
                "INSERT INTO yours.facts (account, key, value, at, who) VALUES (?1, ?2, '1', 5, 'x')",
                [account, key],
            )
            .unwrap();
    }

    fn apply_place(&self, account: &str, path: &str, v: Option<&Value>) -> rusqlite::Result<bool> {
        let file = self.file_of(account, path)?;
        let is = match v {
            Some(v) => {
                let n = |i: usize| v[i].as_f64();
                let own = n(2).zip(n(3));
                let (Some(lat), Some(lon)) = (n(0), n(1)) else {
                    return Ok(false);
                };
                if lat.abs() > 90.0 || lon.abs() > 180.0 {
                    return Ok(false);
                }
                self.db.execute(
                    "INSERT OR REPLACE INTO yours.taken_at (file, lat, lon, own_lat, own_lon, in_file)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![file, lat, lon, own.map(|o| o.0), own.map(|o| o.1), v[4].as_i64() == Some(1)],
                )?;
                Some((lat, lon))
            }
            None => {
                let own = self
                    .db
                    .query_row(
                        "SELECT own_lat, own_lon FROM yours.taken_at WHERE file = ?1",
                        [file],
                        |r| Ok(r.get::<_, Option<f64>>(0)?.zip(r.get(1)?)),
                    )
                    .optional()?;
                self.db
                    .execute("DELETE FROM yours.taken_at WHERE file = ?1", [file])?;
                match own {
                    Some(own) => own,
                    None => return Ok(true),
                }
            }
        };
        self.db.execute(
            "UPDATE main.items SET latitude = ?3, longitude = ?4 WHERE account = ?1 AND path = ?2",
            params![account, path, is.map(|a| a.0), is.map(|a| a.1)],
        )?;
        Ok(true)
    }

    /// Is an album filled by someone who isn't known here (any more)?
    fn fills_from_nobody(&self, uid: &str) -> rusqlite::Result<bool> {
        self.db
            .prepare(
                "SELECT 1 FROM yours.albums WHERE uid = ?1 AND json_extract(rule, '$.person') IS NOT NULL
                 AND json_extract(rule, '$.person') NOT IN (SELECT id FROM yours.people)",
            )?
            .exists([uid])
    }

    fn apply_album(&self, uid: &str, v: Option<&Value>) -> rusqlite::Result<bool> {
        let Some(v) = v else {
            self.db
                .execute("UPDATE yours.albums SET gone = 1 WHERE uid = ?1", [uid])?;
            return Ok(true);
        };
        let Some(name) = v["name"].as_str() else {
            return Ok(false);
        };
        let gone = v["gone"].as_i64() == Some(1);
        // (what it needs first: half an album would count as one that was changed here)
        let (mut rule, mut keeps) = (v["rule"].clone(), false);
        if rule.is_object() {
            // (someone who isn't known here: the album waits for them)
            if let Some(who) = rule["person"].as_str() {
                match self.of_uid("people", who)? {
                    Some(id) => rule["person"] = json!(id),
                    // (forgotten here: who fills it stays as it is, and the rest is done)
                    None if self.fills_from_nobody(uid)? => keeps = true,
                    None => return Ok(false),
                }
            }
            if let Some(a) = rule["only"].as_str().map(at_home) {
                rule["only"] = json!(a);
            }
            if let Some(a) = rule["folder"][0].as_str().map(at_home) {
                rule["folder"][0] = json!(a);
            }
        }
        let inside = match v["inside"].as_str() {
            Some(i) => match self.of_uid("albums", i)? {
                Some(i) => i,
                None => return Ok(false),
            },
            None => 0,
        };
        if self.of_uid("albums", uid)?.is_none() {
            // (one made here too, by the same name: they're one, under the lesser of the two ids)
            let here: Option<(i64, String)> = self
                .db
                .query_row(
                    "SELECT id, uid FROM yours.albums WHERE name = ?1 AND gone = 0 AND rule IS NULL",
                    [name],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .filter(|_| !gone && v["rule"].is_null());
            match here {
                Some((_, its)) if *its < *uid => return Ok(false),
                Some((id, _)) => self.db.execute(
                    "UPDATE yours.albums SET uid = ?2 WHERE id = ?1",
                    params![id, uid],
                )?,
                None => self.db.execute(
                    "INSERT INTO yours.albums (name, uid) VALUES (?1, ?2)",
                    [name, uid],
                )?,
            };
        }
        self.db.execute(
            "UPDATE yours.albums SET name = ?2, gone = ?3, inside = ?5, place = ?6,
                 rule = CASE WHEN ?7 THEN rule ELSE ?4 END WHERE uid = ?1",
            params![
                uid,
                name,
                gone,
                rule.is_object().then(|| rule.to_string()),
                inside,
                v["place"].as_i64(),
                keeps
            ],
        )?;
        Ok(true)
    }

    fn apply_person(&self, uid: &str, v: Option<&Value>) -> rusqlite::Result<bool> {
        let Some(v) = v else {
            if let Some(id) = self.of_uid("people", uid)? {
                self.db
                    .execute("DELETE FROM yours.looks WHERE person = ?1", [id])?;
                self.db
                    .execute("DELETE FROM yours.people WHERE id = ?1", [id])?;
                self.db
                    .execute("UPDATE main.faces SET grp = NULL WHERE grp = ?1", [id])?;
            }
            return Ok(true);
        };
        let (Some(name), Some(hidden)) = (v["name"].as_str(), v["hidden"].as_i64()) else {
            return Ok(false);
        };
        if self.of_uid("people", uid)?.is_none() {
            // (named here too: the same person, under the lesser of the two ids)
            let mut here = None;
            if !name.is_empty() && hidden < 2 {
                let all: Vec<(i64, String, String)> = self
                    .db
                    .prepare("SELECT id, uid, name FROM yours.people WHERE hidden < 2")?
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                for (id, its, n) in all {
                    if n.to_lowercase() == name.to_lowercase()
                        && self.is_pet(id)? == (v["pet"].as_bool() == Some(true))
                    {
                        here = Some((id, its));
                        break;
                    }
                }
            }
            match here {
                Some((_, its)) if *its < *uid => return Ok(false),
                Some((id, _)) => self.db.execute(
                    "UPDATE yours.people SET uid = ?2 WHERE id = ?1",
                    params![id, uid],
                )?,
                None => self
                    .db
                    .execute("INSERT INTO yours.people (uid) VALUES (?1)", [uid])?,
            };
        }
        self.db.execute(
            "UPDATE yours.people SET name = ?2, hidden = ?3 WHERE uid = ?1",
            params![uid, name, hidden.clamp(0, 2)],
        )?;
        Ok(true)
    }

    fn apply_look(&self, person: i64, sum: &str, v: Option<&Value>) -> rusqlite::Result<bool> {
        let Some(v) = v else {
            let all: Vec<(i64, Vec<u8>, i64)> = self
                .db
                .prepare("SELECT rowid, like, them FROM yours.looks WHERE person = ?1")?
                .query_map([person], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (row, like, them) in all {
                if look_sum(&like, them) == sum {
                    self.db
                        .execute("DELETE FROM yours.looks WHERE rowid = ?1", [row])?;
                }
            }
            return Ok(true);
        };
        let (Some(them), Some(like)) = (v[0].as_i64(), v[1].as_str().and_then(unhex)) else {
            return Ok(false);
        };
        let numbers = like.as_chunks::<4>();
        let sound = numbers.1.is_empty()
            && !like.is_empty()
            && like.len() <= 8192
            && numbers.0.iter().all(|b| f32::from_le_bytes(*b).is_finite());
        if !sound || look_sum(&like, them) != sum {
            return Ok(false);
        }
        self.db.execute(
            "INSERT INTO yours.looks (person, like, them) VALUES (?1, ?2, ?3)",
            params![person, like, them != 0],
        )?;
        Ok(true)
    }
}

fn look_sum(like: &[u8], them: i64) -> String {
    hex(&Sha256::digest([like, &[u8::from(them != 0)]].concat())[..12])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::faces::{self, Face, Kind};

    const A: &str = "/c/onedrive";

    struct Pc {
        lib: Library,
        me: &'static str,
        people: bool,
        settings: BTreeMap<String, Value>,
        out: Vec<String>,
        /// 0: its drive isn't there.
        accounts: usize,
    }

    impl Pc {
        fn new(me: &'static str, photos: &[&str]) -> Self {
            let lib = Library::in_memory().unwrap();
            for (n, p) in photos.iter().enumerate() {
                let m = Default::default();
                lib.put(A, p, false, n as u64 + 1, 5, None, &m, 1).unwrap();
            }
            Pc {
                lib,
                me,
                people: true,
                settings: BTreeMap::new(),
                out: Vec::new(),
                accounts: 1,
            }
        }
        fn share(&self, folder: &Path, now: i64) -> Came {
            let own = [Own {
                account: A.into(),
                folder: folder.into(),
                main: true,
                out: self.out.clone(),
            }];
            let c = Choices {
                own: &own[..self.accounts],
                me: self.me,
                people: self.people,
                settings: self.settings.clone(),
                now: 1_800_000_000_000 + now,
            };
            let mut came = Came::default();
            self.lib.share_choices(&c, &mut came).unwrap();
            came
        }
        fn id(&self, path: &str) -> i64 {
            self.lib.id_of(A, path).unwrap().unwrap()
        }
        fn hearts(&self) -> usize {
            self.lib.hearts().unwrap().len()
        }
        fn face(&self, path: &str, who: usize) {
            let all = self.lib.to_look(false).unwrap();
            let t = all.iter().find(|t| t.path == path).unwrap();
            let mut like = vec![0.0; faces::LONG];
            like[who] = 1.0;
            let face = Face {
                kind: Kind::Person,
                x: 0.1,
                y: 0.1,
                w: 0.5,
                h: 0.5,
                sure: 0.9,
                like,
            };
            self.lib.put_faces(t, &[face]).unwrap();
            self.lib.sort_faces().unwrap();
        }
        fn people(&self) -> Vec<(String, usize)> {
            let all = self.lib.people().unwrap().into_iter();
            all.map(|p| (p.name, p.items.len())).collect()
        }
    }

    #[test]
    fn its_own_old_files_are_known() {
        let is = |n: &str| is_old(&Path::new("/x").join(n), "pc");
        assert!(is("pc-old.ddpchoices") && is("pc-old2.ddpchoices"));
        assert!(!is("pc.ddpchoices") && !is("pc-older.ddpchoices") && !is("pc2-old.ddpchoices"));
    }

    #[test]
    fn everything_goes_over_and_what_is_taken_away_stays_away() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let photos = ["1.jpg", "2.jpg", "3.jpg"];
        let (pc, other) = (Pc::new("pc", &photos), Pc::new("sf", &photos));
        let ids = [pc.id("1.jpg"), pc.id("2.jpg")];
        pc.lib.set_hearts(&ids, true).unwrap();
        pc.lib.set_stars(&ids, 4).unwrap();
        pc.lib.set_tag(&ids[..1], "sea", true).unwrap();
        pc.lib.set_kind(&ids[..1], Some(3)).unwrap();
        pc.lib
            .tell_places(&[(ids[0], Some((47.6, -122.3)))])
            .unwrap();
        let big = pc.lib.new_album("Trips").unwrap();
        let small = pc.lib.new_album("North").unwrap();
        pc.lib.set_album_inside(small, big).unwrap();
        pc.lib.set_in_album(small, &ids, true).unwrap();
        pc.lib.set_no_copy(&[7; 32]).unwrap();
        pc.share(f, 1000);
        assert!(other.share(f, 2000).choices);
        assert_eq!(other.hearts(), 2);
        assert_eq!(other.lib.marks().unwrap().stars.len(), 2);
        assert_eq!(other.lib.marks().unwrap().kinds[&other.id("1.jpg")], 3);
        assert_eq!(
            other.lib.told_place(other.id("1.jpg")).unwrap(),
            Some((47.6, -122.3))
        );
        assert!(other.lib.no_copies().unwrap().contains(&[7; 32]));
        let albums = other.lib.albums().unwrap();
        assert_eq!(
            albums.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
            ["North", "Trips"]
        );
        assert_eq!((albums[0].items.len(), albums[0].inside), (2, albums[1].id));
        // nothing new: nothing changes, on either
        assert_eq!(pc.share(f, 3000), Came::default());
        assert_eq!(other.share(f, 3001), Came::default());
        // taken away on one, and it doesn't come back from the other
        other.lib.set_hearts(&[other.id("1.jpg")], false).unwrap();
        other.lib.tell_places(&[(other.id("1.jpg"), None)]).unwrap();
        other
            .lib
            .set_in_album(albums[0].id, &[other.id("2.jpg")], false)
            .unwrap();
        other.share(f, 4000);
        pc.share(f, 5000);
        other.share(f, 5001);
        assert_eq!((pc.hearts(), other.hearts()), (1, 1));
        assert_eq!(pc.lib.told_place(ids[0]).unwrap(), None);
        assert_eq!(pc.lib.albums().unwrap()[0].items.len(), 1);
        // both change the same one while apart: the later counts, on both
        pc.lib.set_stars(&ids[..1], 1).unwrap();
        other.lib.set_stars(&[other.id("1.jpg")], 5).unwrap();
        pc.share(f, 6000);
        other.share(f, 6001);
        pc.share(f, 6002);
        for p in [&pc, &other] {
            assert_eq!(p.lib.marks().unwrap().stars[&p.id("1.jpg")], 5);
        }
        // a new computer gets it all, also from one that's gone
        std::fs::remove_file(f.join("sf.ddpchoices")).unwrap();
        let new = Pc::new("new", &photos);
        new.share(f, 7000);
        assert_eq!((new.hearts(), new.lib.albums().unwrap().len()), (1, 2));
        pc.share(f, 8000);
        assert_eq!(pc.hearts(), 1);
    }

    #[test]
    fn private_photos_are_never_told_and_nothing_is_lost_by_hiding() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let photos = ["secret.jpg", "x/left.jpg", "2.jpg"];
        let (mut pc, other) = (Pc::new("pc", &photos), Pc::new("sf", &photos));
        let all: Vec<i64> = photos.iter().map(|p| pc.id(p)).collect();
        pc.lib.set_hearts(&all, true).unwrap();
        pc.share(f, 1000);
        other.share(f, 1001);
        assert_eq!(other.hearts(), 3);
        pc.lib.set_private(&all[..1], true).unwrap();
        pc.out = vec!["x/".into()];
        pc.share(f, 2000);
        let said = read(&f.join("pc.ddpchoices")).unwrap();
        assert!(!said.iter().any(|s| s.0.contains("secret")));
        assert!(!said.iter().any(|s| s.0.contains("left.jpg")));
        let came = other.share(f, 2001);
        assert_eq!(other.hearts(), 3, "not taken away there");
        assert_eq!(came.out, [(A.into(), "x/".into(), true)]);
        // (it's told until it's done)
        assert_eq!(other.share(f, 2002).out.len(), 1);
        assert_eq!(pc.share(f, 2003), Came::default());
        assert_eq!(pc.hearts(), 3);
    }

    #[test]
    fn what_was_away_doesnt_undo_and_a_wrong_clock_doesnt_win() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let photos = ["1.jpg", "2.jpg"];
        let (mut pc, other) = (Pc::new("pc", &photos), Pc::new("sf", &photos));
        let heart = |p: &Pc, n: &str, on: bool| p.lib.set_hearts(&[p.id(n)], on).unwrap();
        heart(&pc, "1.jpg", true);
        pc.share(f, 1000);
        other.share(f, 1001);
        // the drive is away for a round, and one is taken away on the other meanwhile
        pc.accounts = 0;
        pc.share(f, 2000);
        heart(&other, "1.jpg", false);
        other.share(f, 3000);
        pc.accounts = 1;
        pc.share(f, 4000);
        other.share(f, 4001);
        assert_eq!((pc.hearts(), other.hearts()), (0, 0));
        // left out for a while: the same
        heart(&pc, "2.jpg", true);
        pc.share(f, 5000);
        other.share(f, 5001);
        pc.out = vec!["2".into()];
        pc.share(f, 5100);
        heart(&other, "2.jpg", false);
        let mut c = other.share(f, 5200);
        pc.out.clear();
        c.choices = pc.share(f, 5300).choices;
        assert!(c.choices && pc.hearts() == 0);
        // the other's clock is a day ahead: what's changed here after it still counts
        heart(&other, "1.jpg", true);
        other.share(f, 86_400_000);
        pc.share(f, 6000);
        heart(&pc, "1.jpg", false);
        pc.share(f, 6001);
        pc.share(f, 6002);
        assert_eq!(pc.hearts(), 0);
        other.share(f, 86_400_001);
        assert_eq!(other.hearts(), 0);
        let was = std::fs::read(f.join("pc.ddpchoices")).unwrap();
        pc.share(f, 9_000_000);
        assert_eq!(was, std::fs::read(f.join("pc.ddpchoices")).unwrap());
    }

    #[test]
    fn a_choice_waits_for_its_photo_and_albums_never_go_round() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let (pc, other) = (Pc::new("pc", &["y.jpg"]), Pc::new("sf", &["x.jpg"]));
        pc.lib.set_hearts(&[pc.id("y.jpg")], true).unwrap();
        let (a, b) = (
            pc.lib.new_album("A").unwrap(),
            pc.lib.new_album("B").unwrap(),
        );
        pc.share(f, 1000);
        assert!(other.share(f, 1001).choices);
        assert_eq!(other.hearts(), 0);
        let m = Default::default();
        other.lib.put(A, "y.jpg", false, 1, 5, None, &m, 1).unwrap();
        other.share(f, 1100);
        assert_eq!(other.hearts(), 1);
        // each puts one in the other while apart
        let of = |p: &Pc, name: &str| {
            let all = p.lib.albums().unwrap();
            let a = all.iter().find(|a| a.name == name).unwrap();
            (a.id, a.inside)
        };
        pc.lib.set_album_inside(a, b).unwrap();
        other
            .lib
            .set_album_inside(of(&other, "B").0, of(&other, "A").0)
            .unwrap();
        for n in 0..3 {
            pc.share(f, 2000 + n * 10);
            other.share(f, 2005 + n * 10);
        }
        let top = |p: &Pc| ["A", "B"].map(|n| of(p, n).1 == 0);
        assert_eq!(top(&pc).iter().filter(|t| **t).count(), 1);
        assert_eq!(top(&pc), top(&other));
        assert_eq!(pc.share(f, 3000), Came::default());
        assert_eq!(other.share(f, 3001), Came::default());
    }

    #[test]
    fn an_album_filled_by_someone_outlives_people_being_off() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let (mut pc, other) = (Pc::new("pc", &["1.jpg"]), Pc::new("sf", &["1.jpg"]));
        pc.face("1.jpg", 0);
        let ann = pc.lib.people().unwrap()[0].id;
        pc.lib.name_person(ann, "Ann").unwrap();
        // (one with a name has a number of its own)
        let q = "SELECT id FROM yours.people";
        let ann: i64 = pc.lib.db.query_row(q, [], |r| r.get(0)).unwrap();
        let album = pc.lib.new_album("Of Ann").unwrap();
        let rule = |p: &Pc| -> Value {
            let t: String = p
                .lib
                .db
                .query_row("SELECT rule FROM yours.albums", [], |r| r.get(0))
                .unwrap();
            serde_json::from_str(&t).unwrap()
        };
        let who = |p: &Pc| rule(p)["person"].as_i64();
        let id = |p: &Pc| -> Option<i64> {
            let q = "SELECT id FROM yours.people WHERE name = 'Ann'";
            p.lib.db.query_row(q, [], |r| r.get(0)).ok()
        };
        pc.lib
            .db
            .execute(
                "UPDATE yours.albums SET rule = ?2 WHERE id = ?1",
                params![album, json!({"person": ann}).to_string()],
            )
            .unwrap();
        pc.share(f, 1000);
        other.share(f, 1001);
        assert_eq!(who(&other), id(&other));
        assert!(who(&other).is_some());
        pc.lib.forget_people().unwrap();
        pc.people = false;
        pc.share(f, 2000);
        other.share(f, 2001);
        assert_eq!(who(&other), id(&other));
        assert!(who(&other).is_some(), "still Ann's there");
        // renamed while she isn't known here, on either
        let name = |p: &Pc| p.lib.albums().unwrap()[0].name.clone();
        pc.lib.rename_album(album, "Annie").unwrap();
        pc.share(f, 2100);
        other.share(f, 2101);
        assert_eq!(name(&other), "Annie");
        assert_eq!(who(&other), id(&other));
        let there = other.lib.albums().unwrap()[0].id;
        other.lib.rename_album(there, "Of Ann").unwrap();
        other.share(f, 2200);
        assert!(pc.share(f, 2201).choices);
        assert_eq!(name(&pc), "Of Ann");
        assert_eq!(pc.share(f, 2202), Came::default());
        pc.people = true;
        pc.share(f, 3000);
        assert!(id(&pc).is_some());
        assert_eq!(who(&pc), id(&pc), "and here again");
        assert_eq!(pc.share(f, 3001), Came::default());
        // deleted while People is off: it doesn't come back
        pc.lib.forget_people().unwrap();
        pc.people = false;
        pc.lib.set_album_gone(album, true).unwrap();
        pc.share(f, 4000);
        other.share(f, 4001);
        pc.people = true;
        pc.share(f, 4002);
        pc.share(f, 4003);
        let gone = |p: &Pc| p.lib.albums().unwrap().len();
        assert_eq!((gone(&pc), gone(&other)), (0, 0));
    }

    #[test]
    fn private_is_told_again_and_survives_a_move() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let photos = ["1.jpg", "2.jpg"];
        let (pc, other) = (Pc::new("pc", &photos), Pc::new("sf", &photos));
        let set = |p: &Pc, on: bool| p.lib.set_private(&[p.id("1.jpg")], on).unwrap();
        let hidden = |p: &Pc| p.lib.private().unwrap().len();
        // back and forth, each time only one round on each
        set(&pc, true);
        for n in 0..4 {
            let (from, to) = if n % 2 == 0 {
                (&pc, &other)
            } else {
                (&other, &pc)
            };
            from.share(f, 1000 + n * 10);
            assert!(to.share(f, 1005 + n * 10).choices);
            assert_eq!(hidden(to), usize::from(n % 2 == 0));
            // (what was hidden is shown there, and hidden again here)
            set(to, n % 2 != 0);
        }
        set(&pc, true);
        pc.share(f, 2000);
        other.share(f, 2001);
        assert_eq!((hidden(&pc), hidden(&other)), (1, 1));
        // moved on one: the other still has it in its old place, and shows it nowhere
        pc.lib.moved(A, "1.jpg", "b.jpg").unwrap();
        pc.share(f, 3000);
        other.share(f, 3001);
        assert_eq!((hidden(&pc), hidden(&other)), (1, 1));
        other.lib.moved(A, "1.jpg", "b.jpg").unwrap();
        other.share(f, 3100);
        pc.share(f, 3101);
        assert_eq!((hidden(&pc), hidden(&other)), (1, 1));
        // one that came in while the scan didn't know yet: hidden the next time
        pc.lib.set_private(&[pc.id("b.jpg")], false).unwrap();
        pc.share(f, 4000);
        let new = Pc::new("new", &["2.jpg"]);
        pc.lib.set_private(&[pc.id("2.jpg")], true).unwrap();
        pc.lib.set_private(&[pc.id("b.jpg")], true).unwrap();
        pc.share(f, 4100);
        new.share(f, 4101);
        assert_eq!(hidden(&new), 1);
        let m = Default::default();
        new.lib.put(A, "b.jpg", false, 1, 5, None, &m, 1).unwrap();
        assert!(new.share(f, 4200).choices);
        assert_eq!(hidden(&new), 2);
        assert_eq!(new.share(f, 4300), Came::default());
    }

    #[test]
    fn the_backup_waits_for_the_scan_and_for_people() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let pc = Pc::new("pc", &["1.jpg", "2.jpg"]);
        pc.lib
            .set_hearts(&[pc.id("1.jpg"), pc.id("2.jpg")], true)
            .unwrap();
        pc.face("1.jpg", 0);
        let who = pc.lib.people().unwrap()[0].id;
        pc.lib.name_person(who, "Ann").unwrap();
        pc.share(f, 1000);
        // a new library: the scan has one photo so far, and People isn't on
        let mut again = Pc::new("pc", &["1.jpg"]);
        again.people = false;
        again.share(f, 2000);
        again.share(f, 2010);
        assert_eq!(again.hearts(), 1);
        let m = Default::default();
        again.lib.put(A, "2.jpg", false, 2, 5, None, &m, 1).unwrap();
        again.share(f, 3000);
        assert_eq!(again.hearts(), 2);
        again.people = true;
        assert!(again.share(f, 4000).people);
        // it can't be read once: it's put aside, and read when it can be
        let file = f.join("pc.ddpchoices");
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, &good[..good.len() / 2]).unwrap();
        let third = Pc::new("pc", &["1.jpg", "2.jpg"]);
        third.share(f, 5000);
        assert_eq!(third.hearts(), 0);
        let old = f.join("pc-old.ddpchoices");
        std::fs::write(&old, &good).unwrap();
        third.share(f, 6000);
        assert!(third.hearts() == 2 && !old.exists());
        // turned off on purpose: names leave the file
        third.lib.forget_people().unwrap();
        let mut third = third;
        third.people = false;
        third.share(f, 7000);
        assert!(!read(&file).unwrap().iter().any(|s| s.0.contains("person")));
    }

    #[test]
    fn what_is_shown_again_stays_shown() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let (pc, other) = (Pc::new("pc", &["1.jpg"]), Pc::new("sf", &["1.jpg"]));
        let hidden = |p: &Pc| p.lib.private().unwrap().len();
        let set = |p: &Pc, n: &str, on: bool| p.lib.set_private(&[p.id(n)], on).unwrap();
        set(&pc, "1.jpg", true);
        pc.share(f, 1000);
        other.share(f, 1001);
        // shown and renamed before a round: it's shown on the other too
        set(&pc, "1.jpg", false);
        pc.lib.moved(A, "1.jpg", "b.jpg").unwrap();
        pc.share(f, 2000);
        other.share(f, 2001);
        other.lib.moved(A, "1.jpg", "b.jpg").unwrap();
        other.share(f, 2002);
        pc.share(f, 2003);
        assert_eq!((hidden(&pc), hidden(&other)), (0, 0));
        // private and moved away: another photo by the old name is shown, on both
        set(&pc, "b.jpg", true);
        pc.share(f, 3000);
        other.share(f, 3001);
        pc.lib.moved(A, "b.jpg", "c.jpg").unwrap();
        pc.share(f, 4000);
        other.share(f, 4001);
        assert_eq!(hidden(&other), 1);
        other.lib.moved(A, "b.jpg", "c.jpg").unwrap();
        other.share(f, 4002);
        pc.share(f, 4003);
        let m = Default::default();
        for p in [&pc, &other] {
            p.lib.put(A, "b.jpg", false, 77, 99, None, &m, 1).unwrap();
            p.share(f, 5000);
            assert_eq!(p.lib.private().unwrap(), [p.id("c.jpg")].into());
        }
        // it isn't here while it's shown on the other
        let gone = other.id("c.jpg");
        let t = "UPDATE main.items SET path = ?2 WHERE id = ?1";
        other.lib.db.execute(t, params![gone, "away.jpg"]).unwrap();
        set(&pc, "c.jpg", false);
        pc.share(f, 6000);
        other.share(f, 6001);
        other.lib.db.execute(t, params![gone, "c.jpg"]).unwrap();
        assert_eq!(hidden(&other), 0);
    }

    #[test]
    fn its_own_file_is_the_backup() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let pc = Pc::new("pc", &["1.jpg", "2.jpg"]);
        pc.lib.set_hearts(&[pc.id("1.jpg")], true).unwrap();
        pc.lib.set_private(&[pc.id("2.jpg")], true).unwrap();
        pc.lib.new_album("Trips").unwrap();
        pc.share(f, 1000);
        // everything here is lost, and it's the only computer
        let again = Pc::new("pc", &["1.jpg", "2.jpg"]);
        assert!(again.share(f, 2000).choices);
        assert_eq!(again.hearts(), 1);
        assert_eq!(again.lib.private().unwrap().len(), 1);
        assert_eq!(again.lib.albums().unwrap().len(), 1);
    }

    #[test]
    fn private_is_private_everywhere_with_one_password() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let (pc, other) = (
            Pc::new("zz", &["1.jpg", "2.jpg"]),
            Pc::new("aa", &["1.jpg"]),
        );
        let word = |n: u8| crate::private::Kept {
            salt: vec![n; 16],
            rounds: 9,
            sum: vec![n; 32],
        };
        pc.lib.set_password(&word(1)).unwrap();
        other.lib.set_password(&word(2)).unwrap();
        pc.lib
            .set_private(&[pc.id("1.jpg"), pc.id("2.jpg")], true)
            .unwrap();
        pc.share(f, 1000);
        let said = read(&f.join("zz.ddpchoices")).unwrap();
        assert!(!said.iter().any(|s| s.0.contains("jpg")), "never by name");
        assert!(other.share(f, 2000).choices);
        // (the one that shared first has the password)
        assert_eq!(other.lib.password().unwrap(), Some(word(1)));
        assert!(other.lib.private().unwrap().contains(&other.id("1.jpg")));
        pc.share(f, 2500);
        assert_eq!(pc.lib.password().unwrap(), Some(word(1)));
        // a photo that comes later is known by the scan
        assert!(
            other
                .lib
                .told_private(A)
                .unwrap()
                .contains_key(&veiled("2.jpg"))
        );
        // nothing new, and a new password goes over, and so does showing one again
        assert_eq!(other.share(f, 3000), Came::default());
        other.lib.set_password(&word(3)).unwrap();
        other.lib.set_private(&[other.id("1.jpg")], false).unwrap();
        other.share(f, 4000);
        pc.share(f, 5000);
        assert_eq!(pc.lib.password().unwrap(), Some(word(3)));
        assert_eq!(pc.lib.private().unwrap(), [pc.id("2.jpg")].into());
    }

    #[test]
    fn names_go_over_and_two_of_the_same_are_one() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let photos = ["1.jpg", "2.jpg", "3.jpg"];
        let (mut pc, other) = (Pc::new("pc", &photos), Pc::new("sf", &photos));
        for p in [&pc, &other] {
            p.face("1.jpg", 0);
            p.face("2.jpg", 1);
        }
        let named = |p: &Pc, photo: &str, name: &str| {
            let all = p.lib.people().unwrap();
            let who = all.iter().find(|x| x.items.contains(&p.id(photo))).unwrap();
            p.lib.name_person(who.id, name).unwrap();
        };
        named(&pc, "1.jpg", "Ann");
        named(&other, "1.jpg", "Ann");
        named(&pc, "2.jpg", "Bo");
        // (one of them refuses the other's Ann, whose computer is off: that's not news each time)
        pc.share(f, 1000);
        other.share(f, 1005);
        pc.share(f, 1006);
        assert!(!pc.share(f, 1007).people);
        for n in 1..3 {
            pc.share(f, 1000 + n * 10);
            other.share(f, 1005 + n * 10);
        }
        assert!(!pc.share(f, 2000).people && !other.share(f, 2001).people);
        for p in [&pc, &other] {
            p.lib.sort_again(|_, _| false).unwrap();
            let mut who = p.people();
            who.sort();
            assert_eq!(
                who,
                [("Ann".to_string(), 1), ("Bo".to_string(), 1)],
                "{}",
                p.me
            );
        }
        // People off on one: its names are gone there and from its file, not from the other
        pc.lib.forget_people().unwrap();
        pc.people = false;
        pc.share(f, 3000);
        assert!(
            !read(&f.join("pc.ddpchoices"))
                .unwrap()
                .iter()
                .any(|s| s.0.contains("person"))
        );
        other.share(f, 3001);
        assert_eq!(other.people().iter().filter(|p| !p.0.is_empty()).count(), 2);
        assert_eq!(pc.people().len(), 0);
        // and on again: they're back
        pc.people = true;
        pc.share(f, 4000);
        pc.share(f, 4001);
        pc.face("1.jpg", 0);
        pc.lib.sort_again(|_, _| false).unwrap();
        assert!(pc.people().iter().any(|p| p.0 == "Ann"));
    }

    #[test]
    fn settings_go_over_and_what_is_damaged_does_nothing() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path();
        let (mut pc, mut other) = (Pc::new("pc", &["1.jpg"]), Pc::new("sf", &["1.jpg"]));
        pc.settings.insert("slide_seconds".into(), json!(9));
        pc.lib.set_hearts(&[pc.id("1.jpg")], true).unwrap();
        pc.share(f, 1000);
        // half of it, nonsense, and a newer version
        let file = f.join("pc.ddpchoices");
        let good = std::fs::read(&file).unwrap();
        let half = {
            let all = read(&file).unwrap();
            let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
            let line = serde_json::to_string(&all[0]).unwrap();
            gz.write_all(format!("{FORMAT}\n{line}\n").as_bytes())
                .unwrap();
            gz.finish().unwrap()
        };
        for bad in [&good[..good.len() / 2], b"nonsense", &half[..]] {
            std::fs::write(&file, bad).unwrap();
            assert_eq!(other.share(f, 1500), Came::default());
            assert_eq!(other.hearts(), 0);
        }
        std::fs::write(&file, &good).unwrap();
        let came = other.share(f, 2000);
        assert_eq!(came.settings, [("slide_seconds".into(), Some(json!(9)))]);
        assert_eq!(other.hearts(), 1);
        other.settings.insert("slide_seconds".into(), json!(9));
        assert_eq!(other.share(f, 2001), Came::default());
        // back to how it comes, on the other
        other.settings.clear();
        other.share(f, 3000);
        assert_eq!(pc.share(f, 3001).settings, [("slide_seconds".into(), None)]);
        // no longer shared: only its own file goes, and the choices stay
        let own = [Own {
            account: A.into(),
            folder: f.into(),
            main: true,
            out: Vec::new(),
        }];
        other.lib.unshare_choices(&own, "sf").unwrap();
        assert!(file.exists() && !f.join("sf.ddpchoices").exists());
        assert_eq!(other.hearts(), 1);
    }
}
