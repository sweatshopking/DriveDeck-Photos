// SPDX-FileCopyrightText: © 2026 sweatshopking
// SPDX-License-Identifier: GPL-3.0-or-later

//! Photos that are in OneDrive but not on this computer: finds out which there are, and fetches
//! their previews, and the whole file of one that's opened. Nothing here changes anything online,
//! and nothing goes online while "Stay offline" is on.
//!
//! The rest of Photos keeps asking for a photo by the path it would have here; what isn't there is
//! looked for with `far`.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use drivedeck_core::cloud::{self, No};
use drivedeck_core::core::ClientConfig;
use drivedeck_core::graph::{self, Token};
use drivedeck_core::tr;
use serde_json::Value;

use crate::engine::file_types;
use crate::engine::metadata::Metadata;
use crate::library::Library;
use crate::library::cloud::{Cloud, Far, News, Photo};
use crate::storage::sources::{self, Source};

/// As much as is kept of previews and of whole files; what was looked at longest ago goes first.
const PREVIEWS: u64 = 1 << 30;
const FILES: u64 = 4 << 30;

/// So many folders are listed at the same time.
const AT_ONCE: usize = 6;

/// How often what changed online is asked for, while Photos is open.
const AGAIN: Duration = Duration::from_secs(5 * 60);

const FIELDS: &str = "id,name,size,parentReference,file,folder,deleted,root,remoteItem,photo,image,video,location,fileSystemInfo";

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---- signing in ----

fn token(account: &str, fresh: bool) -> Result<Token, No> {
    static TOKENS: Mutex<Option<HashMap<String, Token>>> = Mutex::new(None);
    let mut all = lock(&TOKENS);
    let all = all.get_or_insert_default();
    if let Some(t) = all.get(account)
        && !fresh
        && t.expires > Instant::now()
    {
        return Ok(t.clone());
    }
    let t = graph::token(Path::new(account)).map_err(|words| No {
        status: 0,
        wait: None,
        words,
    })?;
    all.insert(account.into(), t.clone());
    Ok(t)
}

fn drive_id(account: &str) -> Option<String> {
    ClientConfig::load(Path::new(account))
        .get("drive_id")
        .filter(|d| !d.is_empty())
        .map(|d| d.to_string())
}

/// Microsoft asked to be left alone until then.
static QUIET: Mutex<Option<Instant>> = Mutex::new(None);

fn offline() -> No {
    No {
        status: 0,
        wait: None,
        words: tr!(
            "This one is only on OneDrive, and “Stay offline” is on. Turn it off in Options to see it."
        ),
    }
}

/// Asks once; signs in again when the sign-in ran out on the way.
fn ask<T>(account: &str, how: &mut dyn FnMut(&Token) -> Result<T, No>) -> Result<T, No> {
    if !crate::settings::online() {
        return Err(offline());
    }
    let done = match how(&token(account, false)?) {
        Err(e) if e.status == 401 => how(&token(account, true)?),
        d => d,
    };
    if let Err(No {
        status: 429 | 503,
        wait,
        ..
    }) = &done
    {
        let until = Instant::now() + wait.unwrap_or(Duration::from_secs(10));
        let mut quiet = lock(&QUIET);
        *quiet = Some(quiet.map_or(until, |q| q.max(until)));
    }
    done
}

/// How long Microsoft still wants to be left alone.
fn quiet() -> Duration {
    lock(&QUIET).map_or(Duration::ZERO, |q| {
        q.saturating_duration_since(Instant::now())
    })
}

// ---- the list ----

