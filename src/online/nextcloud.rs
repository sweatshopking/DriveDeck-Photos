// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! The same for Nextcloud: what `online` does with OneDrive, done with a person's own server. What the
//! server says of a photo is told in the words OneDrive uses (`told`), so the library, undo and the
//! recycle bin don't know the difference.
//!
//! A server isn't Microsoft: it may be a small computer at home, it has no list of what changed, its
//! recycle bin may be off without a word, and what's shared or connected there isn't the person's own.
//! So here folders are looked at one by one (only those that changed), few things are asked at once, and
//! a photo is kept on this computer before it's deleted there, unless the bin was seen to work.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use drivedeck_core::cloud::No;
use drivedeck_core::nextcloud::{self as nc, Account, Can, Entry, Kind, Over};
use drivedeck_core::tr;
use serde_json::{Value, json};

use super::{Told, keep, lock, news, preview_file, quick, stale, stopped, unkept, used};
use crate::engine::metadata::Metadata;
use crate::engine::{movie, mpv, thumbs};
use crate::library::Library;
use crate::library::cloud::{Cloud, Far, News, Photo};
use crate::storage::sources::{self, Source};

pub fn is(account: &str) -> bool {
    nc::is_id(account)
}

// ---- asking ----

/// A server asked to be left alone until then.
static REST: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

fn rest(account: &str) -> Duration {
    lock(&REST)
        .as_ref()
        .and_then(|r| r.get(account))
        .map_or(Duration::ZERO, |t| {
            t.saturating_duration_since(Instant::now())
        })
}

/// Sign-ins a server said no to, and when. They aren't tried over and over: it would take that for
/// someone guessing passwords, and answer everyone at this address slower and slower.
static REFUSED: Mutex<Option<HashMap<String, (Account, Instant)>>> = Mutex::new(None);

/// Has the server said no to this account's sign-in? (Till it's connected again.)
pub fn refused(account: &str) -> bool {
    let now = nc::account(account);
    lock(&REFUSED)
        .as_ref()
        .and_then(|r| r.get(account))
        .is_some_and(|(a, _)| Some(a) == now.as_ref())
}

fn no(status: u16) -> No {
    No {
        status,
        wait: None,
        words: nc::words(status),
    }
}

fn strange() -> No {
    No {
        status: 1,
        wait: None,
        words: tr!("The Nextcloud server sent an unexpected reply. Try again later."),
    }
}

/// Asks once.
fn ask<T>(account: &str, how: &mut dyn FnMut(&Account) -> Result<T, No>) -> Result<T, No> {
    if !crate::settings::online() {
        let no = super::offline();
        return Err(No {
            words: nc::named(&no.words),
            ..no
        });
    }
    let a = nc::account(account).ok_or_else(|| no(401))?;
    let again = {
        let all = lock(&REFUSED);
        let before = all.as_ref().and_then(|r| r.get(account));
        before.is_some_and(|(b, when)| *b == a && when.elapsed() < Duration::from_secs(600))
    };
    if again {
        return Err(no(401));
    }
    let done = how(&a);
    match &done {
        Err(e) if e.status == 401 => {
            lock(&REFUSED)
                .get_or_insert_default()
                .insert(account.into(), (a, Instant::now()));
        }
        Err(e) if matches!(e.status, 429 | 503) => {
            let until = Instant::now() + e.wait.unwrap_or(Duration::from_secs(5));
            lock(&REST)
                .get_or_insert_default()
                .insert(account.into(), until);
        }
        Ok(_) => {
            if let Some(r) = lock(&REFUSED).as_mut() {
                r.remove(account);
            }
        }
        _ => {}
    }
    done
}

/// Asks for something a person waits for: again when it's only busy, or the network was gone a moment.
/// `how` hears whether it was asked before: that one may have come through.
fn patiently<T>(
    account: &str,
    how: &mut dyn FnMut(&Account, bool) -> Result<T, No>,
) -> Result<T, No> {
    let (mut tries, mut lost) = (0, false);
    loop {
        std::thread::sleep(rest(account).min(Duration::from_secs(60)));
        match ask(account, &mut |a| how(a, lost)) {
            Err(e)
                // (500: it got in its own way, as when it looks through a folder that's being moved into)
                if matches!(e.status, 423 | 429 | 502..=504) && tries < 4
                    || e.status == 500 && tries < 1
                    || e.status == 0 && tries < 2 && crate::settings::online() =>
            {
                tries += 1;
                lost |= e.status != 429;
                std::thread::sleep(Duration::from_millis(500 << tries));
            }
            r => return r,
        }
    }
}

static KNOWN: Mutex<Option<HashMap<String, (Can, Instant)>>> = Mutex::new(None);

/// Is it known that its server has no recycle bin? (Nothing is asked for this.)
pub fn keeps_no_deleted(account: &str) -> bool {
    let known = lock(&KNOWN);
    let can = known.as_ref().and_then(|k| k.get(account));
    can.is_some_and(|(c, _)| !c.bin)
}

/// What a server can do, asked now and then.
pub fn can(account: &str) -> Result<Can, No> {
    if let Some((c, when)) = lock(&KNOWN).get_or_insert_default().get(account)
        && when.elapsed() < Duration::from_secs(600)
    {
        return Ok(c.clone());
    }
    let c = patiently(account, &mut |a, _| a.can())?;
    lock(&KNOWN)
        .get_or_insert_default()
        .insert(account.into(), (c.clone(), Instant::now()));
    Ok(c)
}

// ---- where things are ----

fn up(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |p| p.0)
}

fn below(dir: &str, name: &str) -> String {
    match dir.trim_matches('/') {
        "" => name.to_string(),
        d => format!("{d}/{name}"),
    }
}

/// One thing of the account by its number there, wherever it is now.
fn by_id(account: &str, id: &str) -> Result<Entry, No> {
    let known = quick(|l| l.cloud_path(account, id)).flatten();
    if let Some(p) = known {
        match patiently(account, &mut |a, _| a.one(&p)) {
            Ok(e) if e.id == id => return Ok(e),
            Err(e) if e.status != 404 => return Err(e),
            // (moved there, or another one has its place)
            _ => {}
        }
    }
    let ids = [id.to_string()];
    let at = patiently(account, &mut |a, _| a.find(&ids))?;
    let at = at.get(id).ok_or_else(|| no(404))?;
    let e = patiently(account, &mut |a, _| a.one(at))?;
    if e.id == id { Ok(e) } else { Err(no(404)) }
}

fn like(e: &Entry, f: &Far) -> bool {
    e.size == f.size && (e.modified - f.modified).abs() <= 1
}

/// Folders that were made or asked for a moment ago: the list doesn't have them all yet.
static FOLDERS: Mutex<Option<HashMap<(String, String), String>>> = Mutex::new(None);

fn folder_path(account: &str, id: &str) -> Result<String, No> {
    if let Some((_, top)) = quick(|l| l.cloud_from(account)).flatten()
        && top == id
    {
        return Ok(String::new());
    }
    let key = (account.to_string(), id.to_string());
    let known = lock(&FOLDERS).as_ref().and_then(|f| f.get(&key).cloned());
    match known {
        Some(p) => Ok(p),
        None => by_id(account, id).map(|e| e.path),
    }
}

/// The folder "Trips/North" of an account, made when it isn't there; "" is the top one.
pub fn folder_id(account: &str, dir: &str) -> Result<String, No> {
    let dir = dir.trim_matches('/');
    if !dir.is_empty() {
        patiently(account, &mut |a, _| a.make_folder(dir))?;
    }
    let e = patiently(account, &mut |a, _| a.one(dir))?;
    lock(&FOLDERS)
        .get_or_insert_default()
        .insert((account.into(), e.id.clone()), dir.into());
    Ok(e.id)
}

// ---- in OneDrive's words ----

/// "28/10", "2.8", or 2.8.
fn number(t: &str) -> Option<f64> {
    let n = match t.split_once('/') {
        Some((a, b)) => a.trim().parse::<f64>().ok()? / b.trim().parse::<f64>().ok()?,
        None => t.trim().parse().ok()?,
    };
    n.is_finite().then_some(n)
}

/// What the server says of one thing, as OneDrive's list would say it.
fn told(e: &Entry, parent: &str) -> Value {
    let name = e.name();
    let mut v = json!({"id": e.id, "name": name, "parentReference": {"id": parent}});
    if e.folder {
        v["folder"] = json!({});
        return v;
    }
    let when = chrono::DateTime::from_timestamp(e.modified, 0).unwrap_or_default();
    v["size"] = json!(e.size);
    v["file"] = json!({});
    v["fileSystemInfo"] = json!({"lastModifiedDateTime": when.to_rfc3339()});
    if !e.etag.is_empty() {
        v["eTag"] = json!(e.etag);
    }
    let video = e.mime.starts_with("video/");
    if video {
        v["video"] = json!({});
    }
    let said = |k: &str| e.photo.get(k).map(|t| t.trim()).filter(|t| !t.is_empty());
    let n = |k: &str| said(k).and_then(number).filter(|n| *n > 0.0);
    // (these are turned as they're read)
    let heif = Path::new(name).extension().is_some_and(|x| {
        ["heic", "heif", "hif", "avif", "jxl"]
            .iter()
            .any(|h| x.eq_ignore_ascii_case(h))
    });
    let lies = n("Orientation")
        .filter(|o| !heif && *o <= 8.0)
        .map(|o| o as u64);
    if let (Some(w), Some(h)) = (n("width"), n("height")) {
        // (it gives them as the photo is looked at, the library keeps them as they lie in the file)
        let (w, h) = if lies.is_some_and(|o| o >= 5) {
            (h, w)
        } else {
            (w, h)
        };
        let size = json!({"width": w as u64, "height": h as u64});
        v[if video { "video" } else { "image" }] = size;
    }
    if video {
        return v;
    }
    // ("2019:07:01 12:00:00", the clock of the camera. The server's own idea of when that was is wrong
    // for many)
    let taken = said("DateTimeOriginal").and_then(|t| {
        chrono::NaiveDateTime::parse_from_str(t.get(..19)?, "%Y:%m:%d %H:%M:%S").ok()
    });
    let mut p = json!({"cameraMake": said("Make"), "cameraModel": said("Model"), "fNumber": n("FNumber"),
        "iso": n("ISOSpeedRatings").or(n("PhotographicSensitivity")).map(|n| n as u64),
        "focalLength": n("FocalLength"), "orientation": lies});
    if let Some(t) = taken {
        p["takenDateTime"] = json!(t.format("%Y-%m-%dT%H:%M:%SZ").to_string());
    }
    if let Some(t) = n("ExposureTime") {
        p["exposureNumerator"] = json!(t);
        p["exposureDenominator"] = json!(1.0);
    }
    v["photo"] = p;
    if let (Some(a), Some(b)) = (
        said("latitude").and_then(number),
        said("longitude").and_then(number),
    ) {
        v["location"] = json!({"latitude": a, "longitude": b});
    }
    v
}

// ---- the list ----

/// So many folders are read at once.
const READERS: usize = 4;

/// How often places the server only shows are looked at whole: what changed in them isn't always seen
/// by the server itself.
const THOROUGH: i64 = 24 * 3600;

struct Job {
    id: String,
    path: String,
}

/// A folder whose content is being read, and the ones it's in: what someone shares can be in two places,
/// by itself and in a folder that's shared too, with the same id in both.
struct Node {
    ups: Vec<String>,
    etag: String,
    /// So many in it, and itself, are still to be read.
    left: usize,
    /// All was read, so its mark can be kept.
    whole: bool,
    /// Something in it is missing: its mark waits till it's known where that went.
    waits: bool,
}