/// What one thing of a list is to Photos.
fn news(v: &Value) -> Option<News> {
    let id = v["id"].as_str()?.to_string();
    if v["deleted"].is_object() {
        return Some(News::Gone(id));
    }
    if v["root"].is_object() {
        return None;
    }
    let name = v["name"].as_str()?.to_string();
    let parent = v["parentReference"]["id"].as_str()?.to_string();
    if v["folder"].is_object() {
        return Some(News::Is(Cloud {
            id,
            parent,
            name,
            photo: None,
        }));
    }
    let path = Path::new(&name);
    let is_ts = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ts") || e.eq_ignore_ascii_case("mts"));
    // (a .ts is as often a program's text: only OneDrive knows which it is)
    let video = file_types::is_supported_video(path) && (!is_ts || v["video"].is_object());
    if !v["file"].is_object() || !video && !file_types::is_supported_picture(path) {
        // (it may have been a photo before it was renamed)
        return Some(News::Gone(id));
    }
    let time = |t: &Value| chrono::DateTime::parse_from_rfc3339(t.as_str()?).ok();
    let (p, l) = (&v["photo"], &v["location"]);
    let text = |v: &Value| {
        v.as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(String::from)
    };
    let above = |v: &Value| v.as_f64().filter(|n| *n > 0.0);
    let whole = |v: &Value| {
        v.as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
    };
    let size = if video { &v["video"] } else { &v["image"] };
    let place = l["latitude"]
        .as_f64()
        .zip(l["longitude"].as_f64())
        .filter(|(a, b)| a.abs() <= 90.0 && b.abs() <= 180.0 && (*a, *b) != (0.0, 0.0));
    Some(News::Is(Cloud {
        id,
        parent,
        name,
        photo: Some(Photo {
            video,
            size: v["size"].as_u64().unwrap_or(0),
            modified: time(&v["fileSystemInfo"]["lastModifiedDateTime"])
                .map_or(0, |t| t.timestamp()),
            about: Metadata {
                // (the camera's own clock, whatever the Z behind it says)
                taken_local: time(&p["takenDateTime"])
                    .map(|t| match video {
                        // (a video's is in UTC: as the clock here had it, like those of files)
                        true => t.with_timezone(&chrono::Local).naive_local(),
                        false => t.naive_utc(),
                    })
                    .filter(|t| t.and_utc().timestamp() > 0),
                latitude: place.map(|p| p.0),
                longitude: place.map(|p| p.1),
                make: text(&p["cameraMake"]),
                model: text(&p["cameraModel"]),
                f_number: above(&p["fNumber"]),
                exposure: above(&p["exposureNumerator"])
                    .zip(above(&p["exposureDenominator"]))
                    .map(|(n, d)| n / d),
                iso: whole(&p["iso"]),
                focal_length: above(&p["focalLength"]),
                width: whole(&size["width"]).or(whole(&v["image"]["width"])),
                height: whole(&size["height"]).or(whole(&v["image"]["height"])),
                orientation: whole(&p["orientation"]).filter(|o| *o <= 8),
                seconds: above(&v["video"]["duration"])
                    .filter(|_| video)
                    .map(|ms| ms / 1000.0),
                ..Metadata::default()
            },
        }),
    }))
}

/// Which look at the accounts is the one that counts: an older one stops.
static ROUND: AtomicU64 = AtomicU64::new(0);

fn stale(round: u64) -> bool {
    ROUND.load(Ordering::Acquire) != round
}

fn stopped() -> No {
    No {
        status: 0,
        wait: None,
        words: String::new(),
    }
}

/// Asks for a part of a list, as patiently as Microsoft wants.
fn part(account: &str, url: &str, round: u64) -> Result<Value, No> {
    let mut tries = 0;
    loop {
        let mut left = quiet();
        while !left.is_zero() {
            if stale(round) {
                return Err(stopped());
            }
            std::thread::sleep(left.min(Duration::from_millis(500)));
            left = quiet();
        }
        if stale(round) {
            return Err(stopped());
        }
        match ask(account, &mut |t| cloud::json(t, url)) {
            Err(e) if (e.status == 429 || e.status >= 500) && tries < 6 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500 << tries.min(4)));
            }
            r => return r,
        }
    }
}