/// Reads a folder as patiently as the server needs. An error with `status` 0 or 401 is about all of
/// it, any other only about this folder.
fn read_folder(account: &str, path: &str, round: u64) -> Result<(Entry, Vec<Entry>), No> {
    let mut tries = 0;
    loop {
        let from = Instant::now();
        // (previews that are looked at go first; but it does go on)
        while !rest(account).is_zero() || previews_wait() && from.elapsed() < Duration::from_secs(4)
        {
            if stale(round) {
                return Err(stopped());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if stale(round) {
            return Err(stopped());
        }
        match ask(account, &mut |a| a.list(path)) {
            Err(e) if e.status == 0 && crate::settings::online() && tries < 3 => {
                tries += 1;
                std::thread::sleep(Duration::from_secs(tries));
            }
            Err(e) if matches!(e.status, 429 | 500 | 502..=504) => {
                // (all of the server, or only what's connected at this folder?)
                let whole = path.is_empty() || ask(account, &mut |a| a.one("")).is_err();
                if !whole {
                    return Err(e);
                }
                tries += 1;
                if tries > 5 {
                    return Err(No { status: 0, ..e });
                }
                std::thread::sleep(Duration::from_millis(500 << tries));
            }
            r => return r,
        }
    }
}

fn whole_server(e: &No) -> bool {
    matches!(e.status, 0 | 401)
}

/// Photos are most likely in these: they're read first.
fn likely(name: &str) -> bool {
    let n = name.to_lowercase();
    [
        "photo", "picture", "camera", "upload", "dcim", "bilder", "foto", "image",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// What's known of a photo stays when the server doesn't say it (its date was read from the file).
fn as_known(lib: &Library, account: &str, n: &mut News) {
    if let News::Is(Cloud {
        id, photo: Some(p), ..
    }) = n
        && p.about.taken_local.is_none()
        && let Ok(Some(Cloud {
            photo: Some(was), ..
        })) = lib.cloud_one(account, id)
        && (was.size, was.modified) == (p.size, p.modified)
    {
        let new = std::mem::take(&mut p.about);
        p.about = Metadata {
            width: was.about.width.or(new.width),
            height: was.about.height.or(new.height),
            orientation: was.about.orientation.or(new.orientation),
            latitude: was.about.latitude.or(new.latitude),
            longitude: was.about.longitude.or(new.longitude),
            make: was.about.make.clone().or(new.make),
            model: was.about.model.clone().or(new.model),
            ..was.about
        };
    }
}

/// What's here for the first time, or since the last look, of one account.
pub fn look(
    lib: &Library,
    a: &Source,
    round: u64,
    changed: &(dyn Fn() + Sync),
) -> Result<(), String> {
    let sql = |e: rusqlite::Error| e.to_string();
    if nc::account(&a.id).is_none() {
        return Ok(());
    }
    // (a folder of Nextcloud's own app is never made here: on a drive that isn't connected just now, that
    // app would find it empty)
    if crate::storage::only_online(&a.root) {
        let _ = std::fs::create_dir_all(&a.root);
    }
    let join = |top: &str, whole: bool| -> Result<(), String> {
        // (the drive with the folder of Nextcloud's own app isn't connected: what's in there would look
        // as if it weren't on this computer)
        if a.root.is_dir()
            && lib
                .join_cloud(&a.id, top, &a.root, &a.skip, whole)
                .map_err(sql)?
        {
            changed();
        }
        Ok(())
    };
    let top = read_top(&a.id, round).map_err(|e| e.words)?;
    // (another server at the same address, or all of it was put back from a copy: from the start)
    let from = lib.cloud_from(&a.id).map_err(sql)?;
    let last: i64 = match &from {
        Some((when, t)) if *t == top.id => when.parse().unwrap_or(0),
        _ => {
            lib.forget_cloud(&a.id).map_err(sql)?;
            if from.is_some() {
                lib.new_ids(&a.id).map_err(sql)?;
            }
            lib.set_cloud_from(&a.id, "0", &top.id, false)
                .map_err(sql)?;
            0
        }
    };
    // (what deleting there means is told before it's asked)
    let _ = can(&a.id);
    let now = chrono::Utc::now().timestamp();
    let thorough = !(0..THOROUGH).contains(&(now - last));
    let marks = lib.folder_marks(&a.id).map_err(sql)?;
    let same = |e: &Entry| {
        !e.etag.is_empty()
            && marks.get(&e.id) == Some(&e.etag)
            && !(thorough && e.kind == Kind::External)
    };
    if !same(&top) || thorough {
        let mut walk = Walk::new(lib, a, changed, &same);
        walk.all(&top, round, &join)?;
        let when = if thorough { now } else { last };
        lib.set_cloud_from(&a.id, &when.to_string(), &top.id, true)
            .map_err(sql)?;
    }
    // (also when nothing changed: another folder may be left out now)
    join(&top.id, true)
}

fn read_top(account: &str, round: u64) -> Result<Entry, No> {
    let mut tries = 0;
    loop {
        if stale(round) {
            return Err(stopped());
        }
        std::thread::sleep(rest(account).min(Duration::from_secs(30)));
        match ask(account, &mut |a| a.one("")) {
            Err(e) if matches!(e.status, 0 | 429 | 500..=504) && tries < 2 => {
                tries += 1;
                std::thread::sleep(Duration::from_secs(tries));
            }
            r => return r,
        }
    }
}

/// One look at an account's folders.
struct Walk<'a> {
    lib: &'a Library,
    a: &'a Source,
    changed: &'a (dyn Fn() + Sync),
    nodes: HashMap<String, Node>,
    /// All that was met on the way.
    seen: HashSet<String>,
    /// What wasn't where it was.
    missing: Vec<String>,
    /// Marks of folders that something is missing from.
    waiting: Vec<(String, String)>,
    /// Folders that are read already: was all of it, and does something in it wait?
    read: HashMap<String, (bool, bool)>,
    /// The folders that each one was met in.
    above: HashMap<String, Vec<String>>,
    /// Met in this folder, while the library has it in another one: it goes there once it's known that it
    /// isn't in the other one any more.
    elsewhere: Vec<(String, News)>,
    same: &'a dyn Fn(&Entry) -> bool,
}

impl<'a> Walk<'a> {
    fn new(
        lib: &'a Library,
        a: &'a Source,
        changed: &'a (dyn Fn() + Sync),
        same: &'a dyn Fn(&Entry) -> bool,
    ) -> Self {
        Walk {
            lib,
            a,
            changed,
            nodes: HashMap::new(),
            seen: HashSet::new(),
            missing: Vec::new(),
            waiting: Vec::new(),
            read: HashMap::new(),
            above: HashMap::new(),
            elsewhere: Vec::new(),
            same,
        }
    }
}

type Got = (Job, Result<(Entry, Vec<Entry>), No>);

impl Walk<'_> {
    fn all(
        &mut self,
        top: &Entry,
        round: u64,
        join: &dyn Fn(&str, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        let jobs = (Mutex::new((Vec::new(), false)), Condvar::new());
        let (tell, hear) = std::sync::mpsc::channel::<Got>();
        let account = self.a.id.clone();
        std::thread::scope(|s| {
            for _ in 0..READERS {
                let (jobs, tell, account) = (&jobs, tell.clone(), &account);
                s.spawn(move || {
                    loop {
                        let mut q = lock(&jobs.0);
                        let job: Job = loop {
                            if q.1 {
                                return;
                            }
                            match q.0.pop() {
                                Some(j) => break j,
                                None => q = jobs.1.wait(q).unwrap_or_else(|e| e.into_inner()),
                            }
                        };
                        drop(q);
                        let got = read_folder(account, &job.path, round);
                        if tell.send((job, got)).is_err() {
                            return;
                        }
                    }
                });
            }
            // (whatever comes of it, nobody waits for ever for another folder)
            struct End<'a>(&'a (Mutex<(Vec<Job>, bool)>, Condvar));
            impl Drop for End<'_> {
                fn drop(&mut self) {
                    lock(&self.0.0).1 = true;
                    self.0.1.notify_all();
                }
            }
            let _end = End(&jobs);
            let put = |new: Vec<Job>| {
                lock(&jobs.0).0.extend(new);
                jobs.1.notify_all();
            };
            let mut go = || -> Result<(), String> {
                self.nodes.insert(
                    top.id.clone(),
                    Node {
                        ups: Vec::new(),
                        etag: top.etag.clone(),
                        left: 1,
                        whole: true,
                        waits: false,
                    },
                );
                put(vec![Job {
                    id: top.id.clone(),
                    path: String::new(),
                }]);
                let (mut out, mut shown, mut wait) = (1, Instant::now(), Duration::ZERO);
                while out > 0 {
                    let (job, got) = hear.recv().map_err(|e| e.to_string())?;
                    out -= 1;
                    let new = match got {
                        Err(e) if whole_server(&e) => return Err(e.words),
                        // (what was in there is unknown, not gone)
                        Err(e) => {
                            eprintln!("online: a folder couldn't be read ({})", e.status);
                            self.nodes.get_mut(&job.id).expect("asked for").whole = false;
                            Vec::new()
                        }
                        Ok((me, inside)) => {
                            self.take(&job, me, inside).map_err(|e| e.to_string())?
                        }
                    };
                    out += new.len();
                    put(new);
                    self.done(job.id).map_err(|e| e.to_string())?;
                    // (what's found shows meanwhile, less often the longer it takes)
                    if shown.elapsed() >= wait && out > 0 {
                        join(&top.id, false)?;
                        shown = Instant::now();
                        wait = (wait + Duration::from_secs(4)).min(Duration::from_secs(20));
                    }
                }
                Ok(())
            };
            go()
        })?;
        self.find_missing(round)
    }

    /// A folder was read: into the library with it. Gives the folders in it that have to be read too.
    fn take(&mut self, job: &Job, me: Entry, inside: Vec<Entry>) -> rusqlite::Result<Vec<Job>> {
        let (lib, id) = (self.lib, &self.a.id);
        let node = self.nodes.get_mut(&job.id).expect("asked for");
        // (another one has its name by now: the next look sees that)
        if me.id != job.id {
            node.whole = false;
            return Ok(Vec::new());
        }
        node.etag = me.etag;
        let known = lib.cloud_inside(id, &job.id)?;
        // (a drive that isn't connected at the server shows as an empty folder)
        if inside.is_empty() && !known.is_empty() && me.kind == Kind::External && me.mounted_here {
            node.whole = false;
            return Ok(Vec::new());
        }
        let before: HashSet<&str> = known.iter().map(|k| k.0.as_str()).collect();
        let (mut here, mut away) = (HashSet::new(), HashSet::new());
        let (mut found, mut new) = (Vec::new(), Vec::new());
        let (mut whole, mut waits) = (true, false);
        for e in &inside {
            let name = e.name();
            if e.away {
                whole = false;
                away.insert(name.to_string());
                continue;
            }
            // (hidden, or only Nextcloud's own apps can read what's in it)
            if name.starts_with('.') || e.locked {
                continue;
            }
            here.insert(e.id.as_str());
            let news = match news(&told(e, &job.id)) {
                Some(News::Other(o)) if !before.contains(o.as_str()) => None,
                Some(mut n) => {
                    as_known(lib, id, &mut n);
                    Some(n)
                }
                None => None,
            };
            if let Some(n) = news {
                let is_new = matches!(n, News::Is(_)) && !before.contains(e.id.as_str());
                if is_new && lib.cloud_parent(id, &e.id)?.is_some() {
                    waits = true;
                    self.elsewhere.push((job.id.clone(), n));
                } else {
                    found.push(n);
                }
            }
            if !e.folder {
                continue;
            }
            if sources::is_out(&self.a.skip, &format!("{}/", e.path)) {
                // (it's read should it be shown again, for which this one has to be looked at)
                whole = false;
            } else if !(self.same)(e) {
                new.push(e);
            }
        }
        let gone: Vec<String> = known
            .iter()
            .filter(|(i, name, _)| !here.contains(i.as_str()) && !away.contains(name))
            .map(|k| k.0.clone())
            .collect();
        waits |= !gone.is_empty();
        lib.cloud_news(id, &found)?;
        self.seen.extend(here.into_iter().map(String::from));
        self.missing.extend(gone);
        // (the last one is read first)
        new.sort_by_key(|e| (likely(e.name()), std::cmp::Reverse(e.path.clone())));
        let (mut left, mut jobs) = (0, Vec::new());
        for e in new {
            let above = self.above.entry(e.id.clone()).or_default();
            above.push(job.id.clone());
            // (it was met in another folder before: it's read once, and both hear of it)
            if let Some(n) = self.nodes.get_mut(&e.id) {
                n.ups.push(job.id.clone());
                left += 1;
            } else if let Some(r) = self.read.get(&e.id) {
                whole &= r.0;
                waits |= r.1;
            } else {
                let node = Node {
                    ups: vec![job.id.clone()],
                    etag: e.etag.clone(),
                    left: 1,
                    whole: true,
                    waits: false,
                };
                self.nodes.insert(e.id.clone(), node);
                left += 1;
                jobs.push(Job {
                    id: e.id.clone(),
                    path: e.path.clone(),
                });
            }
        }
        let node = self.nodes.get_mut(&job.id).expect("asked for");
        node.whole &= whole;
        node.waits |= waits;
        node.left += left;
        Ok(jobs)
    }

    /// One more of a folder's was read. When that's all of it, how it is now is remembered, and it's one
    /// more of the folders it's in.
    fn done(&mut self, id: String) -> rusqlite::Result<()> {
        let mut all = vec![id];
        while let Some(id) = all.pop() {
            let Some(n) = self.nodes.get_mut(&id) else {
                continue;
            };
            n.left -= 1;
            if n.left > 0 {
                continue;
            }
            let n = self.nodes.remove(&id).expect("just seen");
            self.read.insert(id.clone(), (n.whole, n.waits));
            if n.whole && !n.etag.is_empty() {
                let mark = (id, n.etag);
                if n.waits {
                    self.waiting.push(mark);
                } else {
                    self.lib.set_folder_marks(&self.a.id, &[mark])?;
                }
            }
            for up in n.ups {
                if let Some(p) = self.nodes.get_mut(&up) {
                    p.whole &= n.whole;
                    p.waits |= n.waits;
                    all.push(up);
                }
            }
        }
        Ok(())
    }

    /// What was met in another folder than the library has it in: moved there, or in both. In both, it
    /// stays where it is, and the folders of the other place are read each time: when only that one is
    /// left, nothing else would say so.
    fn settle(&mut self) -> rusqlite::Result<()> {
        let (lib, id) = (self.lib, &self.a.id);
        let missing: HashSet<&String> = self.missing.iter().collect();
        let mut both = HashSet::new();
        let elsewhere = std::mem::take(&mut self.elsewhere);
        // (the folder it's in now, of each that isn't where it was)
        let moved: HashMap<String, String> = elsewhere
            .iter()
            .filter_map(|(parent, n)| match n {
                News::Is(c) if missing.contains(&c.id) => Some((c.id.clone(), parent.clone())),
                _ => None,
            })
            .collect();
        for (parent, n) in elsewhere {
            let News::Is(c) = &n else { continue };
            let stays = match lib.cloud_parent(id, &c.id)? {
                Some(at) if at != parent && !missing.contains(&c.id) => {
                    let name = match c.photo {
                        Some(_) => c.name.clone(),
                        None => format!("{}/", c.name),
                    };
                    self.is_still(&c.id, &at, &name, &moved)?
                }
                _ => false,
            };
            if !stays {
                lib.cloud_news(id, &[n])?;
                continue;
            }
            let mut ups = vec![parent];
            while let Some(up) = ups.pop() {
                if both.insert(up.clone()) {
                    ups.extend(self.above.get(&up).into_iter().flatten().cloned());
                }
            }
        }
        self.waiting.retain(|(id, _)| !both.contains(id));
        // (met somewhere, and nothing was said of it there: it's no photo any more)
        let other: Vec<News> = (self.missing.iter())
            .filter(|m| self.seen.contains(*m) && !moved.contains_key(*m))
            .map(|m| News::Other(m.clone()))
            .collect();
        lib.cloud_news(id, &other)
    }

    /// Does the folder that the list has this one in still lead to the top, and is what's called `name` in
    /// it shown? `moved`: where folders went that aren't where the list has them.
    fn is_still(
        &self,
        one: &str,
        folder: &str,
        name: &str,
        moved: &HashMap<String, String>,
    ) -> rusqlite::Result<bool> {
        let (lib, id) = (self.lib, &self.a.id);
        let top = lib.cloud_from(id)?.map(|t| t.1).unwrap_or_default();
        let path = match lib.cloud_path(id, folder)? {
            Some(p) => format!("{p}/{name}"),
            None if folder == top => name.to_string(),
            // (something above it went before this look)
            None => return Ok(false),
        };
        let mut at = folder.to_string();
        // (as many as `cloud_path` goes through)
        for _ in 0..200 {
            if at == top {
                return Ok(!sources::is_out(&self.a.skip, &path));
            }
            // (its folder went into itself: it isn't in there any more, though that couldn't be read)
            if at == one {
                return Ok(false);
            }
            let up = match moved.get(&at) {
                Some(up) => Some(up.clone()),
                None if self.missing.contains(&at) => None,
                None => lib.cloud_parent(id, &at)?,
            };
            let Some(up) = up else { return Ok(false) };
            at = up;
        }
        Ok(false)
    }

    /// What isn't where it was: in another folder, in the recycle bin, or gone.
    fn find_missing(&mut self, round: u64) -> Result<(), String> {
        self.settle().map_err(|e| e.to_string())?;
        self.missing.retain(|m| !self.seen.contains(m));
        let id = &self.a.id;
        let mut all_known = true;
        if !self.missing.is_empty() {
            if stale(round) {
                return Err(String::new());
            }
            // (one that can't be asked has nothing: some have it turned off)
            let bin: HashSet<String> = match patiently(id, &mut |a, _| a.in_bin()) {
                Ok(b) => b.into_iter().map(|b| b.id).collect(),
                Err(e) if whole_server(&e) => return Err(e.words),
                Err(_) => HashSet::new(),
            };
            let (gone, lost): (Vec<String>, Vec<String>) = std::mem::take(&mut self.missing)
                .into_iter()
                .partition(|m| bin.contains(m));
            let places = match patiently(id, &mut |a, _| a.find(&lost)) {
                Ok(p) => p,
                Err(e) if whole_server(&e) => return Err(e.words),
                Err(_) => HashMap::new(),
            };
            let mut found: Vec<News> = gone.into_iter().map(News::Gone).collect();
            for m in lost {
                match places.get(&m) {
                    // (moved while this was looking: the next look finds it)
                    Some(p) if !hidden(p) && !sources::is_out(&self.a.skip, p) => all_known = false,
                    _ => found.push(News::Other(m)),
                }
            }
            self.lib.cloud_news(id, &found).map_err(|e| e.to_string())?;
            (self.changed)();
        }
        if all_known {
            self.lib
                .set_folder_marks(id, &self.waiting)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }
}

fn hidden(path: &str) -> bool {
    path.split('/').any(|p| p.starts_with('.'))
}

// ---- favourites ----

/// What a photo's heart should be, by what both sides had when they agreed last. None: as it is.
fn heart(first: bool, agreed: bool, here: bool, there: bool) -> Option<bool> {
    match (first, here == there) {
        (_, true) => None,
        // (never compared before: a favourite on either side is one, and none is taken away)
        (true, false) => Some(true),
        // (one of them changed since: that one counts)
        (false, false) => Some(!agreed),
    }
}

/// Favourites here and there become the same. Private photos are left alone, whatever they are.
pub fn hearts(lib: &Library, account: &str, round: u64) -> Result<bool, String> {
    let sql = |e: rusqlite::Error| e.to_string();
    if !lib.cloud_done(account).map_err(sql)? {
        return Ok(false);
    }
    let there: HashSet<String> = patiently(account, &mut |a, _| a.favourites())
        .map_err(|e| e.words)?
        .into_iter()
        .collect();
    let agreed = lib.agreed_hearts(account).map_err(sql)?;
    let here = lib.hearts_there(account).map_err(sql)?;
    let first = agreed.is_none();
    let agreed = agreed.unwrap_or_default();
    let mut changed = false;
    let all: HashSet<&String> = there.iter().chain(&here).chain(&agreed).collect();
    for id in all {
        let (h, t, was) = (here.contains(id), there.contains(id), agreed.contains(id));
        if h == t && t == was {
            continue;
        }
        if stale(round) {
            return Ok(changed);
        }
        let Some((path, item)) = lib.shown_there(account, id).map_err(sql)? else {
            // (it isn't there any more: nothing to agree on)
            if was && !t && lib.cloud_at(account, id).map_err(sql)?.is_none() {
                lib.agree_on_heart(account, id, false).map_err(sql)?;
            }
            continue;
        };
        let to = heart(first, was, h, t);
        if let Some(on) = to
            && t != on
        {
            // (one that can't be told is tried again the next time)
            match patiently(account, &mut |a, _| a.set_favourite(&path, on)) {
                Ok(()) => {}
                Err(e) if whole_server(&e) => return Err(e.words),
                Err(_) => continue,
            }
        }
        if let Some(on) = to
            && h != on
        {
            lib.set_hearts(&[item], on).map_err(sql)?;
            changed = true;
        }
        lib.agree_on_heart(account, id, to.unwrap_or(t))
            .map_err(sql)?;
    }
    if first {
        lib.hearts_joined(account).map_err(sql)?;
    }
    Ok(changed)
}

// ---- what a photo says of itself ----

/// A file on the server, read here and there without fetching all of it.
struct Afar<'a> {
    account: &'a str,
    path: &'a str,
    long: u64,
    at: u64,
    piece: (u64, Vec<u8>),
}

impl Read for Afar<'_> {
    fn read(&mut self, to: &mut [u8]) -> std::io::Result<usize> {
        if self.at >= self.long || to.is_empty() {
            return Ok(0);
        }
        let inside = |p: &(u64, Vec<u8>)| (p.0..p.0 + p.1.len() as u64).contains(&self.at);
        if !inside(&self.piece) {
            let long = (64 << 10).min(self.long - self.at);
            let got = ask(self.account, &mut |a| a.part(self.path, self.at, long))
                .map_err(|e| std::io::Error::other(e.words))?;
            if got.is_empty() {
                return Ok(0);
            }
            self.piece = (self.at, got);
        }
        let from = &self.piece.1[(self.at - self.piece.0) as usize..];
        let n = from.len().min(to.len());
        to[..n].copy_from_slice(&from[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl Seek for Afar<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(n) => n,
            SeekFrom::End(n) => self.long.saturating_add_signed(n),
            SeekFrom::Current(n) => self.at.saturating_add_signed(n),
        };
        Ok(self.at)
    }
}

/// What the start of a photo's file says, or the notes of a video's.
fn details(account: &str, path: &str, c: &Cloud, p: &Photo) -> Result<Metadata, No> {
    if p.video {
        let mut far = Afar {
            account,
            path,
            long: p.size,
            at: 0,
            piece: (0, Vec::new()),
        };
        // (one that isn't there is told apart from one that says nothing)
        let mut first = [0; 1];
        far.read(&mut first).map_err(|_| no(0))?;
        return Ok(movie::read(&mut far, p.size, &c.name));
    }
    let head = ask(account, &mut |a| a.part(path, 0, 256 << 10))?;
    // (read as a file is: as long as the whole one, with nothing behind its start)
    let dir = tempfile::Builder::new()
        .prefix("ddp-head-")
        .tempdir()
        .map_err(unkept)?;
    let file = dir.path().join(&c.name);
    std::fs::write(&file, &head).map_err(unkept)?;
    std::fs::File::options()
        .write(true)
        .open(&file)
        .and_then(|f| f.set_len(p.size.max(head.len() as u64)))
        .map_err(unkept)?;
    Ok(crate::library::scan::read(&file, false).unwrap_or_default())
}

/// Asks photos that don't say when they were taken, the newest first, for a while. Says whether there
/// are more. (Many servers never look into a photo, or not at every kind.) `waits`: something else is to
/// be done first.
pub fn ask_undated(
    lib: &Library,
    a: &Source,
    round: u64,
    waits: &(dyn Fn() -> bool + Sync),
    changed: &(dyn Fn() + Sync),
) -> Result<bool, String> {
    let sql = |e: rusqlite::Error| e.to_string();
    let Some((_, top)) = lib.cloud_from(&a.id).map_err(sql)? else {
        return Ok(false);
    };
    let from = Instant::now();
    loop {
        let some = lib.undated(&a.id, 60).map_err(sql)?;
        if some.is_empty() {
            return Ok(false);
        }
        let paths: Vec<Option<String>> = some
            .iter()
            .map(|c| lib.cloud_path(&a.id, &c.id))
            .collect::<Result<_, _>>()
            .map_err(sql)?;
        let next = std::sync::atomic::AtomicUsize::new(0);
        type Said = (usize, Result<Option<Metadata>, No>);
        let got: Mutex<Vec<Said>> = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    loop {
                        let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(c) = some.get(n) else { return };
                        while previews_wait() && !stale(round) && !waits() {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        if stale(round) || waits() {
                            return;
                        }
                        std::thread::sleep(rest(&a.id).min(Duration::from_secs(30)));
                        let one = match (&paths[n], &c.photo) {
                            (Some(path), Some(p)) => details(&a.id, path, c, p).map(Some),
                            // (in a folder that isn't there any more)
                            _ => Ok(None),
                        };
                        lock(&got).push((n, one));
                    }
                });
            }
        });
        let got = got.into_inner().unwrap_or_else(|e| e.into_inner());
        let mut problem = None;
        lib.batch(|l| {
            for (n, one) in &got {
                match one {
                    Ok(m) => l.told_itself(&a.id, &some[*n], m.as_ref())?,
                    // (not readable for this person, or moved: not asked over and over)
                    Err(e) if matches!(e.status, 1 | 400 | 403 | 404 | 415 | 416) => {
                        l.told_itself(&a.id, &some[*n], None)?;
                    }
                    Err(e) => problem = Some(e.words.clone()),
                }
            }
            Ok(())
        })
        .map_err(sql)?;
        if a.root.is_dir()
            && lib
                .join_cloud(&a.id, &top, &a.root, &a.skip, false)
                .map_err(sql)?
        {
            changed();
        }
        if let Some(why) = problem {
            return Err(why);
        }
        if stale(round) || waits() || from.elapsed() > Duration::from_secs(120) {
            return Ok(true);
        }
    }
}

// ---- previews ----
// A small server makes one at a time, and may take seconds for it: a few are asked for at once, and what's
// looked at goes before everything else.

#[derive(Default)]
struct Queue {
    now: Vec<(i64, Far)>,
    soon: VecDeque<Far>,
}

static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
static MORE: Condvar = Condvar::new();

const FETCHERS: usize = 4;

pub fn previews_wait() -> bool {
    lock(&QUEUE).as_ref().is_some_and(|q| !q.now.is_empty())
}

/// Fetches the preview of one that's looked at now; the last asked for comes first. Gives those that waited
/// too long.
pub fn want(id: i64, f: Far) -> Vec<(i64, Far)> {
    let mut q = lock(&QUEUE);
    let q = q.get_or_insert_default();
    q.now.push((id, f));
    let over = q.now.len().saturating_sub(super::MOST);
    MORE.notify_one();
    q.now.drain(..over).collect()
}

/// These are likely to be looked at next.
pub fn soon(these: VecDeque<Far>) {
    lock(&QUEUE).get_or_insert_default().soon = these;
    MORE.notify_all();
}

pub fn fetch_previews(tell: Told) {
    for n in 0..FETCHERS {
        std::thread::spawn(move || {
            loop {
                let (id, f) = next(n == 0);
                match preview(&f) {
                    Ok(file) => {
                        if let Some(id) = id {
                            (tell.ready)(id, &file);
                        }
                    }
                    Err(e) => {
                        let never = matches!(e.status, 1 | 400 | 403 | 404 | 415);
                        if let (Some(id), false) = (id, never) {
                            (tell.later)(id, e.wait.unwrap_or(Duration::from_secs(10)));
                        }
                        // (not in a rush, should there be no network)
                        if whole_server(&e) {
                            std::thread::sleep(Duration::from_secs(1));
                        }
                    }
                }
            }
        });
    }
}