/// Reads everything there is, a few folders at a time, Pictures first. `some` gets what was found.
fn walk(
    account: &str,
    base: &str,
    top: &str,
    round: u64,
    some: &(dyn Fn(Vec<News>) -> Result<(), String> + Sync),
) -> Result<(), String> {
    struct Todo {
        urls: VecDeque<String>,
        busy: usize,
        problem: Option<String>,
    }
    let children = |id: &str| {
        format!(
            "{base}/items/{}/children?$top=1000&$select={FIELDS}",
            cloud::part(id)
        )
    };
    let todo = Mutex::new(Todo {
        urls: VecDeque::from([children(top)]),
        busy: 0,
        problem: None,
    });
    let more = Condvar::new();
    std::thread::scope(|s| {
        for _ in 0..AT_ONCE {
            s.spawn(|| {
                loop {
                    let url = {
                        let mut t = lock(&todo);
                        loop {
                            if t.problem.is_some() {
                                return;
                            }
                            if let Some(u) = t.urls.pop_front() {
                                t.busy += 1;
                                break u;
                            }
                            if t.busy == 0 {
                                return;
                            }
                            t = more.wait(t).unwrap_or_else(|e| e.into_inner());
                        }
                    };
                    let read = part(account, &url, round);
                    let (mut next, mut problem) = (Vec::new(), None);
                    match read {
                        Ok(v) => {
                            if let Some(u) = v["@odata.nextLink"].as_str() {
                                next.push((true, u.to_string()));
                            }
                            let mut found = Vec::new();
                            for i in v["value"].as_array().into_iter().flatten() {
                                let Some(n) = news(i) else { continue };
                                if let News::Is(c) = &n
                                    && c.photo.is_none()
                                    && i["folder"]["childCount"].as_u64() != Some(0)
                                    && !c.name.starts_with('.')
                                {
                                    let first = c.parent == top && c.name == "Pictures";
                                    next.push((first, children(&c.id)));
                                }
                                if matches!(n, News::Is(_)) {
                                    found.push(n);
                                }
                            }
                            problem = some(found).err();
                        }
                        // (deleted meanwhile, or locked, like the Personal Vault: the rest goes on)
                        Err(e) if matches!(e.status, 403 | 404 | 423) && url != children(top) => {}
                        Err(e) => problem = Some(e.words),
                    }
                    let mut t = lock(&todo);
                    t.busy -= 1;
                    for (first, u) in next {
                        if first {
                            t.urls.push_front(u);
                        } else {
                            t.urls.push_back(u);
                        }
                    }
                    if problem.is_some() {
                        t.problem = problem;
                    }
                    more.notify_all();
                }
            });
        }
    });
    match lock(&todo).problem.take() {
        Some(p) => Err(p),
        None => Ok(()),
    }
}