/// `likely`: also takes what's only likely to be looked at.
fn next(likely: bool) -> (Option<i64>, Far) {
    let mut q = lock(&QUEUE);
    loop {
        if let Some(w) = q.as_mut() {
            if let Some((id, f)) = w.now.pop() {
                return (Some(id), f);
            }
            if likely && let Some(f) = w.soon.pop_front() {
                return (None, f);
            }
        }
        q = MORE.wait(q).unwrap_or_else(|e| e.into_inner());
    }
}

/// As big as a preview is wanted, on its longer side.
const WIDE: u32 = 800;

/// A photo no bigger than this is fetched whole when the server can't make it small.
const SMALL: u64 = 80 << 20;

/// Its preview: kept from before, the server's, or made here when it has none (HEIC, RAW and videos, as
/// servers come).
pub fn preview(f: &Far) -> Result<PathBuf, No> {
    let file = preview_file(f)?;
    if file.exists() {
        used(&file);
        return Ok(file);
    }
    let left = rest(&f.account);
    if !left.is_zero() {
        return Err(No {
            status: 429,
            wait: Some(left),
            words: String::new(),
        });
    }
    // (those that a server can't make: it isn't asked again while Photos is open)
    static NONE: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let mark = format!("{}\n{}", f.account, super::mark(f));
    if !lock(&NONE).get_or_insert_default().contains(&mark) {
        match ask(&f.account, &mut |a| a.preview(&f.id, WIDE, super::PREVIEW)) {
            Ok(got) => {
                keep(&file, &got)?;
                return Ok(file);
            }
            // (500: it tried, and fell over it)
            Err(e) if matches!(e.status, 400 | 404 | 415 | 500) => {
                lock(&NONE).get_or_insert_default().insert(mark);
            }
            Err(e) => return Err(e),
        }
    }
    static ONE: Mutex<()> = Mutex::new(());
    let _one = lock(&ONE);
    if file.exists() {
        return Ok(file);
    }
    let img = if f.video {
        let at = stream(f)?;
        let img = mpv::still(&at, WIDE).map_err(|e| match e {
            mpv::NoStill::Broken => no(404),
            mpv::NoStill::NotNow => No {
                status: 500,
                wait: Some(Duration::from_secs(60)),
                words: String::new(),
            },
        })?;
        image::DynamicImage::from(img)
    } else {
        if f.size > SMALL {
            return Err(no(404));
        }
        let at = whole_file(f, &mut |_| true)?.ok_or_else(stopped)?;
        thumbs::decode(&at)
            .ok_or_else(|| no(404))?
            .thumbnail(WIDE, WIDE)
    };
    keep(&file, &jpeg(&img)?)?;
    Ok(file)
}

/// A picture of it `wide` pixels long, which isn't kept: the server's, or made here when it has none.
pub fn bigger(f: &Far, wide: u32) -> Result<Vec<u8>, No> {
    match ask(&f.account, &mut |a| a.preview(&f.id, wide, super::PREVIEW)) {
        Err(e) if matches!(e.status, 400 | 404 | 415 | 500) && !f.video && f.size <= SMALL => {}
        r => return r,
    }
    let at = whole_file(f, &mut |_| true)?.ok_or_else(stopped)?;
    let img = thumbs::decode(&at).ok_or_else(|| no(404))?;
    jpeg(&img.thumbnail(wide, wide))
}

fn jpeg(img: &image::DynamicImage) -> Result<Vec<u8>, No> {
    let mut out = Vec::new();
    let mut to = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    to.encode_image(&img.to_rgb8()).map_err(|_| no(404))?;
    Ok(out)
}

// ---- whole files ----

/// Its whole file, into `dest` (a new one). False: `far` said to stop.
pub fn save(f: &Far, dest: &Path, far: &mut dyn FnMut(u64) -> bool) -> Result<bool, No> {
    let e = by_id(&f.account, &f.id)?;
    if !like(&e, f) {
        // (it's another one by now: this one is shown, and the list hears of it)
        super::look_again();
    }
    patiently(&f.account, &mut |a, _| {
        let _ = std::fs::remove_file(dest);
        a.save(&e.path, dest, far)
    })
}

fn whole_file(f: &Far, far: &mut dyn FnMut(f32) -> bool) -> Result<Option<PathBuf>, No> {
    super::file(f, far)
}

/// Where a video can be played from. (The player knows nothing of a certificate that was only said yes to:
/// there it's fetched first.)
pub fn stream(f: &Far) -> Result<PathBuf, No> {
    let own = nc::account(&f.account).is_some_and(|a| a.certificate.is_some());
    if !own {
        match patiently(&f.account, &mut |a, _| a.direct(&f.id)) {
            Ok(url) => return Ok(url.into()),
            Err(e) if whole_server(&e) => return Err(e),
            Err(_) => {}
        }
    }
    whole_file(f, &mut |_| true)?.ok_or_else(stopped)
}

// ---- deleting ----

/// Kept here of what was deleted there, for as long as a recycle bin would.
const KEPT: Duration = Duration::from_secs(30 * 24 * 3600);

fn copies() -> PathBuf {
    drivedeck_core::core::data_home().join("drivedeck-photos/deleted-online")
}

/// Where the copy of this one is, or would be: in a folder of its own, with where it was beside it.
fn copy_of(f: &Far) -> PathBuf {
    let account = format!("{:x}", md5::compute(&f.account));
    copies().join(account).join(super::mark(f))
}

/// What's been here long enough goes.
pub fn tidy() {
    for account in std::fs::read_dir(copies()).into_iter().flatten().flatten() {
        for one in std::fs::read_dir(account.path())
            .into_iter()
            .flatten()
            .flatten()
        {
            let when = one
                .path()
                .join("path")
                .metadata()
                .and_then(|m| m.modified());
            if when.is_ok_and(|t| t.elapsed().is_ok_and(|t| t > KEPT)) {
                let _ = std::fs::remove_dir_all(one.path());
            }
        }
    }
}

/// Accounts and kinds of folders whose deleted files were seen in the recycle bin since Photos opened.
static BIN_WORKS: Mutex<Vec<(String, Kind)>> = Mutex::new(Vec::new());

/// Files bigger than this may not go into a bin that works for others: a server lets it take only a part
/// of the room there is.
const FITS: u64 = 100 << 20;

/// Files of one name don't go to the recycle bin within one second: the server files them there by name and
/// second, and throws away the one that's there under both already.
struct BinTurn(String);

/// When the server answered last, by name. None: it's being asked.
static BINNED: Mutex<Option<HashMap<String, Option<Instant>>>> = Mutex::new(None);

impl BinTurn {
    /// (from one answer to the next question, so that the server's clock shows another second)
    const APART: Duration = Duration::from_millis(1100);

    /// Waits while one of that name is being deleted, or only just was. Held until the server has answered.
    fn of(name: &str) -> Self {
        loop {
            let left = {
                let mut all = lock(&BINNED);
                let all = all.get_or_insert_default();
                let left = match all.get(name) {
                    None => Duration::ZERO,
                    Some(None) => Duration::from_millis(50),
                    Some(Some(at)) => Self::APART.saturating_sub(at.elapsed()),
                };
                if left.is_zero() {
                    all.insert(name.into(), None);
                    return Self(name.into());
                }
                left
            };
            std::thread::sleep(left);
        }
    }
}

impl Drop for BinTurn {
    fn drop(&mut self) {
        let mut all = lock(&BINNED);
        let all = all.get_or_insert_default();
        all.retain(|_, at| at.is_none_or(|t| t.elapsed() < Self::APART));
        all.insert(std::mem::take(&mut self.0), Some(Instant::now()));
    }
}

/// Deletes it there. It can always be got back: from the server's recycle bin, or from a copy that's made
/// here first when it isn't certain that the server keeps it.
pub fn delete(f: &Far) -> Result<(), No> {
    let e = by_id(&f.account, &f.id)?;
    if e.mounted_here {
        // (that would only take it off this account, or take someone else's from everyone)
        return Err(No {
            status: 403,
            wait: None,
            words: tr!("Someone else shares it with you, so it can't be deleted here."),
        });
    }
    if !like(&e, f) {
        super::look_again();
        return Err(no(412));
    }
    let works = (f.account.clone(), e.kind);
    let bin = can(&f.account)?.bin;
    let sure = bin && e.size <= FITS && lock(&BIN_WORKS).contains(&works);
    let copy = copy_of(f);
    if !sure {
        keep_copy(f, &e.path, &copy)?;
    }
    let turn = BinTurn::of(e.name());
    let done = patiently(
        &f.account,
        &mut |a, before| match a.delete(&e.path, &e.etag) {
            // (it went the first time, only the answer didn't come)
            Err(e) if e.status == 404 && before => Ok(()),
            r => r,
        },
    );
    drop(turn);
    if let Err(e) = done {
        if !sure {
            let _ = std::fs::remove_dir_all(&copy);
        }
        return Err(e);
    }
    if !sure
        && bin
        && let Ok(all) = patiently(&f.account, &mut |a, _| a.in_bin())
        && all.iter().any(|b| b.id == f.id)
    {
        let _ = std::fs::remove_dir_all(&copy);
        let mut all = lock(&BIN_WORKS);
        if !all.contains(&works) {
            all.push(works);
        }
    }
    Ok(())
}

fn keep_copy(f: &Far, path: &str, to: &Path) -> Result<(), No> {
    use std::os::unix::fs::DirBuilderExt;
    let _ = std::fs::remove_dir_all(to);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(to)
        .map_err(unkept)?;
    let done = whole_file(f, &mut |_| true)
        .and_then(|w| w.ok_or_else(stopped))
        .and_then(|w| {
            let kept = to.join("file");
            std::fs::hard_link(&w, &kept)
                .or_else(|_| std::fs::copy(&w, &kept).map(|_| ()))
                .and_then(|()| std::fs::write(to.join("path"), path))
                .map_err(unkept)?;
            // (as it was there: the size is what tells a whole one from half a one)
            match std::fs::metadata(&kept) {
                Ok(m) if m.len() == f.size => Ok(()),
                _ => Err(strange()),
            }
        });
    if done.is_err() {
        let _ = std::fs::remove_dir_all(to);
    }
    done
}

/// Gets it back; says what it is now. 404: neither the server nor this computer has it any more.
pub fn call_back(f: &Far) -> Result<Value, No> {
    let bin = match patiently(&f.account, &mut |a, _| a.in_bin()) {
        Ok(b) => b,
        Err(e) if whole_server(&e) => return Err(e),
        Err(_) => Vec::new(),
    };
    let binned = bin.iter().find(|b| b.id == f.id);
    // (whatever keeps this folder like another one has put it back already)
    let back = binned.and_then(|b| patiently(&f.account, &mut |a, _| a.one(&b.from)).ok());
    let e = if let Some(e) = back.filter(|e| like(e, f)) {
        e
    } else if let Some(b) = binned {
        patiently(&f.account, &mut |a, before| match a.bring_back(b) {
            Err(e) if e.status == 404 && before => Ok(()),
            r => r,
        })?;
        by_id(&f.account, &f.id)?
    } else if let Ok(e) = by_id(&f.account, &f.id) {
        // (someone else brought it back)
        e
    } else {
        let copy = copy_of(f);
        let path = std::fs::read_to_string(copy.join("path")).map_err(|_| no(404))?;
        let file = copy.join("file");
        let when = SystemTime::UNIX_EPOCH + Duration::from_secs(f.modified.max(0) as u64);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .and_then(|f| f.set_modified(when))
            .map_err(unkept)?;
        let dir = up(&path);
        patiently(&f.account, &mut |a, _| a.make_folder(dir))?;
        let e = put_there(&f.account, dir, &file, &f.name, &mut |_| true)?.ok_or_else(stopped)?;
        let _ = std::fs::remove_dir_all(copy);
        e
    };
    with_parent(&f.account, &e)
}

fn with_parent(account: &str, e: &Entry) -> Result<Value, No> {
    let parent = patiently(account, &mut |a, _| a.one(up(&e.path)))?;
    Ok(told(e, &parent.id))
}

// ---- changing ----

fn name_taken() -> No {
    No {
        status: 409,
        wait: None,
        words: tr!("There's already a file with that name in this folder."),
    }
}