/// What's here for the first time, or since the last look, of one account.
fn look(lib: &Library, a: &Source, round: u64, changed: &(dyn Fn() + Sync)) -> Result<(), String> {
    let no = |e: rusqlite::Error| e.to_string();
    let join = |lib: &Library, top: &str, whole: bool| {
        // (its drive isn't connected: what's on it would look as if it weren't on this computer)
        if !a.root.is_dir() {
            return Ok(());
        }
        let new = lib
            .join_cloud(&a.id, top, &a.root, &a.skip, whole)
            .map_err(no)?;
        if new {
            changed();
        }
        Ok::<(), String>(())
    };
    // (none here: there's no sign-in to ask with)
    if !Path::new(&a.id).join("refresh_token").exists() {
        return Ok(());
    }
    let base = cloud::drive(
        &token(&a.id, false).map_err(|e| e.words)?,
        drive_id(&a.id).as_deref(),
    );
    if let Some((next, top)) = lib.cloud_from(&a.id).map_err(no)? {
        let mut url = next;
        loop {
            match part(&a.id, &url, round) {
                Ok(v) => {
                    let found: Vec<News> = v["value"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(news)
                        .collect();
                    lib.cloud_news(&a.id, &found).map_err(no)?;
                    // (kept part by part: read twice does no harm, never read does)
                    let on = v["@odata.nextLink"].as_str();
                    if let Some(u) = on.or(v["@odata.deltaLink"].as_str()) {
                        lib.set_cloud_from(&a.id, u, &top).map_err(no)?;
                    }
                    match on {
                        Some(u) => url = u.to_string(),
                        None => return join(lib, &top, true),
                    }
                }
                // (too long ago: it's all read again)
                Err(e) if matches!(e.status, 400 | 404 | 410) => break,
                Err(e) => return Err(e.words),
            }
        }
    }
    // The place to go on from first: what changes while the list is read is told again later.
    let start = part(
        &a.id,
        &format!("{base}/root/delta?token=latest&$select={FIELDS}"),
        round,
    )
    .map_err(|e| e.words)?;
    let top = part(&a.id, &format!("{base}/root?$select=id"), round).map_err(|e| e.words)?;
    let (Some(start), Some(top)) = (start["@odata.deltaLink"].as_str(), top["id"].as_str()) else {
        return Err(tr!("OneDrive didn't answer."));
    };
    lib.forget_cloud(&a.id).map_err(no)?;
    let kept = Mutex::new((Vec::<News>::new(), Instant::now()));
    std::thread::scope(|s| {
        let walked = s.spawn(|| {
            walk(&a.id, &base, top, round, &|found| {
                lock(&kept).0.extend(found);
                Ok(())
            })
        });
        // (one hand writes; what's found shows meanwhile)
        let mut wait = Duration::from_secs(2);
        loop {
            let done = walked.is_finished();
            let found = std::mem::take(&mut lock(&kept).0);
            if !found.is_empty() {
                lib.cloud_news(&a.id, &found).map_err(no)?;
            }
            if done {
                break;
            }
            if lock(&kept).1.elapsed() > wait {
                join(lib, top, false)?;
                lock(&kept).1 = Instant::now();
                wait = (wait * 2).min(Duration::from_secs(20));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        walked
            .join()
            .unwrap_or_else(|_| Err("listing stopped".into()))
    })?;
    lib.set_cloud_from(&a.id, start, top).map_err(no)?;
    join(lib, top, true)
}

/// What Photos looks at now, and where the library is.
type Places = (Vec<(String, PathBuf)>, Option<PathBuf>);
static PLACES: Mutex<Places> = Mutex::new((Vec::new(), None));

/// A first look goes on.
static LISTING: AtomicU64 = AtomicU64::new(0);

/// Is an account being read for the first time?
pub fn listing() -> bool {
    LISTING.load(Ordering::Acquire) > 0
}

/// Keeps the library up to date with what's online in these, from now on. `changed`: it changed
/// (not on the window's thread).
pub fn watch(library: &Path, sources: &[Source], changed: impl Fn() + Send + Sync + 'static) {
    let accounts: Vec<Source> = sources
        .iter()
        .filter(|a| sources::added_folder(&a.id).is_none())
        .cloned()
        .collect();
    *lock(&PLACES) = (
        accounts
            .iter()
            .map(|a| (a.id.clone(), a.root.clone()))
            .collect(),
        Some(library.to_path_buf()),
    );
    let round = ROUND.fetch_add(1, Ordering::AcqRel) + 1;
    if accounts.is_empty() {
        return;
    }
    let library = library.to_path_buf();
    std::thread::spawn(move || {
        // (one look at a time: the one before may still be putting its things away)
        static ONE: Mutex<()> = Mutex::new(());
        let _one = lock(&ONE);
        while !stale(round) {
            tidy();
            // (looked again soon, should it be let online)
            let mut again = Duration::from_secs(5);
            if crate::settings::online()
                && let Ok(lib) = Library::open(&library)
            {
                again = AGAIN;
                for a in &accounts {
                    let first = lib.cloud_from(&a.id).is_ok_and(|c| c.is_none());
                    LISTING.fetch_add(u64::from(first), Ordering::AcqRel);
                    let done = look(&lib, a, round, &changed);
                    LISTING.fetch_sub(u64::from(first), Ordering::AcqRel);
                    if first {
                        changed();
                    }
                    if let Err(e) = done
                        && !stale(round)
                    {
                        eprintln!("online: {e}");
                        again = Duration::from_secs(60);
                    }
                }
            }
            let from = Instant::now();
            while from.elapsed() < again && !stale(round) {
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    });
}

// ---- one photo ----

/// The photo that would have this path here, when it's only online.
pub fn far(path: &Path) -> Option<Far> {
    thread_local!(static LIB: std::cell::RefCell<Option<(PathBuf, Library)>> =
        const { std::cell::RefCell::new(None) });
    let (account, rel, library) = {
        let places = lock(&PLACES);
        // (an account inside another's folder: the inner one's)
        let (a, root) = places
            .0
            .iter()
            .filter(|(_, root)| path.starts_with(root))
            .max_by_key(|(_, root)| root.components().count())?;
        let rel = path.strip_prefix(root).ok()?.to_str()?.to_string();
        (a.clone(), rel, places.1.clone()?)
    };
    LIB.with_borrow_mut(|l| {
        if l.as_ref().is_none_or(|(p, _)| *p != library) {
            *l = Library::open(&library).ok().map(|lib| (library, lib));
        }
        l.as_ref()?.1.far(&account, &rel).ok().flatten()
    })
}

fn cache() -> PathBuf {
    drivedeck_core::core::cache_home().join("drivedeck-photos/online")
}

fn folder(f: &Far, what: &str) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = cache()
        .join(what)
        .join(format!("{:x}", md5::compute(&f.account)));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir)
}

/// What sets this one, as it is now, apart from all others.
fn mark(f: &Far) -> String {
    format!("{:x}-{:x}-{:x}", md5::compute(&f.id), f.modified, f.size)
}

fn unkept(e: std::io::Error) -> No {
    No {
        status: 1,
        wait: None,
        words: tr!("It can't be kept on this computer: {}", e),
    }
}

fn item(t: &Token, f: &Far) -> String {
    format!(
        "{}/items/{}",
        cloud::drive(t, drive_id(&f.account).as_deref()),
        cloud::part(&f.id)
    )
}

fn used(p: &Path) {
    if let Ok(f) = std::fs::File::open(p) {
        let _ = f.set_modified(SystemTime::now());
    }
}

/// Its preview, 800 pixels at most: kept from before, or fetched now.
pub fn preview(f: &Far) -> Result<PathBuf, No> {
    let file = folder(f, "previews")
        .map_err(unkept)?
        .join(format!("{}.jpg", mark(f)));
    if file.exists() {
        used(&file);
        return Ok(file);
    }
    let left = quiet();
    if !left.is_zero() {
        return Err(No {
            status: 429,
            wait: Some(left),
            words: String::new(),
        });
    }
    let got = ask(&f.account, &mut |t| {
        let url = format!("{}/thumbnails/0/large/content", item(t, f));
        cloud::bytes(t, &url, 16 << 20)
    })?;
    // (whole or not at all)
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let new = file.with_extension(format!("{}.new", NUMBER.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&new, got)
        .and_then(|()| std::fs::rename(&new, &file))
        .inspect_err(|_| drop(std::fs::remove_file(&new)))
        .map_err(unkept)?;
    Ok(file)
}

/// Where its whole file is kept once it was fetched.
fn whole(f: &Far) -> std::io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    let dir = folder(f, "files")?.join(mark(f));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)?;
    Ok(dir.join(&f.name))
}

/// Its whole file, under its own name: kept from before, or fetched now. `far` hears how much is
/// here (0 to 1), and false from it stops (that's None).
pub fn file(f: &Far, far: &mut dyn FnMut(f32) -> bool) -> Result<Option<PathBuf>, No> {
    let file = whole(f).map_err(unkept)?;
    if std::fs::metadata(&file).is_ok_and(|m| m.is_file()) {
        used(&file);
        return Ok(Some(file));
    }
    static NUMBER: AtomicU64 = AtomicU64::new(0);
    let new = file.with_file_name(format!(
        ".{}-{}.new",
        std::process::id(),
        NUMBER.fetch_add(1, Ordering::Relaxed)
    ));
    let size = f.size.max(1) as f32;
    let got = ask(&f.account, &mut |t| {
        let _ = std::fs::remove_file(&new);
        cloud::save(t, &format!("{}/content", item(t, f)), &new, &mut |n| {
            far((n as f32 / size).min(1.0))
        })
    });
    let done = match got {
        Ok(true) => std::fs::rename(&new, &file)
            .map_err(unkept)
            .map(|()| Some(file)),
        Ok(false) => Ok(None),
        Err(e) => Err(e),
    };
    if !matches!(done, Ok(Some(_))) {
        let _ = std::fs::remove_file(&new);
    }
    done
}

/// Where a video can be played from without fetching all of it first: the file when it's kept
/// here, else an address that works for an hour or so.
pub fn stream(f: &Far) -> Result<PathBuf, No> {
    if let Ok(file) = whole(f)
        && file.is_file()
    {
        used(&file);
        return Ok(file);
    }
    let v = ask(&f.account, &mut |t| cloud::json(t, &item(t, f)))?;
    let url = v["@microsoft.graph.downloadUrl"].as_str().unwrap_or("");
    let fine = url.starts_with("https://")
        || cfg!(feature = "shots") && url.starts_with("http://127.0.0.1");
    if !fine {
        return Err(No {
            status: 404,
            wait: None,
            words: tr!("OneDrive didn't answer."),
        });
    }
    Ok(url.into())
}

/// A photo's file, wherever it is: here, or fetched now. For work in the background.
pub fn here(path: &Path) -> Result<PathBuf, String> {
    if path.exists() {
        return Ok(path.to_path_buf());
    }
    match far(path) {
        None => Ok(path.to_path_buf()),
        Some(f) => file(&f, &mut |_| true)
            .map(|p| p.unwrap_or_default())
            .map_err(|e| e.words),
    }
}

/// Keeps what's kept within bounds.
fn tidy() {
    for (what, most) in [("previews", PREVIEWS), ("files", FILES)] {
        trim(&cache().join(what), most);
    }
}

fn trim(dir: &Path, most: u64) {
    let mut all: Vec<(SystemTime, u64, PathBuf)> = walkdir::WalkDir::new(dir)
        .into_iter()
        .flatten()
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.into_path()))
        })
        .collect();
    // (halves left behind by a stop long ago; a new one is still coming in)
    all.retain(|(when, _, file)| {
        let half = file.extension().is_some_and(|e| e == "new");
        if half && when.elapsed().is_ok_and(|t| t.as_secs() > 86_400) {
            let _ = std::fs::remove_file(file);
        }
        !half
    });
    let mut sum: u64 = all.iter().map(|f| f.1).sum();
    all.sort();
    for (_, size, file) in all {
        if sum <= most {
            break;
        }
        if std::fs::remove_file(&file).is_ok() {
            sum -= size;
            if let Some(d) = file.parent().filter(|d| *d != dir) {
                let _ = std::fs::remove_dir(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_what_onedrive_says_of_a_photo() {
        let v = json!({"id": "A!1", "name": "Beach.JPG", "size": 1234, "file": {},
            "parentReference": {"id": "A!0"},
            "fileSystemInfo": {"lastModifiedDateTime": "2020-01-02T03:04:05Z"},
            "image": {"width": 4000, "height": 3000},
            "location": {"latitude": 45.5, "longitude": -73.5},
            "photo": {"takenDateTime": "2019-07-01T12:00:00Z", "cameraMake": " Canon ", "fNumber": 2.8,
                "exposureNumerator": 1, "exposureDenominator": 250, "iso": 100}});
        let Some(News::Is(c)) = news(&v) else {
            panic!()
        };
        let p = c.photo.unwrap();
        assert_eq!(
            (c.name.as_str(), p.size, p.video),
            ("Beach.JPG", 1234, false)
        );
        assert_eq!(p.modified, 1577934245);
        assert_eq!(p.about.make.as_deref(), Some("Canon"));
        assert_eq!(p.about.exposure, Some(0.004));
        assert_eq!(p.about.latitude, Some(45.5));
        assert_eq!(
            p.about.taken_local.unwrap().to_string(),
            "2019-07-01 12:00:00"
        );

        let gone = |v: Value| matches!(news(&v), Some(News::Gone(_)));
        let at = json!({"id": "0"});
        assert!(gone(json!({"id": "1", "deleted": {}})));
        assert!(gone(
            json!({"id": "1", "name": "a.txt", "file": {}, "parentReference": at})
        ));
        assert!(gone(
            json!({"id": "1", "name": "code.ts", "file": {}, "parentReference": at})
        ));
        // (a folder someone shared isn't one of this account)
        assert!(gone(
            json!({"id": "1", "name": "Theirs", "remoteItem": {}, "parentReference": at})
        ));
        assert!(news(&json!({"id": "1", "name": "root", "root": {}, "folder": {}})).is_none());
        let clip = json!({"id": "1", "name": "clip.mp4", "file": {}, "parentReference": at,
            "video": {"duration": 2500, "width": 1920, "height": 1080}});
        let Some(News::Is(c)) = news(&clip) else {
            panic!()
        };
        let p = c.photo.unwrap();
        assert!(p.video);
        assert_eq!((p.about.seconds, p.about.width), (Some(2.5), Some(1920)));
    }

    /// Your own OneDrive against a COPY of your library: only counts are printed, nothing's changed.
    /// DDP_COPY=/path/to/copy/library.db cargo test --release -- --ignored --nocapture your_own
    #[test]
    #[ignore]
    fn your_own_onedrive() {
        let copy = std::env::var("DDP_COPY").expect("DDP_COPY: a copy of the library");
        assert!(!copy.contains("/.local/share/"), "a copy, not the library");
        let lib = Library::open(Path::new(&copy)).unwrap();
        for (n, a) in sources::current().iter().enumerate() {
            if sources::added_folder(&a.id).is_some() {
                continue;
            }
            let from = Instant::now();
            let done = look(&lib, a, 0, &|| {});
            let all: Vec<_> = lib.timeline().unwrap();
            let mine = || all.iter().filter(|i| i.account == a.id);
            println!(
                "account {n}: {} s, ok {}, here {}, only online {} ({} videos, {} without a date)",
                from.elapsed().as_secs(),
                done.is_ok(),
                mine().filter(|i| !i.online).count(),
                mine().filter(|i| i.online).count(),
                mine().filter(|i| i.online && i.video).count(),
                mine().filter(|i| i.online && !i.dated).count(),
            );
            let low: std::collections::HashSet<String> = mine()
                .filter(|i| !i.online)
                .map(|i| i.path.to_lowercase())
                .collect();
            let twice = mine().filter(|i| i.online && low.contains(&i.path.to_lowercase()));
            println!("  the same but for capitals: {}", twice.count());
            println!("  asked again: {}", {
                let from = Instant::now();
                let ok = look(&lib, a, 0, &|| {}).is_ok();
                format!("{ok}, {} ms", from.elapsed().as_millis())
            });
        }
    }

    #[test]
    fn what_was_looked_at_longest_ago_goes_first() {
        let d = tempfile::tempdir().unwrap();
        for (n, name) in ["old", "mid", "new"].iter().enumerate() {
            let dir = d.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            std::fs::write(dir.join("p.jpg"), [0; 100]).unwrap();
            let f = std::fs::File::open(dir.join("p.jpg")).unwrap();
            f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(n as u64 * 100 + 100))
                .unwrap();
        }
        std::fs::write(d.path().join("coming.new"), [0; 10]).unwrap();
        let left = d.path().join("x.0.new");
        std::fs::write(&left, [0; 10]).unwrap();
        let f = std::fs::File::open(&left).unwrap();
        f.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        trim(d.path(), 200);
        assert!(!d.path().join("old").exists(), "with its folder");
        assert!(d.path().join("mid/p.jpg").exists() && d.path().join("new/p.jpg").exists());
        assert!(!left.exists() && d.path().join("coming.new").exists());
    }
}