/// Gives it another name, another folder, or both. `number`: a name that's taken there gets a number.
pub fn rename(f: &Far, name: &str, parent: &str, number: bool) -> Result<Value, No> {
    let dir = folder_path(&f.account, parent)?;
    let e = by_id(&f.account, &f.id)?;
    for n in 1..100 {
        let name = match n {
            1 => name.to_string(),
            n => crate::storage::files::numbered(name, n),
        };
        let to = below(&dir, &name);
        if to == e.path {
            return Ok(told(&e, parent));
        }
        // (one that's called so but for capitals is the same to many computers this may sync to)
        let done = patiently(&f.account, &mut |a, before| match a.move_to(
            &e.path,
            if e.folder { "" } else { &e.etag },
            &to,
        ) {
            Err(no) if before && matches!(no.status, 404 | 412) => match a.one(&to) {
                Ok(there) if there.id == f.id => Ok(()),
                _ => Err(no),
            },
            r => r,
        });
        match done {
            Ok(()) => {
                let now = patiently(&f.account, &mut |a, _| a.one(&to))?;
                return Ok(told(&now, parent));
            }
            Err(e) if e.status == 412 => {
                match patiently(&f.account, &mut |a, _| a.one(&to)) {
                    Ok(_) if number => {}
                    Ok(_) => return Err(name_taken()),
                    // (it was changed itself)
                    Err(_) => {
                        super::look_again();
                        return Err(e);
                    }
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(strange())
}

/// The folders of "Trips/North" as the list would tell of them, for those it hasn't told of yet.
pub fn new_folders(lib: &Library, account: &str, dir: &str) -> Vec<News> {
    let mut found = Vec::new();
    let mut at = dir.trim_matches('/');
    let mut me = match at {
        "" => return found,
        d => ask(account, &mut |a| a.one(d)).ok(),
    };
    while !at.is_empty()
        && let Some(e) = me
        && lib.cloud_at(account, &e.id).ok().flatten().is_none()
    {
        at = up(at);
        let above = ask(account, &mut |a| a.one(at)).ok();
        if let Some(p) = &above {
            found.extend(news(&told(&e, &p.id)));
        }
        me = above;
    }
    found
}

/// The files of a folder, as the server has them now.
pub fn files_of(account: &str, folder: &str) -> Result<Vec<super::There>, No> {
    let dir = folder_path(account, folder)?;
    let (_, inside) = patiently(account, &mut |a, _| a.list(&dir))?;
    Ok(inside
        .into_iter()
        .filter(|e| !e.folder)
        .map(|e| super::There {
            name: e.name().to_string(),
            id: e.id,
            size: e.size,
            modified: e.modified,
            hash: None,
        })
        .collect())
}

/// Puts a file into a folder; a name that's taken gets a number.
fn put_there(
    account: &str,
    dir: &str,
    file: &Path,
    name: &str,
    far: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<Entry>, No> {
    let piece = can(account).ok().and_then(|c| c.piece);
    for n in 1..1000 {
        let name = match n {
            1 => name.to_string(),
            n => crate::storage::files::numbered(name, n),
        };
        let to = below(dir, &name);
        // (seen before all of it is sent for nothing)
        match patiently(account, &mut |a, _| a.one(&to)) {
            Ok(_) => continue,
            Err(e) if e.status == 404 => {}
            Err(e) => return Err(e),
        }
        match ask(account, &mut |a| a.upload(file, &to, piece, far)) {
            Err(e) if e.status == 412 => {}
            r => return r,
        }
    }
    Err(strange())
}

/// Uploads a file into a folder there, with the date it has. None: `far` said to stop.
pub fn upload(
    account: &str,
    folder: &str,
    file: &Path,
    name: &str,
    far: &mut dyn FnMut(u64) -> bool,
) -> Result<Option<Value>, No> {
    let dir = folder_path(account, folder)?;
    let e = put_there(account, &dir, file, name, far)?;
    Ok(e.map(|e| told(&e, folder)))
}

/// Writes an edited photo beside the one it's made from, under the first name that's free.
pub fn put_beside(f: &Far, parent: &str, first: &str, bytes: &[u8]) -> Result<Value, No> {
    let dir = folder_path(&f.account, parent)?;
    for n in 1..100 {
        let name = match n {
            1 => first.to_string(),
            n => crate::storage::files::numbered(first, n),
        };
        let to = below(&dir, &name);
        let done = patiently(&f.account, &mut |a, before| {
            match a.put(&to, bytes, Over::Nothing, f.modified) {
                // (it came through the first time, only the answer didn't? Then it's the very same)
                Err(e) if e.status == 412 && before => {
                    let long = bytes.len() as u64;
                    let same = a.one(&to).is_ok_and(|e| e.size == long)
                        && a.part(&to, 0, long + 1).is_ok_and(|b| b == bytes);
                    if same { Ok(()) } else { Err(e) }
                }
                r => r,
            }
        });
        match done {
            Ok(()) => {
                let e = patiently(&f.account, &mut |a, _| a.one(&to))?;
                return Ok(told(&e, parent));
            }
            Err(e) if e.status == 412 => {}
            Err(e) => return Err(e),
        }
    }
    Err(strange())
}

/// What it is there now, when it's still the one that's known here.
pub fn same_there(f: &Far) -> Result<Option<String>, No> {
    match by_id(&f.account, &f.id)? {
        e if like(&e, f) => Ok(Some(e.etag)),
        _ => Err(super::changed_there(&f.account)),
    }
}

/// Puts new content in its place, if nobody else did meanwhile.
pub fn send_over(f: &Far, bytes: &[u8], when: i64) -> Result<Value, No> {
    let e = by_id(&f.account, &f.id)?;
    if !like(&e, f) || e.etag.is_empty() {
        return Err(super::changed_there(&f.account));
    }
    let done = patiently(&f.account, &mut |a, before| {
        match a.put(&e.path, bytes, Over::This(&e.etag), when) {
            // (by this very change, if it came through the first time and only the answer didn't)
            Err(no) if no.status == 412 && before => match a.one(&e.path) {
                Ok(n) if n.size == bytes.len() as u64 && (n.modified - when).abs() <= 1 => Ok(()),
                _ => Err(no),
            },
            r => r,
        }
    });
    match done {
        Err(e) if e.status == 412 => return Err(super::changed_there(&f.account)),
        r => r?,
    }
    let now = patiently(&f.account, &mut |a, _| a.one(&e.path))?;
    with_parent(&f.account, &now)
}

/// A link with which anyone can look at it.
pub fn link(account: &str, path: &str) -> Result<String, No> {
    ask(account, &mut |a| a.link(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, photo: &[(&str, &str)]) -> Entry {
        Entry {
            id: "7".into(),
            path: format!("Trips/{name}"),
            size: 12,
            modified: 1_600_000_000,
            etag: "\"x\"".into(),
            mime: "image/jpeg".into(),
            photo: photo
                .iter()
                .map(|(a, b)| (a.to_string(), b.to_string()))
                .collect(),
            ..Entry::default()
        }
    }

    fn photo(e: &Entry) -> Photo {
        match news(&told(e, "1")) {
            Some(News::Is(Cloud {
                id,
                parent,
                photo: Some(p),
                ..
            })) if id == "7" && parent == "1" => p,
            _ => panic!("not a photo"),
        }
    }

    #[test]
    fn files_of_one_name_are_deleted_a_second_apart() {
        let from = Instant::now();
        // (when each was asked for and answered)
        let ask = |name: &str| {
            let _turn = BinTurn::of(name);
            let asked = from.elapsed();
            std::thread::sleep(Duration::from_millis(30));
            (asked, from.elapsed())
        };
        let (mut same, others) = std::thread::scope(|s| {
            let same = [(); 3].map(|()| s.spawn(|| ask("turn.jpg")));
            let others = ["turn.mov", "Turn.jpg"].map(|n| s.spawn(move || ask(n)));
            (
                same.map(|t| t.join().unwrap()),
                others.map(|t| t.join().unwrap()),
            )
        });
        same.sort();
        assert!(
            same.windows(2)
                .all(|w| w[1].0 - w[0].1 >= Duration::from_secs(1)),
            "{same:?}"
        );
        assert!(others.iter().all(|o| o.0 < Duration::from_secs(1)));
    }

    #[test]
    fn a_photo_is_told_as_onedrive_would() {
        let p = photo(&entry(
            "a.jpg",
            &[
                ("DateTimeOriginal", "2019:07:01 12:34:56"),
                ("Make", "Google "),
                ("FNumber", "18/10"),
                ("ExposureTime", "1/250"),
                ("ISOSpeedRatings", "100"),
                ("Orientation", "6"),
                ("width", "3000"),
                ("height", "4000"),
                ("latitude", "-27.5"),
                ("longitude", "153.01"),
            ],
        ));
        let m = &p.about;
        assert_eq!(m.taken_local.unwrap().to_string(), "2019-07-01 12:34:56");
        assert_eq!((m.make.as_deref(), m.f_number), (Some("Google"), Some(1.8)));
        assert_eq!((m.exposure, m.iso), (Some(0.004), Some(100)));
        assert_eq!((m.latitude, m.longitude), (Some(-27.5), Some(153.01)));
        // (as they lie in the file: it's turned when it's shown)
        assert_eq!(
            (m.width, m.height, m.orientation),
            (Some(4000), Some(3000), Some(6))
        );
        assert_eq!((p.size, p.modified, p.video), (12, 1_600_000_000, false));
        // nothing known, or nonsense
        for odd in ["", "0000:00:00 00:00:00", "soon", "2019:13:45 99:00:00"] {
            let p = photo(&entry(
                "a.jpg",
                &[("DateTimeOriginal", odd), ("FNumber", "1/0")],
            ));
            assert!(
                p.about.taken_local.is_none() && p.about.f_number.is_none(),
                "{odd}"
            );
        }
        // a HEIC is turned as it's read
        let m = photo(&entry(
            "a.HEIC",
            &[("Orientation", "6"), ("width", "3"), ("height", "4")],
        ))
        .about;
        assert_eq!((m.width, m.height, m.orientation), (Some(3), Some(4), None));
    }

    #[test]
    fn videos_folders_and_other_things_are_told_apart() {
        let mut v = entry("b.mts", &[]);
        assert!(
            matches!(news(&told(&v, "1")), Some(News::Other(_))),
            "a text"
        );
        v.mime = "video/mp2t".into();
        assert!(photo(&v).video);
        assert!(matches!(
            news(&told(&entry("c.txt", &[]), "1")),
            Some(News::Other(_))
        ));
        let mut d = entry("d", &[]);
        d.folder = true;
        assert!(matches!(
            news(&told(&d, "1")),
            Some(News::Is(Cloud { photo: None, .. }))
        ));
    }

    #[test]
    fn a_heart_goes_both_ways_and_none_is_lost_when_they_meet() {
        // the first time: one on either side is one
        for (here, there) in [(true, false), (false, true)] {
            assert_eq!(heart(true, false, here, there), Some(true));
        }
        assert_eq!(heart(true, false, true, true), None);
        // later, the side that changed counts
        assert_eq!(
            heart(false, true, false, true),
            Some(false),
            "taken away here"
        );
        assert_eq!(
            heart(false, true, true, false),
            Some(false),
            "taken away there"
        );
        assert_eq!(heart(false, false, true, false), Some(true), "given here");
        assert_eq!(heart(false, false, false, true), Some(true), "given there");
        assert_eq!(heart(false, true, false, false), None, "both did the same");
    }

    const A: &str = "nextcloud:a@b";

    /// A folder (its path ends with "/") or a photo, as the server lists it.
    fn listed(id: &str, path: &str, etag: &str) -> Entry {
        let folder = path.ends_with('/');
        Entry {
            id: id.into(),
            path: path.trim_end_matches('/').into(),
            folder,
            size: 12,
            modified: 1_600_000_000,
            etag: etag.into(),
            mime: if folder { "" } else { "image/jpeg" }.into(),
            ..Entry::default()
        }
    }

    /// One whole look at a made-up server: each folder's id and path, its mark, and what's in it. Gives
    /// which folders were read, in what order.
    fn walked(lib: &Library, skip: &[&str], server: &[(Entry, Vec<Entry>)]) -> Vec<String> {
        let a = Source {
            id: A.into(),
            name: String::new(),
            root: "/nowhere".into(),
            skip: skip.iter().map(|s| s.to_string()).collect(),
            hidden: false,
        };
        let marks = lib.folder_marks(A).unwrap();
        let same = |e: &Entry| marks.get(&e.id) == Some(&e.etag);
        let mut w = Walk::new(lib, &a, &|| (), &same);
        let top = &server[0].0;
        let node = Node {
            ups: Vec::new(),
            etag: top.etag.clone(),
            left: 1,
            whole: true,
            waits: false,
        };
        w.nodes.insert(top.id.clone(), node);
        let job = |e: &Entry| Job {
            id: e.id.clone(),
            path: e.path.clone(),
        };
        let mut jobs = vec![job(top)];
        let mut order = Vec::new();
        while let Some(j) = jobs.pop() {
            order.push(j.path.clone());
            // (one that isn't there couldn't be read)
            match server.iter().find(|f| f.0.path == j.path) {
                Some((me, inside)) => {
                    jobs.extend(w.take(&j, me.clone(), inside.clone()).unwrap());
                }
                None => w.nodes.get_mut(&j.id).unwrap().whole = false,
            }
            w.done(j.id).unwrap();
        }
        assert!(w.nodes.is_empty(), "every folder was finished");
        w.settle().unwrap();
        // (as when none of them could be found anywhere else)
        let lost = w.missing.iter().filter(|m| !w.seen.contains(*m));
        let lost: Vec<News> = lost.map(|m| News::Other(m.clone())).collect();
        lib.cloud_news(A, &lost).unwrap();
        lib.set_folder_marks(A, &w.waiting).unwrap();
        order
    }

    #[test]
    fn a_folder_that_is_in_two_places_is_read_once_and_stays_in_one() {
        let lib = Library::in_memory().unwrap();
        lib.set_cloud_from(A, "0", "1", false).unwrap();
        let at = |id: &str| lib.cloud_path(A, id).unwrap();
        // North is shared with you, and so is Trips, which it's in
        let north = |path: &str, etag: &str| {
            let me = listed("3", &format!("{path}/"), etag);
            (me, vec![listed("4", &format!("{path}/a.jpg"), "p")])
        };
        let server = |n: &str| {
            let e = |id, path, etag: &str| listed(id, path, &format!("{etag}{n}"));
            vec![
                (
                    e("1", "/", "top"),
                    vec![e("3", "North/", "n"), e("2", "Trips/", "t")],
                ),
                (
                    e("2", "Trips/", "t"),
                    vec![e("3", "Trips/North/", "n"), e("5", "Trips/b.jpg", "b")],
                ),
                north("North", &format!("n{n}")),
                north("Trips/North", &format!("n{n}")),
            ]
        };
        let read = walked(&lib, &[], &server("1"));
        assert_eq!(read.iter().filter(|r| r.ends_with("North")).count(), 1);
        let first = at("4").unwrap();
        assert!(at("5").is_some());
        assert_eq!(lib.folder_marks(A).unwrap().get("3").unwrap(), "n1");
        // it stays where it was shown first, however often it's looked at
        for n in ["1", "2", "2", "3"] {
            walked(&lib, &[], &server(n));
            assert_eq!(at("4").unwrap(), first);
        }
        // one of the two places is gone, and nothing else changed: the other one shows it
        let mut left = server("3");
        let gone = if first.starts_with("Trips") {
            "Trips"
        } else {
            "North"
        };
        left[0].1.retain(|e| e.path != gone);
        left[0].0.etag = "top4".into();
        walked(&lib, &[], &left);
        let other = at("4").unwrap();
        assert_ne!(other, first);
        assert!(!other.starts_with(&format!("{gone}/")));
    }

    #[test]
    fn what_moved_is_where_it_went() {
        let lib = Library::in_memory().unwrap();
        lib.set_cloud_from(A, "0", "1", false).unwrap();
        let server = |n: &str, one: &[(&str, &str)], two: &[(&str, &str)]| {
            let e = |id: &str, path: &str| listed(id, path, &format!("{id}{n}"));
            let inside = |f: &str, all: &[(&str, &str)]| -> Vec<Entry> {
                let path = |p: &str| format!("{f}/{p}");
                all.iter().map(|(id, p)| e(id, &path(p))).collect()
            };
            vec![
                (e("1", "/"), vec![e("2", "One/"), e("3", "Two/")]),
                (e("2", "One/"), inside("One", one)),
                (e("3", "Two/"), inside("Two", two)),
            ]
        };
        let at = |id: &str| lib.cloud_path(A, id).unwrap();
        walked(
            &lib,
            &[],
            &server("1", &[("7", "a.jpg")], &[("8", "b.jpg")]),
        );
        assert_eq!(at("7").as_deref(), Some("One/a.jpg"));
        // to each other's folder, whichever is read first
        walked(
            &lib,
            &[],
            &server("2", &[("8", "b.jpg")], &[("7", "c.jpg")]),
        );
        assert_eq!(at("7").as_deref(), Some("Two/c.jpg"));
        assert_eq!(at("8").as_deref(), Some("One/b.jpg"));
        assert_eq!(lib.folder_marks(A).unwrap().len(), 3, "all is known again");
        // out of a folder that's left out of Photos, and so isn't read
        walked(
            &lib,
            &["Two/"],
            &server("3", &[("8", "b.jpg"), ("7", "c.jpg")], &[]),
        );
        assert_eq!(at("7").as_deref(), Some("One/c.jpg"));
    }

    #[test]
    fn a_folder_that_couldnt_be_read_is_never_put_into_itself() {
        let lib = Library::in_memory().unwrap();
        lib.set_cloud_from(A, "0", "1", false).unwrap();
        let e = |id: &str, path: &str, n: &str| listed(id, path, &format!("{id}{n}"));
        let before = vec![
            (e("1", "/", "1"), vec![e("2", "Out/", "1")]),
            (e("2", "Out/", "1"), vec![e("3", "Out/In/", "1")]),
            (e("3", "Out/In/", "1"), vec![e("4", "Out/In/a.jpg", "1")]),
        ];
        walked(&lib, &[], &before);
        // now it's the other way round, and the server doesn't say what's left in the one inside
        let mut after = vec![
            (e("1", "/", "2"), vec![e("3", "In/", "2")]),
            (
                e("3", "In/", "2"),
                vec![e("4", "In/a.jpg", "1"), e("2", "In/Out/", "2")],
            ),
        ];
        let at = |id: &str| lib.cloud_path(A, id).unwrap();
        for _ in 0..3 {
            walked(&lib, &[], &after);
            assert_eq!(at("4").as_deref(), Some("In/a.jpg"));
            assert_eq!(at("2").as_deref(), Some("In/Out"));
        }
        after.push((e("2", "In/Out/", "2"), Vec::new()));
        walked(&lib, &[], &after);
        assert_eq!(at("4").as_deref(), Some("In/a.jpg"));
        assert_eq!(lib.folder_marks(A).unwrap().len(), 3, "all is known again");
    }

    #[test]
    fn what_is_no_photo_any_more_goes_also_when_it_moved() {
        let lib = Library::in_memory().unwrap();
        lib.set_cloud_from(A, "0", "1", false).unwrap();
        let e = |id: &str, path: &str, n: &str| listed(id, path, &format!("{id}{n}"));
        let server = |n: &str, one: Vec<Entry>, two: Vec<Entry>| {
            vec![
                (e("1", "/", n), vec![e("2", "One/", n), e("3", "Two/", n)]),
                (e("2", "One/", n), one),
                (e("3", "Two/", n), two),
            ]
        };
        walked(
            &lib,
            &[],
            &server("1", vec![e("7", "One/a.jpg", "")], Vec::new()),
        );
        assert_eq!(lib.cloud_names(A, "2").unwrap(), ["a.jpg"]);
        let mut other = e("7", "Two/a.jpg.bak", "");
        other.mime = "application/octet-stream".into();
        walked(&lib, &[], &server("2", Vec::new(), vec![other]));
        assert!(lib.cloud_names(A, "2").unwrap().is_empty());
    }
}
